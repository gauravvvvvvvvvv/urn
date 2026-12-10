// SPDX-License-Identifier: MPL-2.0
//! Host-thread bridge from the imported Talaria controller to URN Engine.
//! Software frame readback is deliberate for this first integration.
use std::{cell::RefCell, collections::{HashMap, HashSet}};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer, ComponentHandle};
use slint::winit_030::WinitWindowAccessor;
use talaria_core::{BrowserCommand as Command, BrowserController, BrowserEvent, LoadState, TabId};
use urn_engine::{EngineConfig, EngineError, Event, Input, MouseButton, NavigationState, Point,
    RequestPolicy, Session, ViewEvent, ViewId, Viewport, start_offscreen};

pub struct Runtime {
    #[cfg(feature = "owned-download")]
    downloads: std::collections::BTreeMap<i32, ActiveDownload>,
    #[cfg(feature = "owned-download")]
    next_download: i32,
    #[cfg(feature = "owned-download")]
    download_rows: std::rc::Rc<slint::VecModel<crate::DownloadRow>>,
    #[cfg(feature = "owned-download")]
    download_log: crate::download_log::DownloadLog,
    #[cfg(feature = "owned-download")]
    automatic_receiving: bool,
    #[cfg(feature = "owned-download")]
    automatic_owner: Option<(ViewId, urn_engine::Url)>,
    #[cfg(feature = "owned-download")]
    automatic_pending: Option<(urn_engine::Url, Vec<u8>, std::time::Instant)>,
    engine: Box<dyn Session>,
    views: HashMap<TabId, ViewId>,
    zoom: HashMap<TabId, f32>,
    active: Option<TabId>,
    viewport: Viewport,
    frames: FrameRequests<ViewId>,
    awaiting_url: HashSet<ViewId>,
    committed: HashMap<TabId, urn_engine::Url>,
    pending_history: HashMap<TabId, urn_engine::UrlHistory>,
    #[cfg(feature = "url-session-restore")]
    history_restore_started: HashMap<TabId, std::time::Instant>,
    completed: Vec<(urn_engine::Url, String)>,
    dirty: bool,
    logical: (f32, f32),
}

impl Runtime {
    pub fn new() -> Result<Self, EngineError> {
        let viewport = Viewport::new(1024, 640, 1.0)?;
        let engine = start_offscreen(EngineConfig {
            policy: RequestPolicy::controlled_loopback(),
            experimental_multiprocess: true,
            native_context_menus: true,
            ..Default::default()
        }, viewport)?;
        Ok(Self {
            #[cfg(feature = "owned-download")]
            downloads: Default::default(),
            #[cfg(feature = "owned-download")]
            next_download: 1,
            #[cfg(feature = "owned-download")]
            download_rows: Default::default(),
            #[cfg(feature = "owned-download")]
            download_log: crate::download_log::DownloadLog::default(),
            #[cfg(feature = "owned-download")]
            automatic_receiving: false,
            #[cfg(feature = "owned-download")]
            automatic_owner: None,
            #[cfg(feature = "owned-download")]
            automatic_pending: None,
            engine: Box::new(engine), views: HashMap::new(), zoom: HashMap::new(),
            active: None, viewport, frames: FrameRequests::default(), awaiting_url: HashSet::new(), committed: HashMap::new(), pending_history: HashMap::new(),
            #[cfg(feature = "url-session-restore")]
            history_restore_started: HashMap::new(),
            completed: Vec::new(), dirty: true, logical: (1024., 640.) })
    }

    /// Seed only validated, previously saved addresses. No network until selection.
    pub fn restore(&mut self, controller: &BrowserController, snapshot: &crate::preview_session::PreviewSnapshot) {
        for ((tab, url), history) in controller.tabs().zip(&snapshot.base.tabs).zip(&snapshot.histories) {
            self.committed.insert(tab.id(), url.clone());
            if let Some(history) = history { self.pending_history.insert(tab.id(), history.clone()); }
        }
    }

    pub fn snapshot(&self, controller: &BrowserController, record_history: bool) -> crate::preview_session::PreviewSnapshot {
        let blank = urn_engine::Url::parse("about:blank").expect("static URL");
        let active = controller.tabs().position(|tab| tab.id() == controller.active_tab_id()).unwrap_or(0);
        let base = crate::session_store::Snapshot {
            active,
            tabs: controller.tabs().map(|tab| self.committed.get(&tab.id()).cloned().unwrap_or_else(|| blank.clone())).collect(),
            tab_metadata: controller.tabs().map(|tab| (0, tab.pinned())).collect(),
            record_history,
        };
        let histories = controller.tabs().zip(&base.tabs).map(|(tab, url)| {
            let history = self.pending_history.get(&tab.id()).cloned().or_else(||
                self.views.get(&tab.id()).and_then(|id| self.engine.history_snapshot(*id)));
            history.filter(|history| history.entries.get(history.current) == Some(url))
        }).collect();
        crate::preview_session::PreviewSnapshot { base, histories }
    }

