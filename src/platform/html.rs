//! Finds things in web pages.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::util::pattern;

/// Content of `<meta property="..." content="...">`.
pub fn meta(page: &str, property: &str) -> Option<String> {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| pattern(r#"<meta\s+(?:property|name)="([^"]+)"\s+content="([^"]*)""#));
    TAG.captures_iter(page)
        .find(|tag| &tag[1] == property)
        .map(|tag| unescape(&tag[2]))
        .filter(|content| !content.trim().is_empty())
}

/// The few entities that occur in addresses and titles.
pub fn unescape(text: &str) -> String {
    static ENTITY: LazyLock<Regex> = LazyLock::new(|| pattern(r"&(#x?[0-9a-fA-F]+|[a-zA-Z]+);"));
    ENTITY
        .replace_all(text, |found: &Captures<'_>| {
            let name = &found[1];
            let code = name.strip_prefix("#x").map_or_else(
                || name.strip_prefix('#').and_then(|digits| digits.parse().ok()),
                |digits| u32::from_str_radix(digits, 16).ok(),
            );
            match (name, code.and_then(char::from_u32)) {
                (_, Some(letter)) => letter.to_string(),
                ("amp", _) => "&".to_owned(),
                ("lt", _) => "<".to_owned(),
                ("gt", _) => ">".to_owned(),
                ("quot", _) => "\"".to_owned(),
                ("apos", _) => "'".to_owned(),
                ("nbsp", _) => " ".to_owned(),
                _ => found[0].to_owned(),
            }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_page_metadata() {
        let page = r#"<meta property="og:image" content="https://example.com/pic.jpg"><meta property="og:description" content="hi &amp; bye"><meta name="author" content="&#x1F600;&#39;"><meta property="og:url" content=" ">"#;
        assert_eq!(meta(page, "og:image").as_deref(), Some("https://example.com/pic.jpg"));
        assert_eq!(meta(page, "og:description").as_deref(), Some("hi & bye"));
        assert_eq!(meta(page, "author").as_deref(), Some("😀'"));
        assert_eq!(meta(page, "og:video"), None);
        assert_eq!(meta(page, "og:url"), None, "blank means missing");
    }

    #[test]
    fn unknown_entities_stay() {
        assert_eq!(unescape("a &unknown; b &lt;&quot;&gt;"), "a &unknown; b <\">");
    }
}
