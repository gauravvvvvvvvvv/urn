// SPDX-License-Identifier: MPL-2.0
//! Only locally defined actions can become commands. Never interpret a page
//! title, bookmark, history entry or address as a command identifier.
type Command = (&'static str, &'static str, &'static str);

pub(super) fn matches(query: &str, vertical: bool) -> Vec<Command> {
    let Some(filter) = query.strip_prefix('>') else {
        return Vec::new();
    };
    let layout = if vertical {
        "Use horizontal tabs"
    } else {
        "Use vertical tabs"
    };
    [
        ("downloads", "Downloads", "Ctrl+J"),
        ("history", "History", "Ctrl+H"),
        ("layout", layout, "Tab layout"),
        ("reopen", "Reopen closed tab", "Ctrl+Shift+T"),
        ("new", "New tab", "Ctrl+T"),
        ("fullscreen", "Toggle fullscreen", "F11"),
        ("zoom-in", "Zoom in", "Ctrl++"),
        ("zoom-out", "Zoom out", "Ctrl+-"),
        ("zoom-reset", "Reset zoom", "Ctrl+0"),
    ]
    .into_iter()
    .filter(|(_, label, hint)| {
        let text = format!("{label} {hint}").to_ascii_lowercase();
        filter.split_whitespace().all(|word| text.contains(word))
    })
    .take(6)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_require_explicit_prefix() {
        for input in [
            "history",
            "http://127.0.0.1/>downloads",
            ">http://localhost",
            ">unknown",
        ] {
            assert!(matches(input, false).is_empty());
        }
    }

    #[test]
    fn filters_by_terms_and_shortcut() {
        assert_eq!(matches("> zoom reset", false)[0].0, "zoom-reset");
        assert_eq!(matches(">ctrl+j", false)[0].0, "downloads");
        assert_eq!(matches(">zoom", false).len(), 3);
        assert_eq!(matches(">", false).len(), 6);
    }

    #[test]
    fn layout_reflects_current_state() {
        assert_eq!(matches(">layout", false)[0].1, "Use vertical tabs");
        assert_eq!(matches(">layout", true)[0].1, "Use horizontal tabs");
    }
}
