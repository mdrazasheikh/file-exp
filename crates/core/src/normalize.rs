//! Filename splitting and normalization (for search and probable-duplicate grouping).

use unicode_normalization::UnicodeNormalization;

/// Split a file name into `(stem, ext)`. `ext` is lowercase without the dot, or empty.
/// Dotfiles like `.bashrc` have no extension.
pub fn split_name(name: &str) -> (&str, String) {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => (&name[..i], name[i + 1..].to_lowercase()),
        _ => (name, String::new()),
    }
}

/// NFC + lowercase. macOS often stores names in NFD.
pub fn nfc_lower(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}

/// Normalized name used for probable-duplicate grouping:
/// NFC, lowercase, whitespace collapsed, and copy suffixes stripped from the stem
/// (`" (1)"`, `" - Copy"`, `" - Copy (2)"`, `" copy"`, `" copy 2"`).
pub fn normalize_name(name: &str) -> String {
    let (stem, ext) = split_name(name);
    let stem = normalize_stem(stem);
    if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

/// Normalized stem (no extension): NFC, lowercase, whitespace collapsed, copy suffixes
/// stripped. Files sharing it are "the same name in another format".
pub fn normalize_stem(stem: &str) -> String {
    let mut stem = collapse_ws(&nfc_lower(stem));
    loop {
        let stripped = strip_copy_suffix(&stem);
        if stripped.len() == stem.len() {
            break;
        }
        stem = stripped.trim_end().to_string();
    }
    stem
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_copy_suffix(stem: &str) -> &str {
    // " (N)"
    if let Some(rest) = stem.strip_suffix(')')
        && let Some(open) = rest.rfind(" (")
    {
        let digits = &rest[open + 2..];
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            return &stem[..open];
        }
    }
    // " - copy" / " copy" optionally followed by " N"
    let without_num = match stem.rfind(' ') {
        Some(i) if stem[i + 1..].chars().all(|c| c.is_ascii_digit()) && i + 1 < stem.len() => {
            &stem[..i]
        }
        _ => stem,
    };
    for suffix in [" - copy", " copy"] {
        if let Some(base) = without_num.strip_suffix(suffix)
            && !base.is_empty()
        {
            return base;
        }
    }
    stem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_names() {
        assert_eq!(split_name("Report.DOCX"), ("Report", "docx".to_string()));
        assert_eq!(
            split_name("archive.tar.gz"),
            ("archive.tar", "gz".to_string())
        );
        assert_eq!(split_name(".bashrc"), (".bashrc", String::new()));
        assert_eq!(split_name("README"), ("README", String::new()));
        assert_eq!(split_name("trailing."), ("trailing.", String::new()));
    }

    #[test]
    fn normalizes_case_and_unicode() {
        let nfd = "Cafe\u{301}.txt"; // e + combining acute
        let nfc = "Caf\u{e9}.TXT";
        assert_eq!(normalize_name(nfd), normalize_name(nfc));
        assert_eq!(normalize_name("  My   Report.docx"), "my report.docx");
    }

    #[test]
    fn strips_copy_suffixes() {
        let base = "q3 report.docx";
        for n in [
            "Q3 Report.docx",
            "Q3 Report (1).docx",
            "Q3 Report (12).docx",
            "Q3 Report - Copy.docx",
            "Q3 Report - Copy (2).docx",
            "Q3 Report copy.docx",
            "Q3 Report copy 2.docx",
        ] {
            assert_eq!(normalize_name(n), base, "{n}");
        }
    }

    #[test]
    fn keeps_meaningful_suffixes() {
        assert_eq!(normalize_name("Budget 2024.xlsx"), "budget 2024.xlsx");
        assert_eq!(normalize_name("Notes (draft).txt"), "notes (draft).txt");
        assert_eq!(normalize_name("copy.txt"), "copy.txt");
        assert_eq!(normalize_name("(1).txt"), "(1).txt");
    }
}
