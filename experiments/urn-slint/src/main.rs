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
#[path = "../../../crates/urn-browser/src/library.rs"]
mod library;
#[cfg(windows)]
#[path = "../../../crates/urn-browser/src/session_store.rs"]
mod session_store;
#[cfg(windows)]
mod preview_session;
#[cfg(windows)]
#[path = "../../../crates/urn-browser/src/workspace.rs"]
mod workspace;
#[cfg(windows)]
#[path = "../../../crates/urn-browser/src/native_menu.rs"]
mod native_menu;
#[cfg(all(windows, feature = "owned-download"))]
#[path = "../../../crates/urn-browser/src/download_consent.rs"]
mod download_consent;
#[cfg(all(windows, feature = "owned-download"))]
mod download_log;
#[cfg(all(windows, feature = "owned-download"))]
#[path = "../../../crates/urn-browser/src/download_receiver.rs"]
mod download_receiver;
#[cfg(all(windows, feature = "owned-download"))]
#[path = "../../../crates/urn-browser/src/download_sink.rs"]
mod download_sink;
#[cfg(all(windows, feature = "owned-download"))]
#[path = "../../../crates/urn-browser/src/original_fetch_consumer.rs"]
mod original_fetch_consumer;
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
    use slint::{ComponentHandle, Timer, TimerMode};
    use slint::winit_030::WinitWindowAccessor;
    use talaria_core::BrowserController;
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--content-process") {
        if args.len() != 3 || args[2].is_empty() { return Err("Invalid content process bootstrap".into()); }
        urn_engine::run_content_process(args[2].clone());
        return Ok(());
    }
    let mut persistent = false;
    let mut initial_address = None;
    for arg in args.iter().skip(1) {
        if arg == "--preview-profile" && !persistent {
            persistent = true;
        } else if initial_address.is_none() && !arg.starts_with('-') {
            initial_address = Some(fixture_address(arg)?);
        } else {
            return Err("Usage: urn-slint [--preview-profile] [loopback URL]".into());
        }
    }
    let bookmark_path = if persistent {
        let base = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())
            .ok_or("LOCALAPPDATA is unavailable")?;
        let path = std::path::PathBuf::from(base).join("URN").join("slint-local-preview");
        if !path.is_absolute() { return Err("LOCALAPPDATA must be absolute".into()); }
        std::fs::create_dir_all(&path)?;
        Some(path.join("bookmarks.txt"))
    } else { None };
    let appearance_file = Rc::new(bookmark_path.as_ref()
        .map(|path| session_store::AtomicTextFile::open(path.with_file_name("appearance.txt")))
        .transpose()?);
    let appearance = match appearance_file.as_ref() {
        Some(file) => file.read(128)?.map(|text| Appearance::decode(&text)).transpose()?.unwrap_or_default(),
        None => Appearance::default(),
    };
    let store = bookmark_path.as_ref().map(|path| preview_session::PreviewSessionStore::open(path.with_file_name("session.txt"))).transpose()?;
    let snapshot = store.as_ref().and_then(|store| store.initial()).cloned();
    if let Some(snapshot) = &snapshot { validate_preview_session(&snapshot.base)?; }
    let record_history = Rc::new(Cell::new(snapshot.as_ref().map_or(true, |s| s.base.record_history)));
    let store = Rc::new(RefCell::new(store));
    #[cfg(feature = "owned-download")]
    let download_log = download_log::DownloadLog::open(bookmark_path.as_ref().map(|path| path.with_file_name("downloads.txt")))?;
    let library = library::Library::open(bookmark_path)?;
    if library.bookmarks().iter().chain(library.history()).any(|entry| fixture_address(entry.url.as_str()).is_err()) {
        return Err("Preview profile contains non-fixture data".into());
    }
    let library = Rc::new(RefCell::new(library));
    slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select()?;
    let window = MainWindow::new()?;
    let mut restored = BrowserController::default();
    if let Some(snapshot) = &snapshot {
        let addresses = snapshot.base.tabs.iter().map(ToString::to_string).collect::<Vec<_>>();
        restored = BrowserController::from_session(&addresses, snapshot.base.active);
        for (index, (_, pinned)) in snapshot.base.tab_metadata.iter().enumerate() {
            if *pinned { restored.toggle_tab_pin(index); }
        }
    }
    let controller = Rc::new(RefCell::new(restored));
    let focused = Rc::new(Cell::new(false));
    let mut engine_runtime = runtime::Runtime::new()?;
    if let Some(snapshot) = &snapshot { engine_runtime.restore(&controller.borrow(), snapshot); }
    let runtime = Rc::new(RefCell::new(engine_runtime));
    window.set_downloads_available(cfg!(feature = "owned-download"));
    #[cfg(feature = "owned-download")]
    runtime.borrow_mut().attach_download_log(&window, download_log);
    #[cfg(feature = "owned-download")]
    {
        let weak = window.as_weak();
        let handle = runtime.clone();
        window.on_start_download(move |address| {
            if let Some(w) = weak.upgrade() {
                if let Ok(mut runtime) = handle.try_borrow_mut() { runtime.start_download(&w, address.as_str()); }
            }
        });
        let weak = window.as_weak();
        let handle = runtime.clone();
        window.on_cancel_download(move |id| {
            if let Some(w) = weak.upgrade() {
                if let Ok(mut runtime) = handle.try_borrow_mut() { runtime.cancel_download(&w, id); }
            }
        });
        let weak = window.as_weak();
        let handle = runtime.clone();
        let tabs = controller.clone();
        window.on_discard_website_attachment(move || {
            if let Some(w) = weak.upgrade() {
                if let Ok(mut runtime) = handle.try_borrow_mut() { runtime.discard_website_attachment(&w, &tabs); }
            }
        });
        let weak = window.as_weak();
        let handle = runtime.clone();
        window.on_save_pending_attachment(move || {
            if let Some(w) = weak.upgrade() {
                if let Ok(mut runtime) = handle.try_borrow_mut() { runtime.save_pending_attachment(&w); }
            }
        });
        let weak = window.as_weak();
        let handle = runtime.clone();
        window.on_clear_download_log(move || {
            if let Some(w) = weak.upgrade() {
                if let Ok(mut runtime) = handle.try_borrow_mut() { runtime.clear_download_log(&w); }
            }
        });
    }
    upstream_ui::connect_ui_callbacks(&window, controller.clone(), focused.clone());
    upstream_ui::connect_native_keyboard_input(&window, controller.clone(), focused.clone());

    let weak = window.as_weak();
    window.on_drag_window(move || {
        if let Some(w) = weak.upgrade() { let _ = w.window().with_winit_window(|native| native.drag_window()); }
    });
    window.on_close_window(|| { let _ = slint::quit_event_loop(); });
    window.global::<ChromeTheme>().set_mode(appearance.mode);
    window.set_new_tab_gradient(appearance.gradient);
    window.set_vertical_tabs(appearance.vertical);
    window.set_collapsed_tabs(appearance.collapsed);
    let weak = window.as_weak();
    let file = appearance_file.clone();
    window.on_appearance_changed(move |mode, gradient| {
        if let Some(w) = weak.upgrade() {
            w.global::<ChromeTheme>().set_mode(mode);
            w.set_new_tab_gradient(gradient);
            save_appearance(&w, file.as_ref().as_ref());
        }
    });
    let weak = window.as_weak();
    let file = appearance_file.clone();
    window.on_tab_layout_changed(move |vertical, collapsed| {
        if let Some(w) = weak.upgrade() { w.set_vertical_tabs(vertical); w.set_collapsed_tabs(collapsed); w.invoke_reveal_active_tab(); save_appearance(&w, file.as_ref().as_ref()); }
    });
    window.set_profile_available(true);
    refresh_bookmarks(&window, &library.borrow());
    refresh_history(&window, &library.borrow());
    window.set_record_history(record_history.get());
    let weak = window.as_weak();
    let history = library.clone();
    window.on_clear_history(move || {
        if let Some(w) = weak.upgrade() {
            let mut library = history.borrow_mut();
            library.clear_history();
            if let Err(error) = library.flush() { eprintln!("URN preview history storage: {error}"); }
            refresh_history(&w, &library);
            // A previously rendered omnibox model must not retain cleared visits.
            w.invoke_address_edited("".into());
        }
    });
    let weak = window.as_weak();
    let recording = record_history.clone();
    window.on_history_recording_changed(move |enabled| {
        recording.set(enabled);
        if let Some(w) = weak.upgrade() { w.set_record_history(enabled); }
    });
    let weak = window.as_weak();
    let bookmarks = library.clone();
    let bookmark_runtime = runtime.clone();
    let bookmark_controller = controller.clone();
    window.on_toggle_bookmark(move || {
        if let Some(w) = weak.upgrade() {
            let controller = bookmark_controller.borrow();
            let tab = controller.active_tab_id();
            if !matches!(controller.active_state().load_state(), talaria_core::LoadState::Loaded)
                || controller.has_pending_document_change(tab) { return; }
            let Ok(runtime) = bookmark_runtime.try_borrow() else { return; };
            let Some(url) = runtime.confirmed_url(tab).cloned() else { return; };
            if !matches!(url.scheme(), "http" | "https") || url.as_str() != controller.active_state().url() { return; }
            let mut library = bookmarks.borrow_mut();
            let result = library.toggle_bookmark(&url, Some(w.get_page_title().as_str()))
                .and_then(|_| library.flush());
            if let Err(error) = result { eprintln!("URN preview bookmark storage: {error}"); }
            refresh_bookmarks(&w, &library);
        }
    });
    let weak = window.as_weak();
    let bookmarks = library.clone();
    window.on_remove_bookmark(move |address| {
        if let Some(w) = weak.upgrade() {
            let Ok(url) = fixture_address(address.as_str()) else { return; };
            let mut library = bookmarks.borrow_mut();
            if library.contains(&url) {
                let result = library.toggle_bookmark(&url, None).and_then(|_| library.flush());
                if let Err(error) = result { eprintln!("URN preview bookmark storage: {error}"); }
                refresh_bookmarks(&w, &library);
            }
        }
    });
    if let Some(url) = initial_address {
        controller.borrow_mut().queue_navigation(url.as_str()).map_err(|e| e.to_string())?;
    }
    upstream_ui::sync_ui(&window, &controller.borrow());
    let timer = Timer::default();
    let weak = window.as_weak();
    let tick_runtime = runtime.clone();
    let tick_controller = controller.clone();
    let tick_library = library.clone();
    let tick_store = store.clone();
    let tick_record = record_history.clone();
    let last_save = Cell::new(std::time::Instant::now());
    timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
        if let Some(w) = weak.upgrade() {
            // Native menus/dialogs may dispatch nested window messages.
            let Ok(mut runtime) = tick_runtime.try_borrow_mut() else { return; };
            runtime.tick(&w, &tick_controller, focused.get());
            let visits = runtime.take_completed();
            if tick_record.get() && !visits.is_empty() {
                let mut library = tick_library.borrow_mut();
                let mut changed = false;
                for (url, title) in visits { changed |= library.visit(&url, Some(&title)); }
                if changed {
                    refresh_history(&w, &library);
                    if let Err(error) = library.flush() { eprintln!("URN preview history storage: {error}"); }
                }
            }
            if last_save.get().elapsed() >= Duration::from_secs(1) {
                last_save.set(std::time::Instant::now());
                if let Some(store) = tick_store.borrow_mut().as_mut() {
                    let snapshot = runtime.snapshot(&tick_controller.borrow(), tick_record.get());
                    if let Err(error) = store.save(&snapshot) { eprintln!("URN preview session storage: {error}"); }
                }
            }
        }
    });
    window.run()?;
    timer.stop();
    #[cfg(feature = "owned-download")]
    { let mut runtime = runtime.borrow_mut(); runtime.shutdown_download(); runtime.flush_download_log()?; }
    if let Some(store) = store.borrow_mut().as_mut() {
        store.save(&runtime.borrow().snapshot(&controller.borrow(), record_history.get()))?;
    }
    library.borrow_mut().flush()?;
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


