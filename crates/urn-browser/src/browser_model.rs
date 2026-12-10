// SPDX-License-Identifier: MPL-2.0
//! Reference-host UI policy. URL canonicalization is delegated to the engine's
//! existing rust-url dependency; no alternate URL parser or search service.
use urn_engine::{EngineError, RequestPolicy, Url};

pub fn address_target(input: &str) -> Result<Url, EngineError> {
    let text = input.trim();
    if text.is_empty()
        || text.len() > 16_384
        || text
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(EngineError::InvalidUrl);
    }
    let explicit = text.contains("://") || text.eq_ignore_ascii_case("about:blank");
    let url = if explicit {
        Url::parse(text)
    } else {
        // A missing scheme defaults to HTTPS. A bare word is not sent to a
        // third-party search provider, nor interpreted as a local filename.
        Url::parse(&format!("https://{text}"))
    }
    .map_err(|_| EngineError::InvalidUrl)?;
    if !RequestPolicy::default().allows_url(&url) {
        return Err(EngineError::NavigationDenied);
    }
    if !explicit
        && !url.host_str().is_some_and(|host| {
            host.contains('.') || host.eq_ignore_ascii_case("localhost") || host.starts_with('[')
        })
    {
        return Err(EngineError::InvalidUrl);
    }
    Ok(url)
}

/// Explicit searches only: ordinary text and malformed URLs are never
/// silently disclosed to a remote search provider.
pub fn navigation_target(input: &str) -> Result<Url, EngineError> {
    let text = input.trim();
    let Some(query) = text.strip_prefix('?') else {
        return address_target(text);
    };
    let query = query.trim();
    if query.is_empty() || query.len() > 4096 || query.chars().any(char::is_control) {
        return Err(EngineError::InvalidUrl);
    }
    let mut url = Url::parse("https://duckduckgo.com/").map_err(|_| EngineError::InvalidUrl)?;
    url.query_pairs_mut().append_pair("q", query);
    if !RequestPolicy::default().allows_url(&url) {
        return Err(EngineError::NavigationDenied);
    }
    Ok(url)
}

/// Trusted chrome shows the last committed origin independently of address edits.
/// This is not a certificate/security-state indicator.
pub fn committed_origin(url: Option<&Url>) -> String {
    url.filter(|url| matches!(url.scheme(), "http" | "https"))
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_else(|| "No web origin".into())
}

const RECENT_LIMIT: usize = 32;

/// In-memory, bounded undo history. No page content or form data is retained.
#[derive(Default)]
pub struct RecentlyClosed {
    urls: std::collections::VecDeque<Url>,
}
impl RecentlyClosed {
    pub fn remember(&mut self, url: Option<Url>) {
        if let Some(url) = url
            .filter(|url| url.as_str() != "about:blank" && RequestPolicy::default().allows_url(url))
        {
            if self.urls.len() >= RECENT_LIMIT {
                self.urls.pop_front();
            }
            self.urls.push_back(url);
        }
    }
    pub fn latest(&self) -> Option<&Url> {
        self.urls.back()
    }
    pub fn forget_latest(&mut self) {
        self.urls.pop_back();
    }
}

pub fn tab_label(title: Option<&str>, url: Option<&Url>) -> String {
    let title = title.unwrap_or_default().trim();
    let value = if title.is_empty() {
        url.and_then(Url::host_str).unwrap_or("New tab")
    } else {
        title
    };
    let label: String = value.chars().filter(|c| !c.is_control()).take(80).collect();
    if label.trim().is_empty() {
        "New tab".into()
    } else {
        label
    }
}

