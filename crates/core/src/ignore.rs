//! Ignore rules for OS / OneDrive / Office junk entries.

/// Names of directories that are never descended into.
const IGNORED_DIRS: &[&str] = &[
    ".Trash",
    ".Trashes",
    ".fseventsd",
    ".Spotlight-V100",
    ".TemporaryItems",
    ".DocumentRevisions-V100",
    ".git",
];

/// Exact file names that are always skipped.
const IGNORED_FILES: &[&str] = &[
    ".DS_Store",
    "Icon\r",
    ".localized",
    "desktop.ini",
    "Thumbs.db",
];

/// Folders whose files are never read for content (names stay searchable). Dependency and
/// VCS folders hold thousands of machine-generated files that drown real results.
pub const CONTENT_EXCLUDED_DIRS: &[&str] = &["node_modules", ".git"];

/// True if any folder component of a relative path is content-excluded.
pub fn content_excluded(path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop(); // file name
    parts.iter().any(|p| CONTENT_EXCLUDED_DIRS.contains(p))
}

/// SQL condition (for column `col`) that is true when the path is content-excluded.
/// Mirrors [`content_excluded`]; LIKE wildcards in folder names are escaped.
pub fn content_excluded_sql(col: &str) -> String {
    CONTENT_EXCLUDED_DIRS
        .iter()
        .map(|d| {
            let d = d
                .replace('\\', "\\\\")
                .replace('_', "\\_")
                .replace('%', "\\%");
            format!("({col} LIKE '{d}/%' ESCAPE '\\' OR {col} LIKE '%/{d}/%' ESCAPE '\\')")
        })
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// Returns true if a file with this name should be skipped.
pub fn is_ignored_file(name: &str) -> bool {
    IGNORED_FILES.contains(&name)
        || name.starts_with("~$") // Office owner/lock files
        || name.starts_with(".~lock") // LibreOffice lock files
        || name.starts_with("._") // AppleDouble resource forks
        || name.ends_with(".tmp")
        || name.ends_with(".partial")
}

/// Returns true if a directory with this name should not be descended into.
pub fn is_ignored_dir(name: &str) -> bool {
    IGNORED_DIRS.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_junk_files() {
        for n in [
            ".DS_Store",
            "Icon\r",
            "~$report.docx",
            ".~lock.sheet.ods#",
            "._photo.jpg",
            "download.tmp",
            "desktop.ini",
        ] {
            assert!(is_ignored_file(n), "{n:?} should be ignored");
        }
    }

    #[test]
    fn keeps_real_files() {
        for n in [
            "report.docx",
            "Icon.png",
            "Icon",
            "~notes.txt",
            ".bashrc",
            "tmp.txt",
        ] {
            assert!(!is_ignored_file(n), "{n:?} should be kept");
        }
    }

    #[test]
    fn content_exclusion() {
        assert!(content_excluded("code/app/node_modules/x/package.json"));
        assert!(content_excluded("node_modules/a.json"));
        assert!(!content_excluded("node_modules.txt"));
        assert!(!content_excluded("docs/my_node_modules_notes.md"));
        assert!(!content_excluded("a/b.txt"));
        let sql = content_excluded_sql("p");
        assert!(sql.contains(r"node\_modules/%' ESCAPE '\'"), "{sql}");
    }

    #[test]
    fn skips_system_dirs() {
        assert!(is_ignored_dir(".Trashes"));
        assert!(is_ignored_dir(".Trash"));
        assert!(is_ignored_dir(".fseventsd"));
        assert!(!is_ignored_dir("Documents"));
    }
}