    pub fn confirmed_url(&self, tab: TabId) -> Option<&urn_engine::Url> {
        let view = self.views.get(&tab)?;
        if self.awaiting_url.contains(view) { return None; }
        self.committed.get(&tab)
    }

    pub fn take_completed(&mut self) -> Vec<(urn_engine::Url, String)> {
        std::mem::take(&mut self.completed)
    }

    fn ensure(&mut self, tab: TabId) -> Result<ViewId, EngineError> {
        if let Some(id) = self.views.get(&tab) { return Ok(*id); }
        let id = self.engine.create_view(self.viewport)?;
        self.views.insert(tab, id);
        Ok(id)
    }

    fn create_at(&mut self, tab: TabId, viewport: Viewport, url: &urn_engine::Url) -> Result<ViewId, EngineError> {
        let id = self.engine.create_view_at(viewport, url)?;
        self.views.insert(tab, id);
        if url.as_str() != "about:blank" { self.awaiting_url.insert(id); }
        Ok(id)
    }

    fn point(&self, x: f32, y: f32) -> Point {
        Point { x: x * self.viewport.width() as f32 / self.logical.0,
            y: y * self.viewport.height() as f32 / self.logical.1 }
    }

    fn execute(&mut self, tab: TabId, command: Command) -> Result<(), EngineError> {
        // Queued input always belongs to the original tab, never the new selection.
        if self.active != Some(tab) && !matches!(&command, Command::Navigate { .. }) { return Ok(()); }
        if let Command::Navigate { url } = &command {
            if !self.views.contains_key(&tab) {
                let url = crate::fixture_address(url).map_err(|_| EngineError::NavigationDenied)?;
                self.create_at(tab, self.viewport, &url)?;
                return Ok(());
            }
        }
        let id = self.ensure(tab)?;
        match command {
            Command::Navigate { url } => {
                let url = crate::fixture_address(&url).map_err(|_| EngineError::NavigationDenied)?;
                self.frames.invalidate();
                if let Err(error) = self.engine.navigate(id, &url) {
                    self.awaiting_url.remove(&id);
                    return Err(error);
                }
                if url.as_str() != "about:blank" { self.awaiting_url.insert(id); }
                else { self.awaiting_url.remove(&id); }
                self.dirty = true;
                Ok(())
            }
            Command::GoBack | Command::GoForward | Command::Reload => {
                self.frames.invalidate();
                self.dirty = true;
                match command {
                    Command::GoBack => self.engine.back(id),
                    Command::GoForward => self.engine.forward(id),
                    _ => self.engine.reload(id),
                }
            }
            Command::Zoom(action) => {
                use talaria_core::ZoomAction;
                let old = self.zoom.get(&tab).copied().unwrap_or(1.0);
                let new = match action { ZoomAction::In => (old * 1.2).min(3.0),
                    ZoomAction::Out => (old / 1.2).max(0.3), ZoomAction::Reset => 1.0 };
                self.engine.set_page_zoom(id, new)?;
                self.zoom.insert(tab, new);
                self.frames.invalidate();
                self.dirty = true;
                Ok(())
            }
            Command::PointerMoved { x, y } => self.engine.input(id, Input::PointerMoved(self.point(x,y))),
            Command::PointerButton { action, button, x, y } => {
                use talaria_core::{PointerButton, PointerButtonAction};
                let button = match button { PointerButton::Left => MouseButton::Left,
                    PointerButton::Middle => MouseButton::Middle, PointerButton::Right => MouseButton::Right,
                    PointerButton::Other => return Ok(()) };
                self.engine.input(id, Input::PointerButton { point: self.point(x,y), button, pressed: action == PointerButtonAction::Down })
            }
            Command::Scrolled { delta_x, delta_y, x, y } =>
                self.engine.input(id, Input::Wheel { point: self.point(x,y), dx: delta_x as f64, dy: delta_y as f64, lines: false }),
            Command::FocusChanged { focused } => self.engine.focus(id, focused),
            Command::KeyboardInput(k) => self.engine.input(id, Input::Keyboard(keyboard(k))),
            Command::ImeInput(event) => {
                use talaria_core::{ImeInput, CompositionState as T};
                use keyboard_types::{CompositionEvent, CompositionState as K};
                let (state, data) = match event {
                    ImeInput::Composition { state, data } => (match state { T::Start => K::Start, T::Update => K::Update, T::End => K::End }, data),
                    ImeInput::Dismissed => (K::End, String::new()),
                };
                self.engine.input(id, Input::Composition(CompositionEvent { state, data }))
            }
            Command::ExitFullscreen => Ok(()), // host fullscreen is managed by imported chrome
        }
    }

    pub fn tick(&mut self, w: &crate::MainWindow, controller: &RefCell<BrowserController>, focused: bool) {
        #[cfg(feature = "owned-download")]
        { self.poll_download(w); self.poll_automatic_download(w, controller); }
        if let Err(err) = self.step(w, controller, focused) {
            w.set_content_message(format!("Engine bridge: {err}").into());
        }
    }