// Browser accelerators follow the existing Servo reference shell conventions.
// These are host commands, not key events forwarded into page JavaScript.
pub fn shortcut(key: &str, ctrl: bool, shift: bool, alt: bool) -> Option<u16> {
    use crate::toolbar::*;
    match (key, ctrl, shift, alt) {
        ("L", true, false, false) | ("D", false, false, true) => Some(FOCUS_ADDRESS),
        ("D", true, false, false) => Some(TOGGLE_BOOKMARK),
        ("K", true, false, false) => Some(SEARCH_ADDRESS),
        ("+", true, _, false) => Some(ZOOM_IN),
        ("-", true, false, false) => Some(ZOOM_OUT),
        ("0", true, false, false) => Some(ZOOM_RESET),
        ("T", true, false, false) => Some(NEW_VIEW),
        ("T", true, true, false) => Some(REOPEN_VIEW),
        ("W", true, false, false) => Some(CLOSE_VIEW),
        ("R", true, false, false) | ("F5", false, false, false) => Some(RELOAD),
        ("Tab", true, false, false) => Some(NEXT_VIEW),
        ("Tab", true, true, false) => Some(PREVIOUS_VIEW),
        ("Left", false, false, true) => Some(BACK),
        ("Right", false, false, true) => Some(FORWARD),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonicalizes_addresses_without_search_or_file_access() {
        for (input, expected) in [
            ("example.com", "https://example.com/"),
            ("  Example.COM/path  ", "https://example.com/path"),
            ("localhost:8000", "https://localhost:8000/"),
            ("http://127.0.0.1:8000/", "http://127.0.0.1:8000/"),
            ("[::1]:8443", "https://[::1]:8443/"),
            ("about:blank", "about:blank"),
        ] {
            assert_eq!(address_target(input).unwrap().as_str(), expected, "{input}");
        }
        for bad in [
            "",
            "search terms",
            "file:///C:/private",
            "javascript:alert(1)",
            "https://user:pass@example.com",
            "data:text/plain,test",
            "example.com\\foo",
            "https://example.com/\nfoo",
            "singleword",
            "ftp://example.com",
        ] {
            assert!(address_target(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn explicit_search_encodes_query_and_never_falls_back_implicitly() {
        let url = navigation_target("? Rust & Servo #测试").unwrap();
        assert_eq!(url.host_str(), Some("duckduckgo.com"));
        assert_eq!(url.query_pairs().next().unwrap().1, "Rust & Servo #测试");
        assert!(navigation_target("Rust Servo").is_err());
        assert!(navigation_target("?").is_err());
        assert!(navigation_target("? a\nb").is_err());
        assert!(navigation_target("file:///private").is_err());
    }

    #[test]
    fn recently_closed_is_bounded_lifo_and_skips_blank_or_privileged_urls() {
        let mut closed = RecentlyClosed::default();
        closed.remember(Some(Url::parse("about:blank").unwrap()));
        closed.remember(Some(Url::parse("file:///secret").unwrap()));
        assert!(closed.latest().is_none());
        for i in 0..40 {
            closed.remember(Some(
                Url::parse(&format!("https://example.com/{i}")).unwrap(),
            ));
        }
        for i in (8..40).rev() {
            assert_eq!(closed.latest().unwrap().path(), format!("/{i}"));
            closed.forget_latest();
        }
        assert!(closed.latest().is_none());
    }

    #[test]
    fn origin_label_has_no_path_query_or_fragment() {
        let url = Url::parse("https://example.com:8443/private?q=secret#fragment").unwrap();
        assert_eq!(committed_origin(Some(&url)), "https://example.com:8443");
        let blank = Url::parse("about:blank").unwrap();
        assert_eq!(committed_origin(Some(&blank)), "No web origin");
        assert_eq!(committed_origin(None), "No web origin");
    }

    #[test]
    fn tab_labels_are_bounded_and_plain_text() {
        let url = Url::parse("https://example.com/a").unwrap();
        assert_eq!(tab_label(None, Some(&url)), "example.com");
        assert_eq!(tab_label(Some("Hello\0World"), None), "HelloWorld");
        assert_eq!(tab_label(None, None), "New tab");
        assert_eq!(tab_label(Some(&"x".repeat(200)), None).len(), 80);
    }
    #[test]
    fn shortcuts_are_specific_and_preserve_ordinary_typing() {
        use crate::toolbar::*;
        assert_eq!(shortcut("L", true, false, false), Some(FOCUS_ADDRESS));
        assert_eq!(shortcut("D", false, false, true), Some(FOCUS_ADDRESS));
        assert_eq!(shortcut("Tab", true, true, false), Some(PREVIOUS_VIEW));
        assert_eq!(shortcut("T", true, true, false), Some(REOPEN_VIEW));
        assert_eq!(shortcut("W", false, false, false), None);
        assert_eq!(shortcut("L", true, true, false), None);
        assert_eq!(shortcut("K", true, false, false), Some(SEARCH_ADDRESS));
        assert_eq!(shortcut("+", true, true, false), Some(ZOOM_IN));
        assert_eq!(shortcut("-", true, false, false), Some(ZOOM_OUT));
        assert_eq!(shortcut("0", true, false, false), Some(ZOOM_RESET));
        assert_eq!(shortcut("+", false, false, false), None);
        assert_eq!(shortcut("0", true, false, true), None);
    }
}
