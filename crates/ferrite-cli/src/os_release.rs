//! Minimal os-release(5) parser.

use std::collections::HashMap;

pub fn parse(text: &str) -> HashMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), unquote(v.trim())))
        .collect()
}

fn unquote(v: &str) -> String {
    let inner = v
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(v);
    inner.replace("\\\"", "\"").replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ferrite_os_release() {
        let text = include_str!("../../../system_files/usr/lib/os-release");
        let rel = parse(text);
        assert_eq!(rel["ID"], "ferrite");
        assert_eq!(rel["ID_LIKE"], "fedora");
        assert_eq!(rel["PRETTY_NAME"], "Ferrite 0.5.0-preview.1");
    }

    #[test]
    fn handles_quotes_and_unquoted() {
        let rel = parse("A=plain\nB=\"two words\"\nC='single'\n");
        assert_eq!(rel["A"], "plain");
        assert_eq!(rel["B"], "two words");
        assert_eq!(rel["C"], "single");
    }
}