    fn step(&mut self, w: &crate::MainWindow, c: &RefCell<BrowserController>, focused: bool) -> Result<(), EngineError> {
        let logical = (w.get_web_view_width(), w.get_web_view_height());
        if logical.0 < 1. || logical.1 < 1. || !logical.0.is_finite() || !logical.1.is_finite() { return Ok(()); }
        self.logical = logical;
        let native_scale = w.window().with_winit_window(|window| window.scale_factor() as f32).unwrap_or(1.);
        let scale = native_scale.min(4096. / logical.0).min(4096. / logical.1).max(0.1);
        let viewport = Viewport::new((logical.0 * scale).round().clamp(1., 4096.) as u32,
            (logical.1 * scale).round().clamp(1., 4096.) as u32, scale)?;
        let (active, alive) = {
            let c = c.borrow();
            (c.active_tab_id(), c.tabs().map(|t| t.id()).collect::<HashSet<_>>())
        };
        self.committed.retain(|tab, _| alive.contains(tab));
        self.pending_history.retain(|tab, _| alive.contains(tab));
        #[cfg(feature = "url-session-restore")]
        self.history_restore_started.retain(|tab, _| alive.contains(tab));
        let closed: Vec<_> = self.views.iter().filter(|(t,_)| !alive.contains(t)).map(|(t,id)| (*t,*id)).collect();
        for (tab,id) in closed {
            if self.active == Some(tab) { self.engine.show(None)?; self.active = None; }
            self.engine.destroy_view(id)?;
            self.views.remove(&tab); self.zoom.remove(&tab); self.awaiting_url.remove(&id);
            self.committed.remove(&tab);
            self.frames.forget(id);
        }
        let mut changed = false;
        let new_view = !self.views.contains_key(&active);
        let initial_navigation = if new_view { c.borrow_mut().take_leading_navigation(active) } else { None };
        if initial_navigation.is_some() { self.pending_history.remove(&active); }
        let restored = if new_view && initial_navigation.is_none() && !c.borrow().pending_navigations().any(|tab| tab == active) {
            self.committed.get(&active).cloned()
                .filter(|url| url.as_str() != "about:blank" || self.pending_history.contains_key(&active))
        } else { None };
        // Create the restored current document directly, without inserting
        // a synthetic initial blank history entry or replaying earlier URLs.
        let requested = initial_navigation.as_ref().and_then(|url| crate::fixture_address(url).ok());
        if initial_navigation.is_some() && requested.is_none() {
            c.borrow_mut().handle_event(active, BrowserEvent::LoadStateChanged {
                state: LoadState::Failed { message: "Navigation denied".into() },
            });
            changed = true;
        }
        let id = if let Some(url) = requested.or(restored) {
            let id = self.create_at(active, viewport, &url)?;
            if url.as_str() != "about:blank" {
                c.borrow_mut().handle_event(active, BrowserEvent::LoadStateChanged { state: LoadState::Loading });
            }
            changed = true;
            id
        } else { self.ensure(active)? };
        if self.active != Some(active) {
            self.frames.invalidate();
            if let Some(old) = self.active.and_then(|tab| self.views.get(&tab).copied()) {
                self.engine.focus(old, false)?;
            }
            self.engine.show(Some(id))?;
            self.active = Some(active);
            self.engine.focus(id, focused)?;
            self.engine.resize(id, viewport)?;
            self.dirty = true;
            changed = true;
        } else if viewport != self.viewport {
            self.frames.invalidate();
            self.engine.resize(id, viewport)?;
            self.dirty = true;
        }
        self.viewport = viewport;
        #[cfg(feature = "owned-download")]
        self.engine.set_auto_download_view(
            if !self.automatic_receiving && self.automatic_pending.is_none()
                && !self.downloads.values().any(|job| job.automatic) { Some(id) }
            else { None }
        )?;
        for _ in 0..128 {
            let command = c.borrow_mut().next_command();
            let Some(command) = command else { break };
            let tab = command.tab_id();
            if !alive.contains(&tab) { continue; }
            let changes_document = matches!(command.command(), Command::Navigate { .. } | Command::GoBack | Command::GoForward | Command::Reload);
            #[cfg(feature = "url-session-restore")]
            if changes_document && self.history_restore_started.contains_key(&tab) {
                c.borrow_mut().defer_command(command);
                break;
            }
            let action = command.into_command();
            if changes_document { self.pending_history.remove(&tab); }
            let navigation = matches!(&action, Command::Navigate { .. });
            if navigation {
                c.borrow_mut().handle_event(tab, BrowserEvent::LoadStateChanged { state: LoadState::Loading });
                changed = true;
            }
            if let Err(err) = self.execute(tab, action) {
                if navigation {
                    c.borrow_mut().handle_event(tab, BrowserEvent::LoadStateChanged { state: LoadState::Failed { message: err.to_string() } });
                    changed = true;
                }
            }
        }
        let mut frame = None;
        let mut loaded = Vec::new();
        for event in self.engine.poll() {
            let Event::View { id: source, event } = event else { continue };
            let Some(tab) = self.views.iter().find_map(|(t,v)| (*v == source).then_some(*t)) else { continue };
            let is_active = tab == active;
            let event = match event {
                ViewEvent::UrlChanged(url) => {
                    if self.awaiting_url.contains(&source) && url.as_str() == "about:blank" { continue; }
                    self.awaiting_url.remove(&source);
                    if is_active { self.frames.invalidate(); frame = None; }
                    if !RequestPolicy::controlled_loopback().allows_url(&url) { continue; }
                    if self.pending_history.get(&tab).is_some_and(|history| history.entries.get(history.current) != Some(&url)) {
                        self.pending_history.remove(&tab);
                    }
                    self.committed.insert(tab, url.clone());
                    self.dirty |= is_active;
                    BrowserEvent::AddressChanged { url: if url.as_str() == "about:blank" { String::new() } else { url.to_string() } }
                }
                ViewEvent::TitleChanged(title) => BrowserEvent::PageTitleChanged { title },
                ViewEvent::HistoryChanged { back, forward } => BrowserEvent::HistoryChanged { can_go_back: back, can_go_forward: forward },
                ViewEvent::LoadState(state) => {
                    if is_active && matches!(state, NavigationState::Started) {
                        self.frames.invalidate(); frame = None;
                    }
                    self.dirty |= is_active;
                    if matches!(state, NavigationState::Complete) && !self.awaiting_url.contains(&source) {
                        if let Some(url) = self.committed.get(&tab) { loaded.push((tab, url.clone())); }
                    }
                    BrowserEvent::LoadStateChanged { state: match state {
                        NavigationState::Started | NavigationState::HeadParsed => LoadState::Loading,
                        NavigationState::Complete => LoadState::Loaded,
                        NavigationState::Stopped => LoadState::Idle,
                    } }
                }
                ViewEvent::NavigationBlocked | ViewEvent::Crashed => {
                    self.awaiting_url.remove(&source);
                    if is_active { self.frames.invalidate(); frame = None; }
                    BrowserEvent::LoadStateChanged { state: LoadState::Failed { message: "Navigation blocked or renderer stopped".into() } }
                }
                ViewEvent::FrameReady => { self.dirty |= is_active; continue; }
                ViewEvent::Screenshot(result) => {
                    let current = self.frames.complete(source);
                    if is_active && !current { self.dirty = true; }
                    if is_active && current {
                        if let Ok(image) = result {
                            if image.width == viewport.width() && image.height == viewport.height()
                                && image.rgba.len() == image.width as usize * image.height as usize * 4 {
                                frame = Some(image);
                            } else { self.dirty = true; }
                        } else { self.dirty = true; }
                    }
                    continue;
                }
                _ => continue,
            };
            c.borrow_mut().handle_event(tab, event);
            changed = true;
        }
        {
            let controller = c.borrow();
            for (tab, url) in loaded {
                if !matches!(url.scheme(), "http" | "https") { continue; }
                if let Some(state) = controller.tabs().find(|t| t.id() == tab).map(|t| t.state()) {
                    if matches!(state.load_state(), LoadState::Loaded)
                        && state.url() == url.as_str() {
                        self.completed.push((url, state.page_title().to_owned()));
                    }
                }
            }
        }
        #[cfg(feature = "url-session-restore")]
        self.advance_history_restores(w, c);
        #[cfg(not(feature = "url-session-restore"))]
        {
            // The ordinary preview can save real history but cannot install
            // a saved stack until built with the patched constellation API.
            self.pending_history.retain(|tab, _| self.views.get(tab)
                .and_then(|id| self.engine.history_snapshot(*id)).is_none());
        }
        if changed { crate::upstream_ui::sync_ui(w, &c.borrow()); }
        // Servo retains the action objects; chrome only presents bounded labels
        // and resolves the same one-use view/token pair. Never dispatch a page
        // menu action into a different selected tab or queued navigation.
        if let Some(prompt) = self.engine.context_menu(id) {
            let allowed = w.get_web_view_visible() && !self.awaiting_url.contains(&id)
                && c.borrow().active_tab_id() == active && !c.borrow().has_pending_document_change(active);
            let selected = if allowed {
                let displayed = ((logical.0 * native_scale).round().max(1.) as u32,
                    (logical.1 * native_scale).round().max(1.) as u32);
                owner_hwnd(w).and_then(|owner| crate::native_menu::choose_in_composited_view(
                    owner, &prompt, displayed, (viewport.width(), viewport.height())))
            } else { None };
            let selected = selected.filter(|_| {
                let controller = c.borrow();
                controller.active_tab_id() == active && !controller.has_pending_document_change(active)
            });
            self.engine.resolve_context_menu(id, prompt.token, selected)?;
            // Modal Windows menus can dispatch nested chrome events.
            // Don't publish a captured frame after a possible selection change.
            self.frames.invalidate();
            self.dirty = true;
            return Ok(());
        }
        let show_page = {
            let c = c.borrow();
            !c.active_state().url().is_empty() && !matches!(c.active_state().load_state(), LoadState::Failed { .. })
        };
        if show_page && !self.awaiting_url.contains(&id) {
            if let Some(frame) = frame {
                let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(frame.width, frame.height);
                pixels.make_mut_bytes().copy_from_slice(&frame.rgba);
                w.set_web_view_texture(Image::from_rgba8(pixels));
                w.set_web_view_visible(true);
            }
            if self.dirty && !self.frames.pending(id) {
                self.engine.request_screenshot(id)?;
                self.frames.begin(id);
                self.dirty = false;
            }
        }
        Ok(())
    }
}

