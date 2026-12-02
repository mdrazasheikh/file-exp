use std::fmt;
use std::str::FromStr;

/// Installers, application/OS packages and the disk images they ship in. Existing rows are
/// recategorized by a store migration: when adding an extension here, add a migration too.
/// Generic extensions (`bin`, `img`, `run`) are left out on purpose.
pub const PACKAGE_EXTS: &[&str] = &[
    // Windows
    "exe",
    "msi",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "msp",
    "msu",
    "cab",
    // macOS
    "dmg",
    "pkg",
    "mpkg",
    "xip",
    // Linux
    "deb",
    "rpm",
    "snap",
    "flatpak",
    "flatpakref",
    "appimage",
    // Mobile
    "apk",
    "apks",
    "xapk",
    "aab",
    "ipa",
    // Disk images
    "iso",
    // Language, editor and browser packages
    "jar",
    "war",
    "ear",
    "whl",
    "gem",
    "nupkg",
    "vsix",
    "crx",
    "xpi",
];

/// Rule-based file category derived from the (lowercase) extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Documents,
    Spreadsheets,
    Presentations,
    Pdfs,
    Images,
    Video,
    Audio,
    Archives,
    Packages,
    Code,
    Other,
}

impl Category {
    /// The subcategories of the "documents" group.
    pub const DOCUMENT_GROUP: [Category; 4] = [
        Category::Documents,
        Category::Pdfs,
        Category::Presentations,
        Category::Spreadsheets,
    ];

    pub const ALL: [Category; 11] = [
        Category::Documents,
        Category::Spreadsheets,
        Category::Presentations,
        Category::Pdfs,
        Category::Images,
        Category::Video,
        Category::Audio,
        Category::Archives,
        Category::Packages,
        Category::Code,
        Category::Other,
    ];

    /// Categorize by extension (case-insensitive, without the leading dot).
    pub fn from_ext(ext: &str) -> Category {
        let ext = ext.to_ascii_lowercase();
        match ext.as_str() {
            "doc" | "docx" | "docm" | "dot" | "dotx" | "odt" | "rtf" | "txt" | "md"
            | "markdown" | "pages" | "tex" | "wpd" | "one" | "epub" | "mobi" => Category::Documents,
            "xls" | "xlsx" | "xlsm" | "xlsb" | "xlt" | "xltx" | "ods" | "csv" | "tsv"
            | "numbers" => Category::Spreadsheets,
            "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "pot" | "potx" | "odp" | "key" => {
                Category::Presentations
            }
            "pdf" => Category::Pdfs,
            "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tif" | "tiff" | "webp" | "heic" | "heif"
            | "svg" | "ico" | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "orf" | "rw2"
            | "psd" | "ai" | "avif" => Category::Images,
            "mp4" | "mov" | "m4v" | "avi" | "mkv" | "wmv" | "flv" | "webm" | "mpg" | "mpeg"
            | "3gp" | "mts" | "m2ts" => Category::Video,
            "mp3" | "m4a" | "aac" | "wav" | "flac" | "ogg" | "oga" | "opus" | "wma" | "aiff"
            | "aif" | "alac" | "mid" | "midi" => Category::Audio,
            "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" => {
                Category::Archives
            }
            e if PACKAGE_EXTS.contains(&e) => Category::Packages,
            "rs" | "py" | "js" | "mjs" | "ts" | "tsx" | "jsx" | "java" | "kt" | "c" | "h"
            | "cpp" | "hpp" | "cc" | "cs" | "go" | "rb" | "php" | "swift" | "m" | "sh" | "bash"
            | "zsh" | "ps1" | "bat" | "sql" | "html" | "htm" | "css" | "scss" | "json" | "yaml"
            | "yml" | "toml" | "xml" | "ipynb" | "r" | "lua" | "pl" | "scala" | "dart" | "vb"
            | "vbs" => Category::Code,
            _ => Category::Other,
        }
    }

    pub fn in_document_group(self) -> bool {
        Category::DOCUMENT_GROUP.contains(&self)
    }

    /// Name shown to the user, with the group it belongs to.
    pub fn label(self) -> &'static str {
        match self {
            Category::Documents => "documents › text",
            Category::Pdfs => "documents › pdfs",
            Category::Presentations => "documents › presentations",
            Category::Spreadsheets => "documents › spreadsheets",
            c => c.as_str(),
        }
    }

    /// Stored name (DB). `Documents` is stored as "documents" but shown as "text".
    pub fn as_str(self) -> &'static str {
        match self {
            Category::Documents => "documents",
            Category::Spreadsheets => "spreadsheets",
            Category::Presentations => "presentations",
            Category::Pdfs => "pdfs",
            Category::Images => "images",
            Category::Video => "video",
            Category::Audio => "audio",
            Category::Archives => "archives",
            Category::Packages => "packages",
            Category::Code => "code",
            Category::Other => "other",
        }
    }
}

