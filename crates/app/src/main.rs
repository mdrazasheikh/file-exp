//! onedrive-explorer: local, read-only explorer for a OneDrive folder.
//!
//! RULES (CLAUDE.md): no network egress; never write to the indexed root (the kernel's
//! atime update on content reads is the one accepted exception); bind 127.0.0.1.

mod config;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use oe_content::{ContentIndex, ContentProgress};
use oe_core::{Config, human};
use oe_scanner::{Progress, run_scan};
use oe_semantic::{Embedder, SemanticEngine};
use oe_source::ReadOnlyRoot;
use oe_store::{ScanStatus, Store};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Parser)]
#[command(version, about = "Local, read-only explorer for your OneDrive folder")]
struct Cli {
    /// Folder to index (read-only). Default: ~/Library/CloudStorage/OneDrive-Personal
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    /// App-data dir (DB, indexes, config). Default: data/ in the project folder
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Scan metadata (full on first run, incremental afterwards), then index content and
    /// hash local files for exact duplicates.
    Scan {
        /// Only scan metadata; skip content indexing and hashing.
        #[arg(long)]
        no_content: bool,
    },
    /// Index content, hash local files and compute embeddings (without rescanning metadata).
    Index,
    /// Compute embeddings only (requires the model; see scripts/fetch-model.sh).
    Embed,
    /// Print index statistics.
    Stats,
    /// Serve the web UI on 127.0.0.1 (never any other interface).
    Serve {
        /// Port on 127.0.0.1. Default: 8787 (or `port` in config.toml).
        #[arg(long)]
        port: Option<u16>,
        /// Don't watch for file changes (FSEvents).
        #[arg(long)]
        no_watch: bool,
        /// Full incremental rescan every N minutes (0 = off). Default: 60 or config.toml.
        #[arg(long)]
        rescan_minutes: Option<u64>,
    },
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    // Kernel-level guarantee: any access to a cloud-only file fails instead of downloading.
    oe_source::forbid_dataless_materialization()
        .context("could not disable dataless-file materialization; refusing to run")?;
    if !oe_source::dataless_materialization_forbidden()? {
        bail!("dataless-file materialization policy did not take effect; refusing to run");
    }

    let cli = Cli::parse();
    let port = match &cli.cmd {
        Cmd::Serve { port, .. } => *port,
        _ => None,
    };
    let cfg = config::resolve(cli.root, cli.data_dir, port)?;
    config::ensure_data_dir(&cfg)?;
    let mut store = Store::open(&cfg.db_path())
        .with_context(|| format!("opening {}", cfg.db_path().display()))?;

    match cli.cmd {
        Cmd::Scan { no_content } => {
            let root = open_root(&cfg)?;
            tracing::info!(root = %cfg.root.display(), "scanning (read-only)");
            let r = run_scan(&root, &mut store, &Progress::default())?;
            let c = r.counts;
            println!(
                "scan {}: {:?} — seen {}, added {}, updated {}, removed {}, errors {}",
                r.scan_id,
                r.status,
                human::count(c.seen),
                human::count(c.added),
                human::count(c.updated),
                human::count(c.removed),
                human::count(c.errors)
            );
            if let Some(m) = r.message {
                println!("{m}");
            }
            if r.status != ScanStatus::Ok {
                std::process::exit(1);
            }
            if !no_content {
                index_content(&cfg, &root, &mut store)?;
            }
        }
        Cmd::Index => {
            let root = open_root(&cfg)?;
            index_content(&cfg, &root, &mut store)?;
        }
        Cmd::Embed => {
            let Some(engine) = load_engine(&cfg, &store)? else {
                bail!(
                    "embedding model not installed in {} — run scripts/fetch-model.sh",
                    model_dir(&cfg).display()
                );
            };
            let content = open_content_index(&cfg)?;
            let progress = ContentProgress::default();
            let r = oe_semantic::job::run(&mut store, &content, &engine.embedder, &progress)?;
            println!(
                "embeddings: {} names ({} without meaningful words skipped), {} documents ({} chunks), {} pruned",
                human::count(r.names),
                human::count(r.skipped_names),
                human::count(r.content_files),
                human::count(r.chunks),
                human::count(r.pruned)
            );
        }
        Cmd::Stats => print_stats(&store)?,
        Cmd::Serve {
            no_watch,
            rescan_minutes,
            ..
        } => {
            let mut cfg = cfg;
            if no_watch {
                cfg.watch = false;
            }
            if let Some(m) = rescan_minutes {
                cfg.rescan_interval_minutes = m;
            }
            serve(&cfg, store)?
        }
    }
    Ok(())
}

fn open_root(cfg: &Config) -> Result<ReadOnlyRoot> {
    ReadOnlyRoot::open(&cfg.root).with_context(|| format!("opening root {}", cfg.root.display()))
}

fn root_watcher(cfg: &Config) -> Result<oe_source::ChangeWatcher> {
    Ok(open_root(cfg)?.watch()?)
}

fn open_content_index(cfg: &Config) -> Result<ContentIndex> {
    ContentIndex::open(&cfg.content_index_dir())
        .with_context(|| format!("opening {}", cfg.content_index_dir().display()))
}

fn model_dir(cfg: &Config) -> PathBuf {
    cfg.models_dir().join(oe_semantic::MODEL_NAME)
}