fn keyboard(k: talaria_core::KeyboardInput) -> keyboard_types::KeyboardEvent {
    use keyboard_types::{Code, Key, KeyState, Location, Modifiers, NamedKey, KeyboardEvent};
    use talaria_core::{KeyLocation as L, KeyState as S};
    let key = k.key.parse::<NamedKey>().map(Key::Named).unwrap_or_else(|_| Key::Character(k.key));
    let mut modifiers = Modifiers::empty();
    modifiers.set(Modifiers::ALT, k.modifiers.alt);
    modifiers.set(Modifiers::CONTROL, k.modifiers.control);
    modifiers.set(Modifiers::META, k.modifiers.meta);
    modifiers.set(Modifiers::SHIFT, k.modifiers.shift);
    KeyboardEvent { key, code: k.code.parse::<Code>().unwrap_or(Code::Unidentified),
        state: match k.state { S::Down => KeyState::Down, S::Up => KeyState::Up },
        location: match k.location { L::Standard => Location::Standard, L::Left => Location::Left, L::Right => Location::Right, L::Numpad => Location::Numpad },
        modifiers, repeat: k.repeat, is_composing: k.is_composing }
}


// Screenshot events carry a view ID but no request serial. Keep at most one
// outstanding request per view and never replace it before its reply arrives.
// A selection/navigation/resize change invalidates outstanding frame epochs.
struct FrameRequests<V> {
    epoch: u64,
    pending: HashMap<V, u64>,
}

