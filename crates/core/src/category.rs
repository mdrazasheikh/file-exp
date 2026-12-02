use std::fmt;
use std::str::FromStr;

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
    Code,
    Other,
}

impl Category {
    pub const ALL: [Category; 10] = [
        Category::Documents,
        Category::Spreadsheets,
        Category::Presentations,
        Category::Pdfs,
        Category::Images,
        Category::Video,
        Category::Audio,
        Category::Archives,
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
            "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "dmg" | "iso"
            | "cab" => Category::Archives,
            "rs" | "py" | "js" | "mjs" | "ts" | "tsx" | "jsx" | "java" | "kt" | "c" | "h"
            | "cpp" | "hpp" | "cc" | "cs" | "go" | "rb" | "php" | "swift" | "m" | "sh" | "bash"
            | "zsh" | "ps1" | "bat" | "sql" | "html" | "htm" | "css" | "scss" | "json" | "yaml"
            | "yml" | "toml" | "xml" | "ipynb" | "r" | "lua" | "pl" | "scala" | "dart" | "vb"
            | "vbs" => Category::Code,
            _ => Category::Other,
        }
    }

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
            Category::Code => "code",
            Category::Other => "other",
        }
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
}