/// What can be filtered by: the whole "documents" group or a single category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CategoryFilter {
    AllDocuments,
    One(Category),
}

impl CategoryFilter {
    /// Every filter in display order; subcategories follow their group.
    pub fn all() -> impl Iterator<Item = CategoryFilter> {
        std::iter::once(CategoryFilter::AllDocuments)
            .chain(Category::DOCUMENT_GROUP.map(CategoryFilter::One))
            .chain(
                Category::ALL
                    .into_iter()
                    .filter(|c| !c.in_document_group())
                    .map(CategoryFilter::One),
            )
    }

    /// Name used in URLs and lists. "documents" is the group; its text files are "text".
    pub fn as_str(self) -> &'static str {
        match self {
            CategoryFilter::AllDocuments => "documents",
            CategoryFilter::One(Category::Documents) => "text",
            CategoryFilter::One(c) => c.as_str(),
        }
    }

    pub fn is_sub(self) -> bool {
        matches!(self, CategoryFilter::One(c) if c.in_document_group())
    }

    pub fn categories(self) -> Vec<Category> {
        match self {
            CategoryFilter::AllDocuments => Category::DOCUMENT_GROUP.to_vec(),
            CategoryFilter::One(c) => vec![c],
        }
    }
}

impl FromStr for CategoryFilter {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        CategoryFilter::all()
            .find(|f| f.as_str() == s)
            .ok_or_else(|| format!("unknown category: {s}"))
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Category {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Category::ALL
            .into_iter()
            .find(|c| c.as_str() == s)
            .ok_or_else(|| format!("unknown category: {s}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categorizes_common_extensions() {
        assert_eq!(Category::from_ext("docx"), Category::Documents);
        assert_eq!(Category::from_ext("XLSX"), Category::Spreadsheets);
        assert_eq!(Category::from_ext("pptx"), Category::Presentations);
        assert_eq!(Category::from_ext("pdf"), Category::Pdfs);
        assert_eq!(Category::from_ext("HEIC"), Category::Images);
        assert_eq!(Category::from_ext("mov"), Category::Video);
        assert_eq!(Category::from_ext("m4a"), Category::Audio);
        assert_eq!(Category::from_ext("zip"), Category::Archives);
        assert_eq!(Category::from_ext("rs"), Category::Code);
        for ext in ["exe", "MSI", "dmg", "pkg", "iso", "deb", "apk", "jar"] {
            assert_eq!(Category::from_ext(ext).as_str(), "packages", "{ext}");
        }
        assert_eq!(Category::from_ext("bin"), Category::Other, "too generic");
        assert_eq!(Category::from_ext(""), Category::Other);
        assert_eq!(Category::from_ext("weird"), Category::Other);
    }

    #[test]
    fn round_trips_through_str() {
        for c in Category::ALL {
            assert_eq!(c.as_str().parse::<Category>().unwrap(), c);
        }
        assert!("nope".parse::<Category>().is_err());
    }

    #[test]
    fn filters_cover_every_category_and_round_trip() {
        assert_eq!(CategoryFilter::all().count(), Category::ALL.len() + 1);
        for f in CategoryFilter::all() {
            assert_eq!(f.as_str().parse::<CategoryFilter>().unwrap(), f);
        }
        for c in Category::ALL {
            assert!(CategoryFilter::all().any(|f| f == CategoryFilter::One(c)));
            assert_eq!(c.label().starts_with("documents › "), c.in_document_group());
        }
        assert!("nope".parse::<CategoryFilter>().is_err());
    }
}