/// Load the embedding model if it is installed. Never downloads (rule 1).
fn load_engine(cfg: &Config, store: &Store) -> Result<Option<SemanticEngine>> {
    let dir = model_dir(cfg);
    if !dir.join("model.safetensors").exists() {
        tracing::info!(
            dir = %dir.display(),
            "embedding model not installed; semantic features off (scripts/fetch-model.sh)"
        );
        return Ok(None);
    }
    let e = Embedder::load(&dir, oe_semantic::MODEL_NAME)
        .with_context(|| format!("loading model from {}", dir.display()))?;
    Ok(Some(SemanticEngine::new(e, store)?))
}

fn index_content(cfg: &Config, root: &ReadOnlyRoot, store: &mut Store) -> Result<()> {
    let index = open_content_index(cfg)?;
    let engine = load_engine(cfg, store)?;
    let progress = ContentProgress::default();
    tracing::info!("indexing content, hashing for exact duplicates, embedding");
    let (row, embed) = oe_semantic::pipeline::run(root, store, &index, engine.as_ref(), &progress);
    println!(
        "content: {} — indexed {}, failed {}, removed {}, hashed {}",
        row.status,
        human::count(row.indexed),
        human::count(row.failed),
        human::count(row.removed),
        human::count(row.hashed)
    );
    match embed {
        Some(Ok(r)) => println!(
            "embeddings: {} names, {} documents ({} chunks)",
            human::count(r.names),
            human::count(r.content_files),
            human::count(r.chunks)
        ),
        Some(Err(e)) => bail!("embedding failed: {e}"),
        None => {}
    }
    if let Some(m) = row.message {
        bail!("content job failed: {m}");
    }
    Ok(())
}

fn serve(cfg: &Config, store: Store) -> Result<()> {
    let root = open_root(cfg)?;
    if store.file_count()? == 0 {
        tracing::warn!("index is empty — open the Scan page and click Rescan, or run `scan`");
    }
    let semantic = load_engine(cfg, &store)?.map(Arc::new);
    let state = Arc::new(oe_web::AppState {
        semantic,
        watch_status: Default::default(),
        store: Mutex::new(store),
        db_path: cfg.db_path(),
        tree: Arc::new(root),
        progress: Arc::new(Progress::default()),
        content: Arc::new(open_content_index(cfg)?),
        content_progress: Arc::new(ContentProgress::default()),
        port: cfg.port,
    });
    // Read-only change notifications (FSEvents) + periodic fallback rescans.
    let watcher = if cfg.watch {
        match root_watcher(cfg) {
            Ok(w) => Some(w),
            Err(e) => {
                tracing::warn!(error = %e, "file watching unavailable; using periodic rescans");
                None
            }
        }
    } else {
        None
    };
    let periodic = (cfg.rescan_interval_minutes > 0)
        .then(|| std::time::Duration::from_secs(cfg.rescan_interval_minutes * 60));
    oe_web::watch::spawn(state.clone(), watcher, periodic);
    println!(
        "OneDrive Explorer: http://127.0.0.1:{}/  (Ctrl-C to stop)",
        cfg.port
    );
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(oe_web::serve(state))
        .with_context(|| format!("serving on 127.0.0.1:{}", cfg.port))
}

fn print_stats(store: &Store) -> Result<()> {
    let s = store.stats()?;
    println!(
        "{} files, {}, {}% cloud-only ({} files)",
        human::count(s.files),
        human::size(s.size),
        human::pct(s.dataless, s.files),
        human::count(s.dataless)
    );
    match store.last_ok_scan()? {
        Some(scan) => println!(
            "last scan: #{} {} at {}",
            scan.id,
            scan.kind,
            jiff::Timestamp::from_second(scan.started_at)?
        ),
        None => println!("no successful scan yet — run `onedrive-explorer scan`"),
    }
    println!();
    for c in s.category_rows() {
        let indent = if c.filter.is_sub() { "  " } else { "" };
        println!(
            "  {:<16} {:>10} files  {:>10}",
            format!("{indent}{}", c.filter.as_str()),
            human::count(c.count),
            human::size(c.size)
        );
    }
    let cs = store.content_stats(
        oe_content::indexer::SUPPORTED_EXTS,
        oe_content::indexer::MAX_FILE_BYTES,
    )?;
    println!(
        "\ncontent: {} indexed, {} empty, {} failed, {} pending",
        human::count(cs.indexed),
        human::count(cs.empty),
        human::count(cs.failed),
        human::count(cs.pending)
    );
    let e = store.exact_dupe_summary()?;
    println!(
        "exact duplicates (verified, local files): {} groups, {} redundant",
        human::count(e.groups),
        human::size(e.redundant_bytes)
    );
    let d = store.dupe_summary()?;
    println!(
        "probable duplicates (size + name): {} groups, {} redundant",
        human::count(d.groups),
        human::size(d.redundant_bytes)
    );
    let es = store.embedding_stats(oe_semantic::MODEL_NAME, oe_semantic::job::NAME_KEY_VERSION)?;
    println!(
        "embeddings ({}): {} names, {} documents · pending {} names, {} documents",
        oe_semantic::MODEL_NAME,
        human::count(es.names),
        human::count(es.content_files),
        human::count(es.pending_names),
        human::count(es.pending_content)
    );
    println!(
        "version families: {} · tags: {}",
        human::count(store.version_family_count()?),
        human::count(store.tags()?.len() as u64)
    );
    Ok(())
}
