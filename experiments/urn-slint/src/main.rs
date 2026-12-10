// SPDX-License-Identifier: MPL-2.0
//! Experimental Hermes-derived frontend. The engine remains URN Engine.
#[cfg(not(windows))]
fn main() {
    eprintln!("URN's Slint engine integration currently requires Windows.");
}

#[cfg(windows)]
slint::include_modules!();

#[cfg(windows)]
mod upstream_ui;
#[cfg(windows)]
mod runtime;
#[cfg(windows)]
use urn_engine::{RequestPolicy, Url};

#[cfg(windows)]
const MAX_TABS: usize = 24;

#[cfg(windows)]
fn fixture_address(input: &str) -> Result<Url, String> {
    if input.len() > 16384 || input.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Invalid fixture address".into());
    }
    let url = Url::parse(input).map_err(|_| "Enter an absolute loopback HTTP URL".to_owned())?;
    if !RequestPolicy::controlled_loopback().allows_url(&url) {
        return Err("This experimental frontend accepts only literal loopback HTTP(S) addresses".into());
    }
    Ok(url)
}

#[cfg(windows)]
fn safe_title(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !matches!(*c,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(120).collect()
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{cell::{Cell, RefCell}, rc::Rc, time::Duration};
    use slint::{ComponentHandle, Image, Model, ModelRc, Timer, TimerMode, VecModel};
    use slint::winit_030::WinitWindowAccessor;
    use talaria_core::BrowserController;
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--content-process") {
        urn_engine::run_content_process(args.get(2).ok_or("missing content process token")?.clone());
        return Ok(());
    }
    slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select()?;
    let window = MainWindow::new()?;
    let controller = Rc::new(RefCell::new(BrowserController::default()));
    let focused = Rc::new(Cell::new(false));
    let runtime = Rc::new(RefCell::new(runtime::Runtime::new()?));
    upstream_ui::connect_ui_callbacks(&window, controller.clone(), focused.clone());
    upstream_ui::connect_native_keyboard_input(&window, controller.clone(), focused.clone());

    let weak = window.as_weak();
    window.on_drag_window(move || {
        if let Some(w) = weak.upgrade() { let _ = w.window().with_winit_window(|native| native.drag_window()); }
    });
    window.on_close_window(|| { let _ = slint::quit_event_loop(); });
    let weak = window.as_weak();
    window.on_appearance_changed(move |mode, gradient| {
        if let Some(w) = weak.upgrade() {
            w.global::<ChromeTheme>().set_mode(mode);
            w.set_new_tab_gradient(gradient);
        }
    });
    let weak = window.as_weak();
    window.on_tab_layout_changed(move |vertical, collapsed| {
        if let Some(w) = weak.upgrade() { w.set_vertical_tabs(vertical); w.set_collapsed_tabs(collapsed); w.invoke_reveal_active_tab(); }
    });
    // Session-only bookmarks, no access to the established native host's profile.
    window.set_profile_available(true);
    let weak = window.as_weak();
    window.on_toggle_bookmark(move || {
        if let Some(w) = weak.upgrade() {
            let address = w.get_committed_address();
            if !address.starts_with("http") || fixture_address(address.as_str()).is_err() { return; }
            let mut entries: Vec<BookmarkTile> = w.get_bookmarks().iter().collect();
            if let Some(i) = entries.iter().position(|b| b.address == address) {
                entries.remove(i); w.set_is_bookmarked(false);
            } else if entries.len() < 128 {
                entries.push(BookmarkTile { address, label: safe_title(w.get_page_title().as_str()).into(), icon: Image::default(), has_icon: false });
                w.set_is_bookmarked(true);
            }
            w.set_bookmarks(ModelRc::new(VecModel::from(entries)));
        }
    });
    let weak = window.as_weak();
    window.on_remove_bookmark(move |address| {
        if let Some(w) = weak.upgrade() {
            let entries: Vec<_> = w.get_bookmarks().iter().filter(|b| b.address != address).collect();
            w.set_is_bookmarked(entries.iter().any(|b| b.address == w.get_committed_address()));
            w.set_bookmarks(ModelRc::new(VecModel::from(entries)));
        }
    });
    if let Some(address) = args.get(1) {
        let url = fixture_address(address)?;
        controller.borrow_mut().queue_navigation(url.as_str()).map_err(|e| e.to_string())?;
    }
    upstream_ui::sync_ui(&window, &controller.borrow());
    let timer = Timer::default();
    let weak = window.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
        if let Some(w) = weak.upgrade() { runtime.borrow_mut().tick(&w, &controller, focused.get()); }
    });
    window.run()?;
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn only_local_fixture_urls() {
        for s in ["http://127.0.0.1:8000/", "http://[::1]:8000/", "about:blank"] {
            assert!(fixture_address(s).is_ok(), "{s}");
        }
        for s in ["https://example.com", "http://localhost", "file:///C:/private", "http://user:pw@127.0.0.1/", "http://127.0.0.1/\n"] {
            assert!(fixture_address(s).is_err(), "{s}");
        }
    }
}
