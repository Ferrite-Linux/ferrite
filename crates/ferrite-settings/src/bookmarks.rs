//! Import the bookmarks a browser exported (the Netscape HTML format they all
//! write) into a clean page of links: scripts, styling and anything that isn't
//! a web address stay behind.

use std::{
    collections::HashSet,
    fmt::Write as _,
    fs,
    io::{self, Write as _},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const MAX: u64 = 32 * 1024 * 1024;

/// Read the export `source` and save its links as a new page in `folder`.
pub fn import(source: &Path, folder: &Path) -> io::Result<PathBuf> {
    let meta = source.metadata()?;
    if !meta.is_file() || meta.len() > MAX {
        return Err(io::Error::other(
            "Choose an HTML bookmark export under 32 MB.",
        ));
    }
    let links = links(&String::from_utf8_lossy(&fs::read(source)?));
    if links.is_empty() {
        return Err(io::Error::other("No web bookmarks found."));
    }
    let mut page = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<meta charset=\"utf-8\">\
         <title>Ferrite bookmarks</title><h1>Imported bookmarks</h1><DL><p>\n",
    );
    for (url, title) in &links {
        let _ = writeln!(
            page,
            "<DT><A HREF=\"{}\">{}</A>",
            escape(url),
            escape(title)
        );
    }
    page.push_str("</DL><p>\n");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = folder.join(format!("import-{stamp}.html"));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(page.as_bytes())?;
    Ok(path)
}

/// Every web link with its title, in order; the first title of an address wins.
fn links(html: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen = HashSet::new();
    let mut open: Option<(String, String)> = None;
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        if let Some((_, title)) = &mut open {
            title.push_str(&unescape(&rest[..i]));
        }
        rest = &rest[i..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.split_once("-->").map_or("", |(_, r)| r);
            continue;
        }
        let Some(end) = tag_end(rest) else { break };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let name_len = tag.find(|c: char| c.is_whitespace()).unwrap_or(tag.len());
        match tag[..name_len].to_ascii_lowercase().as_str() {
            "a" => {
                open = href(&tag[name_len..])
                    .filter(|u| is_web(u))
                    .map(|u| (u, String::new()));
            }
            "/a" => {
                if let Some((url, title)) = open.take()
                    && seen.insert(url.clone())
                {
                    let title = title.trim();
                    let title = if title.is_empty() { &url } else { title }.to_string();
                    out.push((url, title));
                }
            }
            // What's inside isn't markup.
            name @ ("script" | "style") => {
                let close = format!("</{name}");
                let at = rest.to_ascii_lowercase().find(&close);
                rest = at.map_or("", |i| &rest[i..]);
            }
            _ => {}
        }
    }
    out
}

/// Where the tag at the start of `s` ends: the first `>` outside quotes.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '>') => return Some(i),
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            _ => {}
        }
    }
    None
}

/// The `href` among a tag's attributes.
fn href(attributes: &str) -> Option<String> {
    let mut rest = attributes.trim_start();
    while !rest.is_empty() {
        let end = rest
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(rest.len());
        let name = &rest[..end];
        rest = rest[end..].trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            continue; // no value
        };
        let value = value.trim_start();
        let (value, after) = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split_once(q)?,
            _ => value
                .split_once(|c: char| c.is_whitespace())
                .unwrap_or((value, "")),
        };
        if name.eq_ignore_ascii_case("href") {
            return Some(unescape(value).trim().to_string());
        }
        rest = after.trim_start();
    }
    None
}

/// An http(s) address with a host and no password in it.
fn is_web(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let site = rest.split(['/', '?', '#']).next().unwrap_or_default();
    ["http", "https"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
        && !site.is_empty()
        && !site.starts_with(':')
        && !site.contains('@')
        && !url.contains(|c: char| c.is_control() || c.is_whitespace())
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Undo the escapes browsers write: the five named ones, and numbers.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let known = rest
            .find(';')
            .filter(|&end| end <= 10)
            .and_then(|end| Some((entity(&rest[1..end])?, end + 1)));
        let (c, len) = known.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[len..];
    }
    out + rest
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(code)?
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPORT: &str = r##"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<!-- <A HREF="https://comment.example/">no</A> -->
<script>var x = '<a href="https://script.example/">no</a>';</script>
<DL><p>
    <DT><H3 ADD_DATE="1">Folder</H3>
    <DT><A HREF="https://example.com/?a=1&amp;b=2" ADD_DATE="1" ICON="data:image/png;base64,AA==">Tom &amp; <b>J&#233;r&#xF4;me</b></A>
    <DT><a add_date=2 href='http://example.org/x>y'>Caf\u{e9} "1"</a>
    <DT><A HREF="https://example.com/?a=1&amp;b=2">Again</A>
    <DT><A HREF="https://untitled.example"></A>
    <DT><A HREF="javascript:alert(1)">Bookmarklet</A>
    <DT><A HREF="file:///etc/passwd">File</A>
    <DT><A HREF="https://me:secret@example.net/">Password</A>
    <DT><A HREF="https:///nohost">Nowhere</A>
</DL>"##;

    #[test]
    fn keeps_web_links_only() {
        let html = EXPORT.replace("\\u{e9}", "\u{e9}");
        let want = [
            ("https://example.com/?a=1&b=2", "Tom & J\u{e9}r\u{f4}me"),
            ("http://example.org/x>y", "Caf\u{e9} \"1\""),
            ("https://untitled.example", "https://untitled.example"),
        ];
        let got = links(&html);
        let got: Vec<_> = got.iter().map(|(u, t)| (u.as_str(), t.as_str())).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn broken_files_are_harmless() {
        for s in [
            "",
            "<",
            "<a",
            "<a href=",
            "<a href=\"x",
            "<!--",
            "<script>",
            "&#x;",
            "&",
        ] {
            assert!(links(s).is_empty(), "{s}");
        }
        assert_eq!(
            unescape("a & b &amp &#99999999; &bogus; \u{e9}&lt;"),
            "a & b &amp &#99999999; &bogus; \u{e9}<"
        );
    }

    #[test]
    fn saved_page_reads_back() {
        let dir = std::env::temp_dir().join(format!("ferrite-marks-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let export = dir.join("export.html");
        fs::write(&export, EXPORT).unwrap();
        let page = import(&export, &dir.join("saved")).unwrap();
        assert_eq!(links(&fs::read_to_string(page).unwrap()), links(EXPORT));
        fs::write(&export, "<p>nothing</p>").unwrap();
        assert!(import(&export, &dir.join("saved")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
