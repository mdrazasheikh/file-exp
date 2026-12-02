//! Config resolution: CLI flags > config.toml in the data dir > defaults.

use anyhow::{Context, Result, bail};
use oe_core::Config;
use oe_core::config::{ConfigFile, DEFAULT_PORT, DEFAULT_RESCAN_MINUTES};
use std::path::{Path, PathBuf};

fn home() -> Result<PathBuf> {
    dirs::home_dir().context("cannot determine home directory")
}

/// `<project>/data`: everything the app stores stays in the project folder. The path is
/// fixed at build time, so rebuild after moving the project.
pub fn default_data_dir() -> Result<PathBuf> {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .context("cannot determine the project folder")?;
    Ok(project.join("data"))
}

pub fn default_root() -> Result<PathBuf> {
    Ok(home()?.join("Library/CloudStorage/OneDrive-Personal"))
}

/// Create the app-data dir. This is the one place the app creates a directory, and it is
/// never inside the indexed root (checked by `Config::check_separation` before any write).
#[expect(clippy::disallowed_methods, reason = "app-data dir only")]
pub fn ensure_data_dir(cfg: &Config) -> Result<()> {
    for dir in [cfg.data_dir.clone(), cfg.content_index_dir()] {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("creating data dir {}", dir.display()))?;
    }
    Ok(())
}

fn expand_tilde(p: &Path) -> Result<PathBuf> {
    match p.strip_prefix("~") {
        Ok(rest) => Ok(home()?.join(rest)),
        Err(_) => Ok(p.to_path_buf()),
    }
}

pub fn resolve(
    root: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    port: Option<u16>,
) -> Result<Config> {
    let data_dir = match data_dir {
        Some(d) => d,
        None => default_data_dir()?,
    };
    let data_dir = std::path::absolute(expand_tilde(&data_dir)?)?;
    let file_cfg = load_file(&data_dir.join("config.toml"))?;
    let root = match root.or(file_cfg.root) {
        Some(r) => r,
        None => default_root()?,
    };
    let root = std::path::absolute(expand_tilde(&root)?)?;
    let cfg = Config {
        root,
        data_dir,
        port: port.or(file_cfg.port).unwrap_or(DEFAULT_PORT),
        watch: file_cfg.watch.unwrap_or(true),
        rescan_interval_minutes: file_cfg
            .rescan_interval_minutes
            .unwrap_or(DEFAULT_RESCAN_MINUTES),
    };
    if let Err(e) = cfg.check_separation() {
        bail!(e);
    }
    Ok(cfg)
}

fn load_file(path: &Path) -> Result<ConfigFile> {
    match std::fs::read_to_string(path) {
        Ok(s) => toml::from_str(&s).with_context(|| format!("parsing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ConfigFile::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_data_dir_is_inside_the_project() {
        let dir = default_data_dir().unwrap();
        let project = dir.parent().unwrap();
        assert!(dir.ends_with("data"), "{}", dir.display());
        assert!(project.join("Cargo.lock").is_file(), "{}", dir.display());
        assert!(project.join("scripts/run-sandboxed.sh").is_file());
    }
}
