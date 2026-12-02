use std::fmt;
use std::path::{Path, PathBuf};

/// A '/'-separated path relative to the indexed root. The empty path is the root itself.
/// Construction rejects absolute paths, `.`/`..` and empty components, so a `RelPath`
/// can never escape the root.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct RelPath(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelPathError(pub String);

impl fmt::Display for RelPathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid relative path: {}", self.0)
    }
}
impl std::error::Error for RelPathError {}

fn valid_component(c: &str) -> bool {
    !c.is_empty() && c != "." && c != ".." && !c.contains('/') && !c.contains('\0')
}

impl RelPath {
    pub fn root() -> RelPath {
        RelPath(String::new())
    }

    pub fn parse(s: &str) -> Result<RelPath, RelPathError> {
        if s.is_empty() {
            return Ok(RelPath::root());
        }
        if s.split('/').all(valid_component) {
            Ok(RelPath(s.to_string()))
        } else {
            Err(RelPathError(s.to_string()))
        }
    }

    pub fn join(&self, name: &str) -> Result<RelPath, RelPathError> {
        if !valid_component(name) {
            return Err(RelPathError(name.to_string()));
        }
        Ok(if self.0.is_empty() {
            RelPath(name.to_string())
        } else {
            RelPath(format!("{}/{}", self.0, name))
        })
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    pub fn to_abs(&self, root: &Path) -> PathBuf {
        if self.0.is_empty() {
            root.to_path_buf()
        } else {
            root.join(&self.0)
        }
    }
}

impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid() {
        assert!(RelPath::parse("").unwrap().is_root());
        assert_eq!(
            RelPath::parse("a/b c/d.txt").unwrap().as_str(),
            "a/b c/d.txt"
        );
    }

    #[test]
    fn rejects_escapes() {
        for bad in ["/etc", "a/../b", "..", "./a", "a//b", "a/", "a\0b"] {
            assert!(RelPath::parse(bad).is_err(), "{bad:?}");
        }
        assert!(RelPath::root().join("..").is_err());
        assert!(RelPath::root().join("a/b").is_err());
    }

    #[test]
    fn joins() {
        let p = RelPath::root().join("a").unwrap().join("b.txt").unwrap();
        assert_eq!(p.as_str(), "a/b.txt");
        assert_eq!(p.to_abs(Path::new("/r")), PathBuf::from("/r/a/b.txt"));
    }
}