impl<V: Eq + std::hash::Hash + Copy> Default for FrameRequests<V> {
    fn default() -> Self { Self { epoch: 0, pending: HashMap::new() } }
}

impl<V: Eq + std::hash::Hash + Copy> FrameRequests<V> {
    fn invalidate(&mut self) { self.epoch = self.epoch.wrapping_add(1); }
    fn pending(&self, view: V) -> bool { self.pending.contains_key(&view) }
    fn begin(&mut self, view: V) {
        debug_assert!(!self.pending(view));
        self.pending.insert(view, self.epoch);
    }
    fn complete(&mut self, view: V) -> bool {
        self.pending.remove(&view) == Some(self.epoch)
    }
    fn forget(&mut self, view: V) { self.pending.remove(&view); }
}

#[cfg(test)]
mod frame_tests {
    use super::FrameRequests;

    #[test]
    fn another_tab_can_request_while_old_tab_is_pending() {
        let mut frames = FrameRequests::<u64>::default();
        frames.begin(1);
        frames.invalidate();
        assert!(frames.pending(1));
        assert!(!frames.pending(2));
        frames.begin(2);
        assert!(!frames.complete(1));
        assert!(frames.complete(2));
    }

    #[test]
    fn switching_back_or_resizing_rejects_old_frame() {
        let mut frames = FrameRequests::<u64>::default();
        frames.begin(1);
        frames.invalidate();
        frames.invalidate();
        assert!(!frames.complete(1));
        frames.begin(1);
        assert!(frames.complete(1));
        assert!(!frames.complete(1));
    }

    #[test]
    fn destroying_view_drops_pending_frame() {
        let mut frames = FrameRequests::<u64>::default();
        frames.begin(1);
        frames.forget(1);
        assert!(!frames.pending(1));
        assert!(!frames.complete(1));
    }
}


pub(crate) fn owner_hwnd(w: &crate::MainWindow) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    w.window().with_winit_window(|window| {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as windows_sys::Win32::Foundation::HWND),
            _ => None,
        }
    }).flatten()
}


#[cfg(feature = "owned-download")]
struct ActiveDownload {
    job: crate::download_consent::DownloadJob,
    done: std::sync::mpsc::Receiver<crate::download_consent::DownloadReport>,
    received: std::sync::Arc<std::sync::atomic::AtomicU64>,
    displayed_bytes: u64,
    cancelling: bool,
    automatic: bool,
}

#[cfg(feature = "owned-download")]
const MAX_DOWNLOADS: usize = 4; // Keep one worker slot available for website attachments.