#[cfg(windows)]
fn refresh_bookmarks(w: &MainWindow, library: &library::Library) {
    use slint::{Image, ModelRc, VecModel};
    let current = fixture_address(w.get_committed_address().as_str()).ok();
    w.set_is_bookmarked(current.as_ref().is_some_and(|url| library.contains(url)));
    let entries = library.bookmarks().iter()
        .map(|entry| BookmarkTile { address: entry.url.as_str().into(), label: entry.label().into(),
            icon: Image::default(), has_icon: false }).collect::<Vec<_>>();
    w.set_bookmarks(ModelRc::new(VecModel::from(entries)));
}


#[cfg(windows)]
#[derive(Debug, Default, PartialEq, Eq)]
struct Appearance { mode: i32, gradient: bool, vertical: bool, collapsed: bool }

#[cfg(windows)]
impl Appearance {
    fn decode(text: &str) -> std::io::Result<Self> {
        let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid preview appearance");
        let mut lines = text.split_terminator('\n');
        if !text.ends_with('\n') || lines.next() != Some("URN-SLINT-APPEARANCE-1") { return Err(invalid()); }
        let mode = match lines.next() { Some("0") => 0, Some("1") => 1, Some("2") => 2, _ => return Err(invalid()) };
        let flag = |value: Option<&str>| match value { Some("0") => Ok(false), Some("1") => Ok(true), _ => Err(invalid()) };
        let result = Self { mode, gradient: flag(lines.next())?, vertical: flag(lines.next())?, collapsed: flag(lines.next())? };
        if lines.next().is_some() { return Err(invalid()); }
        Ok(result)
    }
    fn encode(&self) -> String {
        format!("URN-SLINT-APPEARANCE-1\n{}\n{}\n{}\n{}\n", self.mode,
            u8::from(self.gradient), u8::from(self.vertical), u8::from(self.collapsed))
    }
}

