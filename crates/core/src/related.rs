//! Keys used to find related files (Phase 3). Pure functions; no I/O.

use crate::Category;
use crate::normalize::normalize_stem;

/// Words that mark a version / state of a document rather than its subject.
const VERSION_WORDS: &[&str] = &[
    "v",
    "ver",
    "version",
    "rev",
    "revision",
    "final",
    "finalfinal",
    "draft",
    "copy",
    "old",
    "new",
    "latest",
    "backup",
    "bak",
    "edited",
    "edit",
    "updated",
    "update",
    "signed",
    "reviewed",
    "approved",
    "wip",
    "tmp",
    "temp",
    "orig",
    "original",
    "revised",
    "clean",
    "redline",
    "tracked",
];

fn is_version_word(t: &str) -> bool {
    if VERSION_WORDS.contains(&t) {
        return true;
    }
    // v2, v2.1 (dots become spaces earlier, so v2 / v10), ver3, rev3, r2
    for prefix in ["v", "ver", "rev", "r"] {
        if let Some(rest) = t.strip_prefix(prefix)
            && !rest.is_empty()
            && rest.chars().all(|c| c.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

fn is_small_number(t: &str) -> bool {
    let t = t.trim_start_matches('(').trim_end_matches(')');
    !t.is_empty() && t.len() <= 3 && t.chars().all(|c| c.is_ascii_digit())
}

/// Date-ish tokens: 2024, 20240105, 240105, or month/day parts next to a year.
fn is_date_part(t: &str) -> bool {
    let digits = !t.is_empty() && t.chars().all(|c| c.is_ascii_digit());
    if !digits {
        return false;
    }
    match t.len() {
        4 => t.starts_with("19") || t.starts_with("20"),
        6 | 8 => true,
        _ => false,
    }
}

/// Categories where "versions" are meaningful. Media and code produce noise
/// (IMG_0001…, index.js…), so they get no version key.
pub fn has_versions(c: Category) -> bool {
    matches!(
        c,
        Category::Documents | Category::Spreadsheets | Category::Presentations | Category::Pdfs
    )
}

/// Version-family key: the normalized stem with version markers removed, e.g.
/// `"Budget 2024 v3 FINAL"` → `"budget"`, `"Thesis_draft_2"` → `"thesis"`.
/// Returns `None` for non-document categories or when too little remains.
pub fn version_base(stem: &str, category: Category) -> Option<String> {
    if !has_versions(category) {
        return None;
    }
    let s: String = normalize_stem(stem)
        .chars()
        .map(|c| {
            if matches!(c, '_' | '-' | '.' | ',' | '[' | ']') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut tokens: Vec<&str> = s.split_whitespace().collect();
    // Version words anywhere ("final report v2" -> "report").
    tokens.retain(|t| !is_version_word(t));
    // Dates and small numbers only at the ends ("2024 01 05 minutes 3" -> "minutes").
    loop {
        let before = tokens.len();
        while tokens
            .last()
            .is_some_and(|t| is_small_number(t) || is_date_part(t))
        {
            tokens.pop();
        }
        while tokens
            .first()
            .is_some_and(|t| is_date_part(t) || is_small_number(t))
        {
            tokens.remove(0);
        }
        if tokens.len() == before {
            break;
        }
    }
    let base = tokens.join(" ");
    (base.chars().filter(|c| c.is_alphanumeric()).count() >= 3).then_some(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vb(s: &str) -> Option<String> {
        version_base(s, Category::Documents)
    }

    #[test]
    fn strips_version_markers() {
        for name in [
            "Budget",
            "Budget v2",
            "Budget_v10",
            "budget-final",
            "Budget FINAL v3",
            "Budget (2)",
            "Budget 2",
            "Budget - Copy",
            "Budget draft 3",
            "2024-01-05 Budget",
            "Budget 20240105",
            "Budget rev3",
            "Budget [signed]",
        ] {
            assert_eq!(vb(name).as_deref(), Some("budget"), "{name}");
        }
    }

    #[test]
    fn keeps_meaningful_words() {
        assert_eq!(vb("Budget Q3 v2").as_deref(), Some("budget q3"));
        assert_eq!(vb("Final Report").as_deref(), Some("report"));
        assert_eq!(
            vb("Chapter 12 notes v2").as_deref(),
            Some("chapter 12 notes")
        );
        assert_eq!(vb("Invoice 1234").as_deref(), Some("invoice 1234"));
    }

    #[test]
    fn no_key_for_media_or_tiny_names() {
        assert_eq!(version_base("IMG_0001", Category::Images), None);
        assert_eq!(version_base("index", Category::Code), None);
        assert_eq!(vb("v2"), None);
        assert_eq!(vb("a1 final"), None);
        assert_eq!(vb("2024-01-05"), None);
    }
}