#[cfg(feature = "owned-download")]
impl Runtime {
    pub fn attach_download_log(&mut self, w: &crate::MainWindow, log: crate::download_log::DownloadLog) {
        self.download_log = log;
        self.refresh_download_log(w);
        w.set_active_downloads(slint::ModelRc::from(self.download_rows.clone()));
        self.refresh_downloads(w);
    }

    pub fn flush_download_log(&mut self) -> std::io::Result<()> { self.download_log.flush() }

    fn persist_download_log(&mut self, w: &crate::MainWindow) {
        if let Err(error) = self.flush_download_log() {
            eprintln!("URN preview download log: {error}");
            w.set_download_storage_error(true);
        } else { w.set_download_storage_error(false); }
    }

    pub fn start_download(&mut self, w: &crate::MainWindow, input: &str) {
        use std::sync::{Arc, atomic::{AtomicU64, Ordering}, mpsc};
        if !self.direct_download_available() { return; }
        let Ok(source) = crate::fixture_address(input) else {
            w.set_download_status("Enter an absolute loopback HTTP(S) attachment URL.".into());
            return;
        };
        if !matches!(source.scheme(), "http" | "https") || source.fragment().is_some() {
            w.set_download_status("Use an HTTP(S) attachment URL without a fragment.".into());
            return;
        }
        let Some(owner) = owner_hwnd(w) else {
            w.set_download_status("Native Save As window unavailable.".into());
            return;
        };
        w.set_download_status("Choose a destination in Save As.".into());
        let received = Arc::new(AtomicU64::new(0));
        let progress = received.clone();
        let (send, done) = mpsc::channel();
        let result = crate::download_consent::start_direct_job_reporting(
            owner, &source, self.engine.as_mut(),
            move |bytes| progress.store(bytes, Ordering::Relaxed),
            move |report| { let _ = send.send(report); },
        );
        match result {
            Ok(Some(job)) => {
                self.add_download(w, ActiveDownload { job, done, received, displayed_bytes: 0, cancelling: false, automatic: false });
                w.set_download_status("Saving attachment: 0 bytes received.".into());
            }
            Ok(None) => {
                w.set_download_status("Save As cancelled; no request sent.".into());
            }
            Err(_) => {
                w.set_download_status("Attachment could not start. Choose a new local file.".into());
            }
        }
    }

    pub fn discard_website_attachment(&mut self, w: &crate::MainWindow, controller: &RefCell<BrowserController>) {
        if self.automatic_receiving || self.automatic_pending.is_some() {
            self.engine.cancel_auto_download();
            if let Some((view, source)) = self.automatic_owner.take() {
                self.restore_after_attachment(w, controller, Some(view), &source);
            }
            self.automatic_receiving = false;
            self.automatic_pending = None;
            w.set_pending_attachment(false);
            self.refresh_downloads(w);
            self.record_download(w, "Original attachment discarded; no file published.".to_owned());
        }
    }

    pub fn cancel_download(&mut self, w: &crate::MainWindow, id: i32) {
        if let Some(active) = self.downloads.get_mut(&id) {
            if active.cancelling { return; }
            active.cancelling = true;
            if active.job.cancel() {
                w.set_download_status("Cancelling attachment…".into());
            } else {
                w.set_download_status("Attachment is already finalizing…".into());
            }
            self.refresh_downloads(w);
        }
    }

    pub fn clear_download_log(&mut self, w: &crate::MainWindow) {
        if self.downloads.is_empty() && !self.automatic_receiving && self.automatic_pending.is_none() {
            self.download_log.clear();
            self.refresh_download_log(w);
            self.persist_download_log(w);
            w.set_download_status("No attachment started".into());
        }
    }

    fn direct_download_available(&self) -> bool {
        self.next_download < i32::MAX
            && self.downloads.len() < MAX_DOWNLOADS
            && self.downloads.values().filter(|job| !job.automatic).count() < MAX_DOWNLOADS - 1
    }

    fn add_download(&mut self, w: &crate::MainWindow, job: ActiveDownload) {
        self.downloads.insert(self.next_download, job);
        self.next_download += 1;
        self.refresh_downloads(w);
    }

    fn refresh_downloads(&self, w: &crate::MainWindow) {
        use slint::Model;
        w.set_download_start_available(self.direct_download_available());
        w.set_download_active(!self.downloads.is_empty() || self.automatic_receiving || self.automatic_pending.is_some());
        w.set_website_attachment_active(self.automatic_receiving || self.automatic_pending.is_some());
        w.set_website_save_available(self.downloads.len() < MAX_DOWNLOADS && self.next_download < i32::MAX);
        let rows = self.downloads.iter().map(|(&id, job)| crate::DownloadRow {
            id,
            label: format!("{} · {} bytes", job.job.filename(), job.displayed_bytes).into(),
            cancelling: job.cancelling,
        }).collect::<Vec<_>>();
        if self.download_rows.row_count() != rows.len()
            || rows.iter().enumerate().any(|(index, row)| self.download_rows.row_data(index).is_none_or(|old| old.id != row.id))
        {
            self.download_rows.set_vec(rows);
        } else {
            for (index, row) in rows.into_iter().enumerate() {
                if self.download_rows.row_data(index).is_some_and(|old| old.label != row.label || old.cancelling != row.cancelling) {
                    self.download_rows.set_row_data(index, row);
                }
            }
        }
    }

