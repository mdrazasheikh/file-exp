//! Text extraction from file bytes. Pure: no filesystem or network access — callers pass
//! bytes read via `SourceTree::open_read`.

mod html;
mod office;
mod pdf;
mod text;

use std::fmt;

/// Extensions (lowercase, no dot) we can extract text from.
pub const SUPPORTED_EXTS: &[&str] = &[
    "txt", "md", "markdown", "csv", "tsv", "json", "log", "xml", "yaml", "yml", "toml", "ini",
    "html", "htm", "pdf", "docx", "docm", "pptx", "odt", "odp", "xlsx", "xlsm", "xlsb", "xls",
    "ods",
];

pub fn is_supported(ext: &str) -> bool {
    SUPPORTED_EXTS.contains(&ext)
}

#[derive(Debug)]
pub enum ExtractError {
    Unsupported(String),
    Corrupt(String),
    Timeout,
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExtractError::Unsupported(e) => write!(f, "unsupported type: {e}"),
            ExtractError::Corrupt(e) => write!(f, "could not extract: {e}"),
            ExtractError::Timeout => f.write_str("extraction timed out"),
        }
    }
}

impl std::error::Error for ExtractError {}

pub(crate) fn corrupt(e: impl fmt::Display) -> ExtractError {
    ExtractError::Corrupt(e.to_string())
}

/// Extract plain text, truncated to at most `max_bytes` bytes (on a char boundary).
pub fn extract(ext: &str, data: &[u8], max_bytes: usize) -> Result<String, ExtractError> {
    let text = match ext {
        "txt" | "md" | "markdown" | "csv" | "tsv" | "json" | "log" | "xml" | "yaml" | "yml"
        | "toml" | "ini" => text::decode(data),
        "html" | "htm" => html::strip(&text::decode(data)),
        "pdf" => pdf::extract(data)?,
        "docx" | "docm" => office::docx(data)?,
        "pptx" => office::pptx(data)?,
        "odt" | "odp" => office::odf(data)?,
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => office::spreadsheet(data)?,
        other => return Err(ExtractError::Unsupported(other.into())),
    };
    Ok(truncate(tidy(&text), max_bytes))
}

/// Collapse runs of blank lines / trailing spaces; drop NULs.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        let line = line.trim_end().replace('\0', "");
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.trim().to_string()
}

fn truncate(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut cut = max;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_on_char_boundary() {
        assert_eq!(truncate("héllo".into(), 2), "h");
        assert_eq!(truncate("abc".into(), 10), "abc");
    }

    #[test]
    fn tidies_whitespace() {
        assert_eq!(tidy("a  \n\n\n\nb\0\n"), "a\n\nb");
    }

    #[test]
    fn rejects_unsupported() {
        assert!(matches!(
            extract("jpg", b"", 10),
            Err(ExtractError::Unsupported(_))
        ));
        assert!(is_supported("pdf"));
        assert!(!is_supported("mov"));
    }
}
