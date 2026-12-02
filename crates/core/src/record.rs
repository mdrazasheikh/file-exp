use crate::Category;
use crate::normalize::{normalize_name, split_name};

/// Metadata for one indexed file. Paths are relative to the indexed root, '/'-separated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    pub path: String,
    pub parent: String,
    pub name: String,
    pub stem: String,
    pub ext: String,
    pub name_norm: String,
    pub size: u64,
    pub created: Option<i64>,
    pub modified: Option<i64>,
    pub flags: u32,
    pub is_dataless: bool,
    pub category: Category,
}

/// Inputs needed to build a [`FileRecord`]; derived fields are computed.
#[derive(Debug, Clone)]
pub struct FileFacts<'a> {
    pub path: &'a str,
    pub size: u64,
    pub created: Option<i64>,
    pub modified: Option<i64>,
    pub flags: u32,
    pub is_dataless: bool,
}

impl FileRecord {
    pub fn from_facts(f: FileFacts<'_>) -> FileRecord {
        let (parent, name) = match f.path.rfind('/') {
            Some(i) => (&f.path[..i], &f.path[i + 1..]),
            None => ("", f.path),
        };
        let (stem, ext) = split_name(name);
        FileRecord {
            path: f.path.to_string(),
            parent: parent.to_string(),
            name: name.to_string(),
            stem: stem.to_string(),
            category: Category::from_ext(&ext),
            name_norm: normalize_name(name),
            ext,
            size: f.size,
            created: f.created,
            modified: f.modified,
            flags: f.flags,
            is_dataless: f.is_dataless,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_fields() {
        let r = FileRecord::from_facts(FileFacts {
            path: "Work/Finance/Q3 Report (1).DOCX",
            size: 10,
            created: None,
            modified: Some(5),
            flags: 0,
            is_dataless: false,
        });
        assert_eq!(r.parent, "Work/Finance");
        assert_eq!(r.name, "Q3 Report (1).DOCX");
        assert_eq!(r.stem, "Q3 Report (1)");
        assert_eq!(r.ext, "docx");
        assert_eq!(r.name_norm, "q3 report.docx");
        assert_eq!(r.category, Category::Documents);
    }

    #[test]
    fn root_level_file_has_empty_parent() {
        let r = FileRecord::from_facts(FileFacts {
            path: "a.txt",
            size: 0,
            created: None,
            modified: None,
            flags: 0,
            is_dataless: false,
        });
        assert_eq!(r.parent, "");
    }
}