#[cfg(windows)]
fn save_appearance(w: &MainWindow, file: Option<&session_store::AtomicTextFile>) {
    use slint::ComponentHandle;
    let Some(file) = file else { return; };
    let appearance = Appearance { mode: w.global::<ChromeTheme>().get_mode(),
        gradient: w.get_new_tab_gradient(), vertical: w.get_vertical_tabs(), collapsed: w.get_collapsed_tabs() };
    if let Err(error) = file.replace(&appearance.encode()) { eprintln!("URN preview appearance storage: {error}"); }
}

#[cfg(all(test, windows))]
#[test]
fn appearance_rejects_unknown_versions_and_invalid_flags() {
    let value = Appearance { mode: 2, gradient: true, vertical: true, collapsed: false };
    assert_eq!(Appearance::decode(&value.encode()).unwrap(), value);
    for raw in ["URN-SLINT-APPEARANCE-2\n0\n0\n0\n0\n", "URN-SLINT-APPEARANCE-1\n3\n0\n0\n0\n",
        "URN-SLINT-APPEARANCE-1\n0\n0\n2\n0\n", "URN-SLINT-APPEARANCE-1\n0\n0\n0\n0"] {
        assert!(Appearance::decode(raw).is_err());
    }
}


#[cfg(windows)]
fn validate_preview_session(snapshot: &session_store::Snapshot) -> std::io::Result<()> {
    let mut unpinned_seen = false;
    let valid = !snapshot.tabs.is_empty() && snapshot.tabs.len() <= MAX_TABS
        && snapshot.active < snapshot.tabs.len()
        && snapshot.tab_metadata.len() == snapshot.tabs.len()
        && snapshot.tabs.iter().all(|url| fixture_address(url.as_str()).is_ok())
        && snapshot.tab_metadata.iter().all(|(workspace, pinned)| {
            let valid = *workspace == 0 && !(*pinned && unpinned_seen);
            unpinned_seen |= !*pinned;
            valid
        });
    if valid { Ok(()) } else {
        Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid Slint fixture session"))
    }
}

#[cfg(windows)]
fn refresh_history(w: &MainWindow, library: &library::Library) {
    use slint::{ModelRc, VecModel};
    let entries = library.history().iter().map(|entry| AddressSuggestion {
        address: entry.url.as_str().into(), label: entry.label().into(), tab_index: -1, command: Default::default(),
    }).collect::<Vec<_>>();
    w.set_recent_pages(ModelRc::new(VecModel::from(entries)));
}

#[cfg(all(test, windows))]
#[test]
fn preview_session_rejects_external_urls_and_unordered_pins() {
    let mut snapshot = session_store::Snapshot {
        active: 1, tabs: vec![Url::parse("about:blank").unwrap(), Url::parse("http://127.0.0.1:8765/").unwrap()],
        tab_metadata: vec![(0, true), (0, false)], record_history: true,
    };
    assert!(validate_preview_session(&snapshot).is_ok());
    snapshot.tab_metadata = vec![(0, false), (0, true)];
    assert!(validate_preview_session(&snapshot).is_err());
    snapshot.tab_metadata = vec![(0, true), (0, false)];
    snapshot.tabs[1] = Url::parse("https://example.com/").unwrap();
    assert!(validate_preview_session(&snapshot).is_err());
}
