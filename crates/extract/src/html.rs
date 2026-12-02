/// Very small HTML-to-text: drops tags, `<script>`/`<style>` bodies and comments, decodes a
/// few common entities. Good enough for search indexing.
pub fn strip(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    let b = html.as_bytes();
    while i < b.len() {
        if b[i] == b'<' {
            if lower[i..].starts_with("<!--") {
                i = lower[i..].find("-->").map_or(b.len(), |e| i + e + 3);
                continue;
            }
            for tag in ["script", "style"] {
                if lower[i + 1..].starts_with(tag) {
                    let close = format!("</{tag}");
                    i = lower[i..].find(&close).map_or(b.len(), |e| i + e);
                    break;
                }
            }
            let end = html[i..].find('>').map_or(b.len(), |e| i + e + 1);
            let tag = &lower[i..end];
            if [
                "<p", "<br", "<div", "<li", "<tr", "<h1", "<h2", "<h3", "</p", "</div",
            ]
            .iter()
            .any(|t| tag.starts_with(t))
            {
                out.push('\n');
            } else if ["<td", "<th", "</td", "</th"]
                .iter()
                .any(|t| tag.starts_with(t))
            {
                out.push(' ');
            }
            i = end;
        } else {
            let next = html[i..].find('<').map_or(b.len(), |e| i + e);
            out.push_str(&html[i..next]);
            i = next;
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_markup() {
        let t = strip(
            "<html><head><style>p{}</style><script>x()</script></head>\
             <body><!-- c --><p>Hello &amp; <b>world</b></p></body></html>",
        );
        assert!(t.contains("Hello & world"), "{t:?}");
        assert!(!t.contains("x()") && !t.contains("p{}") && !t.contains(" c "));
    }
}
