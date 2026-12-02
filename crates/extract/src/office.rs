use crate::{ExtractError, corrupt};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::io::{Cursor, Read};

const MAX_PART: u64 = 64 << 20; // guard against zip bombs

fn archive(data: &[u8]) -> Result<zip::ZipArchive<Cursor<&[u8]>>, ExtractError> {
    zip::ZipArchive::new(Cursor::new(data)).map_err(corrupt)
}

fn read_part(z: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<Vec<u8>, ExtractError> {
    let f = z.by_name(name).map_err(corrupt)?;
    let mut buf = Vec::new();
    f.take(MAX_PART).read_to_end(&mut buf).map_err(corrupt)?;
    Ok(buf)
}

/// Collect text from XML. If `text_tags` is set, only text inside those elements counts.
/// A newline is emitted at the end of each `para_tags` element; a tab for `tab_tags`.
fn xml_text(
    xml: &[u8],
    text_tags: Option<&[&str]>,
    para_tags: &[&str],
    tab_tags: &[&str],
) -> Result<String, ExtractError> {
    let mut r = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut out = String::new();
    let mut depth_in_text = 0usize;
    loop {
        match r.read_event_into(&mut buf).map_err(corrupt)? {
            Event::Start(e) => {
                if text_tags.is_some_and(|t| t.contains(&e.name().into_inner())) {
                    depth_in_text += 1;
                }
            }
            Event::Empty(e) => {
                let q = e.name();
                let n: &str = q.into_inner();
                if tab_tags.contains(&n) {
                    out.push('\t');
                } else if para_tags.contains(&n) {
                    out.push('\n');
                }
            }
            Event::End(e) => {
                let q = e.name();
                let n: &str = q.into_inner();
                if text_tags.is_some_and(|t| t.contains(&n)) {
                    depth_in_text = depth_in_text.saturating_sub(1);
                }
                if para_tags.contains(&n) {
                    out.push('\n');
                }
            }
            Event::Text(t) => {
                if text_tags.is_none() || depth_in_text > 0 {
                    out.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(e) => {
                if text_tags.is_none() || depth_in_text > 0 {
                    if let Some(ch) = e.resolve_char_ref().ok().flatten() {
                        out.push(ch);
                    } else {
                        out.push_str(match &*e {
                            "amp" => "&",
                            "lt" => "<",
                            "gt" => ">",
                            "quot" => "\"",
                            "apos" => "'",
                            _ => "",
                        });
                    }
                }
            }
            Event::CData(t) => {
                if text_tags.is_none() || depth_in_text > 0 {
                    out.push_str(&t);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

pub fn docx(data: &[u8]) -> Result<String, ExtractError> {
    let mut z = archive(data)?;
    let mut out = String::new();
    let mut parts = vec!["word/document.xml".to_string()];
    // Headers, footers, footnotes, comments add useful searchable text.
    for name in z.file_names().filter_map(Result::ok) {
        if (name.starts_with("word/header")
            || name.starts_with("word/footer")
            || name == "word/footnotes.xml"
            || name == "word/comments.xml")
            && name.ends_with(".xml")
        {
            parts.push(name.to_string());
        }
    }
    for p in parts {
        let xml = read_part(&mut z, &p)?;
        out.push_str(&xml_text(
            &xml,
            Some(&["w:t"]),
            &["w:p"],
            &["w:tab", "w:br"],
        )?);
        out.push('\n');
    }
    Ok(out)
}

pub fn pptx(data: &[u8]) -> Result<String, ExtractError> {
    let mut z = archive(data)?;
    let mut slides: Vec<(u32, String)> = z
        .file_names()
        .filter_map(Result::ok)
        .filter_map(|n| {
            let num = n
                .strip_prefix("ppt/slides/slide")?
                .strip_suffix(".xml")?
                .parse()
                .ok()?;
            Some((num, n.to_string()))
        })
        .collect();
    slides.sort();
    let mut out = String::new();
    for (_, name) in slides {
        let xml = read_part(&mut z, &name)?;
        out.push_str(&xml_text(&xml, Some(&["a:t"]), &["a:p"], &["a:br"])?);
        out.push('\n');
    }
    Ok(out)
}

/// OpenDocument text/presentation (content.xml).
pub fn odf(data: &[u8]) -> Result<String, ExtractError> {
    let mut z = archive(data)?;
    let xml = read_part(&mut z, "content.xml")?;
    xml_text(
        &xml,
        None,
        &["text:p", "text:h"],
        &["text:tab", "text:line-break", "text:s"],
    )
}

pub fn spreadsheet(data: &[u8]) -> Result<String, ExtractError> {
    use calamine::{Data, Reader as _, open_workbook_auto_from_rs};
    let mut wb = open_workbook_auto_from_rs(Cursor::new(data)).map_err(corrupt)?;
    let mut out = String::new();
    for name in wb.sheet_names().to_vec() {
        let Ok(range) = wb.worksheet_range(&name) else {
            continue;
        };
        out.push_str(&name);
        out.push('\n');
        for row in range.rows() {
            let cells: Vec<String> = row
                .iter()
                .filter(|c| !matches!(c, Data::Empty))
                .map(|c| c.to_string())
                .collect();
            if !cells.is_empty() {
                out.push_str(&cells.join("\t"));
                out.push('\n');
            }
        }
    }
    Ok(out)
}
