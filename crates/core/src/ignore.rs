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
    fn skips_system_dirs() {
        assert!(is_ignored_dir(".Trashes"));
        assert!(is_ignored_dir(".Trash"));
        assert!(is_ignored_dir(".fseventsd"));
        assert!(!is_ignored_dir("Documents"));
    }
}