    fn refresh_download_log(&self, w: &crate::MainWindow) {
        use slint::{ModelRc, SharedString, VecModel};
        w.set_download_log(ModelRc::new(VecModel::from(
            self.download_log.entries().iter().map(|entry| SharedString::from(entry.as_str())).collect::<Vec<_>>()
        )));
    }

    fn record_download(&mut self, w: &crate::MainWindow, status: String) {
        w.set_download_status(status.as_str().into());
        self.download_log.record(&status);
        self.refresh_download_log(w);
        self.persist_download_log(w);
    }

    fn poll_automatic_download(&mut self, w: &crate::MainWindow, controller: &RefCell<BrowserController>) {
        use urn_engine::AutoDownloadEvent;
        if let Some((_, _, deadline)) = &self.automatic_pending {
            if std::time::Instant::now() >= *deadline { self.discard_website_attachment(w, controller); }
            return;
        }
        let Ok(event) = self.engine.poll_auto_download() else { return; };
        match event {
            AutoDownloadEvent::Idle => {},
            AutoDownloadEvent::Receiving { view, source, received } => {
                self.automatic_owner = view.map(|view| (view, source));
                if !self.automatic_receiving {
                    self.automatic_receiving = true;
                    self.refresh_downloads(w);
                    let _ = self.engine.set_auto_download_view(None);
                    w.invoke_show_downloads();
                }
                w.set_website_attachment_status(format!("Receiving website attachment: {received} bytes.").into());
            }
            AutoDownloadEvent::Ready { view, mut source, bytes } => {
                self.restore_after_attachment(w, controller, view, &source);
                self.automatic_owner = None;
                self.automatic_receiving = false;
                let _ = self.engine.set_auto_download_view(None);
                source.set_fragment(None);
                let status = format!("Received {} bytes from {}. Choose Save received attachment.",
                    bytes.len(), source.origin().ascii_serialization());
                self.automatic_pending = Some((source, bytes, std::time::Instant::now() + std::time::Duration::from_secs(120)));
                self.refresh_downloads(w);
                w.set_pending_attachment(true);
                w.set_website_attachment_status(status.into());
                w.invoke_show_downloads();
            }
            AutoDownloadEvent::Failed { view, source } => {
                if let Some(source) = source { self.restore_after_attachment(w, controller, view, &source); }
                self.automatic_owner = None;
                self.automatic_receiving = false;
                w.set_pending_attachment(false);
                self.refresh_downloads(w);
                self.record_download(w, "Website attachment failed; no completed file published.".to_owned());
                w.invoke_show_downloads();
            }
        }
    }

    fn restore_after_attachment(&mut self, w: &crate::MainWindow,
        controller: &RefCell<BrowserController>, view: Option<ViewId>, source: &urn_engine::Url) {
        let Some(view) = view else { return; };
        let Some(tab) = self.views.iter().find_map(|(tab, id)| (*id == view).then_some(*tab)) else { return; };
        let Some(history) = self.engine.history_snapshot(view) else { return; };
        let Some(url) = history.entries.get(history.current).cloned() else { return; };
        let address = if url.as_str() == "about:blank" { String::new() } else { url.to_string() };
        let mut c = controller.borrow_mut();
        let Some(state) = c.tabs().find(|t| t.id() == tab).map(|t| t.state()) else { return; };
        // Do not overwrite a newer navigation or a different tab's address.
        if c.has_pending_document_change(tab) || (state.url() != source.as_str() && state.url() != address) { return; }
        self.awaiting_url.remove(&view);
        self.committed.insert(tab, url);
        c.handle_event(tab, BrowserEvent::AddressChanged { url: address.clone() });
        c.handle_event(tab, BrowserEvent::LoadStateChanged {
            state: if address.is_empty() { LoadState::Idle } else { LoadState::Loaded },
        });
        if self.active == Some(tab) {
            self.frames.invalidate();
            self.dirty = true;
            crate::upstream_ui::sync_ui(w, &c);
        }
    }

