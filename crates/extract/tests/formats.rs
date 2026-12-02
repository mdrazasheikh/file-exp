//! Builds tiny documents in memory and checks extraction.

use oe_extract::{ExtractError, extract};
use std::io::{Cursor, Write};

const MAX: usize = 1 << 20;

fn zip_of(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for (name, body) in parts {
        w.start_file(*name, opts).unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

#[test]
fn plain_text_and_html() {
    assert_eq!(
        extract("md", b"# Title\n\nbody", MAX).unwrap(),
        "# Title\n\nbody"
    );
    let t = extract(
        "html",
        b"<p>Hello <b>there</b></p><script>no()</script>",
        MAX,
    )
    .unwrap();
    assert_eq!(t, "Hello there");
    assert_eq!(extract("txt", "ééé".as_bytes(), 3).unwrap(), "é");
}

#[test]
fn docx() {
    let doc = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:r><w:t>Quarterly</w:t></w:r><w:r><w:t xml:space="preserve"> report &amp; summary</w:t></w:r></w:p>
<w:p><w:r><w:instrText>HIDDEN FIELD</w:instrText><w:t>Second</w:t><w:tab/><w:t>para</w:t></w:r></w:p>
</w:body></w:document>"#;
    let header =
        r#"<w:hdr xmlns:w="x"><w:p><w:r><w:t>Confidential header</w:t></w:r></w:p></w:hdr>"#;
    let data = zip_of(&[("word/document.xml", doc), ("word/header1.xml", header)]);
    let t = extract("docx", &data, MAX).unwrap();
    assert!(t.contains("Quarterly report & summary"), "{t:?}");
    assert!(t.contains("Second\tpara"), "{t:?}");
    assert!(t.contains("Confidential header"));
    assert!(!t.contains("HIDDEN"));
}

#[test]
fn pptx_in_slide_order() {
    let slide = |s: &str| {
        format!(r#"<p:sld xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>{s}</a:t></a:r></a:p></p:sld>"#)
    };
    let (s1, s2, s10) = (slide("first"), slide("second"), slide("tenth"));
    let data = zip_of(&[
        ("ppt/slides/slide10.xml", &s10),
        ("ppt/slides/slide2.xml", &s2),
        ("ppt/slides/slide1.xml", &s1),
    ]);
    assert_eq!(
        extract("pptx", &data, MAX).unwrap(),
        "first\n\nsecond\n\ntenth"
    );
}

#[test]
fn odt() {
    let content = r#"<office:document-content xmlns:office="o" xmlns:text="t"><office:body><office:text>
<text:h>Heading</text:h><text:p>Body<text:tab/>text</text:p></office:text></office:body></office:document-content>"#;
    let data = zip_of(&[("content.xml", content)]);
    let t = extract("odt", &data, MAX).unwrap();
    assert!(t.contains("Heading") && t.contains("Body\ttext"), "{t:?}");
}

#[test]
fn xlsx() {
    let data = zip_of(&[
        (
            "[Content_Types].xml",
            r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Budget" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Quarterly revenue</t></is></c><c r="B1"><v>42</v></c></row></sheetData></worksheet>"#,
        ),
    ]);
    let t = extract("xlsx", &data, MAX).unwrap();
    assert!(t.contains("Budget"), "{t:?}");
    assert!(t.contains("Quarterly revenue\t42"), "{t:?}");
}

/// Minimal valid PDF with one page of Helvetica text; xref offsets computed.
fn tiny_pdf(text: &str) -> Vec<u8> {
    let stream = format!("BT /F1 18 Tf 72 720 Td ({text}) Tj ET");
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn pdf() {
    let t = extract("pdf", &tiny_pdf("Invoice number 12345"), MAX).unwrap();
    assert!(t.contains("Invoice number 12345"), "{t:?}");
}

#[test]
fn corrupt_inputs_fail_cleanly() {
    for ext in ["pdf", "docx", "pptx", "odt", "xlsx", "xls"] {
        let r = extract(ext, b"definitely not a document", MAX);
        assert!(
            matches!(
                r,
                Err(ExtractError::Corrupt(_)) | Err(ExtractError::Timeout)
            ) || r.is_ok(),
            "{ext}: {r:?}"
        );
        // Must never panic; an Ok with garbage is acceptable for lenient parsers.
    }
}
