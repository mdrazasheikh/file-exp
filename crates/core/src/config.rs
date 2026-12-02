use serde::Deserialize;
use std::path::PathBuf;

pub const DEFAULT_PORT: u16 = 8787;

/// Runtime configuration. Loading/defaulting happens in the app crate; this is plain data.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ConfigFile {
    pub root: Option<PathBuf>,
    pub port: Option<u16>,
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Indexed root (read-only).
    pub root: PathBuf,
    /// App-data dir: the only place the app writes.
    pub data_dir: PathBuf,
    pub port: u16,
}

impl Config {
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("index.sqlite")
    }

    /// Tantivy full-text index of file contents.
    pub fn content_index_dir(&self) -> PathBuf {
        self.data_dir.join("content-index")
    }

    /// The data dir must not be inside the root and vice versa (so app writes can never
    /// land in the source tree). Compares lexically on absolute, already-resolved paths.
    pub fn check_separation(&self) -> Result<(), String> {
        if self.data_dir.starts_with(&self.root) || self.root.starts_with(&self.data_dir) {
            return Err(format!(
                "data dir {} and indexed root {} must not contain each other",
                self.data_dir.display(),
                self.root.display()
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(root: &str, data: &str) -> Config {
        Config {
            root: root.into(),
            data_dir: data.into(),
            port: DEFAULT_PORT,
        }
    }

    #[test]
    fn rejects_nested_dirs() {
        assert!(
            cfg("/a/OneDrive", "/a/OneDrive/.app")
                .check_separation()
                .is_err()
        );
        assert!(cfg("/a/data/root", "/a/data").check_separation().is_err());
        assert!(cfg("/a/OneDrive", "/b/app").check_separation().is_ok());
        assert!(
            cfg("/a/OneDrive", "/a/OneDrive2")
                .check_separation()
                .is_ok()
        );
    }
}