    pub fn save_pending_attachment(&mut self, w: &crate::MainWindow) {
        use std::sync::{Arc, atomic::{AtomicU64, Ordering}, mpsc};
        if self.downloads.len() >= MAX_DOWNLOADS || self.next_download == i32::MAX { return; }
        let Some(owner) = owner_hwnd(w) else { return; };
        let Some((source, bytes, deadline)) = self.automatic_pending.take() else { return; };
        w.set_pending_attachment(false);
        if std::time::Instant::now() >= deadline {
            self.refresh_downloads(w);
            self.record_download(w, "Attachment consent expired; no file published.".to_owned());
            return;
        }
        let received = Arc::new(AtomicU64::new(0));
        let progress = received.clone();
        let (send, done) = mpsc::channel();
        w.set_download_status("Choose a destination in Save As.".into());
        let result = crate::download_consent::start_buffered_job_reporting(owner, &source, bytes,
            move |bytes| progress.store(bytes, Ordering::Relaxed),
            move |report| { let _ = send.send(report); });
        match result {
            Ok(Some(job)) => {
                self.add_download(w, ActiveDownload { job, done, received, displayed_bytes: 0, cancelling: false, automatic: true });
                w.set_download_status("Saving received attachment.".into());
            }
            Ok(None) => {
                self.refresh_downloads(w);
                self.record_download(w, "Save As cancelled; original bytes discarded.".to_owned());
            }
            Err(_) => {
                self.refresh_downloads(w);
                self.record_download(w, "Attachment could not be saved; no completed file published.".to_owned());
            }
        }
    }

    fn poll_download(&mut self, w: &crate::MainWindow) {
        use crate::download_consent::DownloadReport;
        use std::sync::{atomic::Ordering, mpsc::TryRecvError};
        let mut completed = Vec::new();
        let mut changed = false;
        for (&id, active) in &mut self.downloads {
            let bytes = active.received.load(Ordering::Relaxed);
            match active.done.try_recv() {
                Ok(outcome) => completed.push((id, bytes, outcome)),
                Err(TryRecvError::Disconnected) => completed.push((id, bytes, DownloadReport::Failed)),
                Err(TryRecvError::Empty) if bytes != active.displayed_bytes => {
                    active.displayed_bytes = bytes;
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        for (id, bytes, outcome) in completed {
            let Some(job) = self.downloads.remove(&id) else { continue; };
            let filename = job.job.filename();
            let status = match outcome {
                DownloadReport::Saved(path) => format!("Saved: {} ({bytes} bytes, Windows zone marker)",
                    path.to_string_lossy().chars().filter(|c| !c.is_control() && !matches!(*c,
                        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
                        .collect::<String>()),
                DownloadReport::Cancelled => format!("Cancelled: {filename}. No file published."),
                DownloadReport::Failed => format!("Failed: {filename}. No file published."),
            };
            drop(job); // Join the worker after its terminal report.
            changed = true;
            self.record_download(w, status);
        }
        if changed { self.refresh_downloads(w); }
    }

    pub fn shutdown_download(&mut self) {
        // DownloadJob drop cancels and joins; no detached writer on exit.
        let _ = self.engine.set_auto_download_view(None);
        self.engine.cancel_auto_download();
        self.automatic_pending = None;
        self.automatic_owner = None;
        self.automatic_receiving = false;
        for active in self.downloads.values() { active.job.cancel(); }
        self.downloads.clear();
    }
}


#[cfg(feature = "url-session-restore")]
impl Runtime {
    fn advance_history_restores(&mut self, w: &crate::MainWindow, c: &RefCell<BrowserController>) {
        let started: Vec<_> = self.history_restore_started.iter().map(|(tab, start)| (*tab, *start)).collect();
        for (tab, start) in started {
            let Some(id) = self.views.get(&tab).copied() else { continue; };
            match self.engine.history_restore_result(id) {
                Ok(None) if start.elapsed() < std::time::Duration::from_secs(10) => continue,
                Ok(Some(true)) => {
                    self.pending_history.remove(&tab);
                }
                _ => {
                    self.pending_history.remove(&tab);
                    w.set_content_message("Saved back/forward history could not be restored; current page retained.".into());
                }
            }
            self.history_restore_started.remove(&tab);
        }
        let eligible: Vec<_> = {
            let controller = c.borrow();
            controller.tabs().filter_map(|tab| {
                let history = self.pending_history.get(&tab.id())?;
                if self.history_restore_started.contains_key(&tab.id()) { return None; }
                let id = *self.views.get(&tab.id())?;
                let current = history.entries.get(history.current)?;
                if self.awaiting_url.contains(&id) || controller.has_pending_document_change(tab.id()) { return None; }
                if !matches!(tab.state().load_state(), LoadState::Loaded) && current.as_str() != "about:blank" { return None; }
                let actual = self.engine.history_snapshot(id)?;
                if actual.entries.get(actual.current) != Some(current) { return None; }
                Some((tab.id(), id, history.clone(), actual))
            }).collect()
        };
        for (tab, id, history, actual) in eligible {
            if history == actual {
                self.pending_history.remove(&tab);
                continue;
            }
            if actual.entries.len() != 1 || self.engine.restore_url_history(id, &history).is_err() {
                self.pending_history.remove(&tab);
                w.set_content_message("Saved history did not match a fresh current document.".into());
                continue;
            }
            self.history_restore_started.insert(tab, std::time::Instant::now());
        }
    }
}
