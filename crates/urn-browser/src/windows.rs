// SPDX-License-Identifier: MPL-2.0

use std::collections::HashSet;
use std::error::Error;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use keyboard_types::{
    Code, CompositionEvent, CompositionState, Key, KeyState, Location, Modifiers, NamedKey,
};
use raw_window_handle::HasWindowHandle;
use urn_engine::{
    Cursor, EngineConfig, EngineError, Event, Input, KeyboardEvent, MouseButton, NavigationState,
    Point, RequestPolicy, Session, Url, ViewEvent, ViewId, Viewport, start_windowed,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
};
use windows_sys::core::w;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{
    ElementState, Ime, KeyEvent, MouseButton as NativeButton, MouseScrollDelta, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key as NativeKey, KeyCode, KeyLocation, ModifiersState, PhysicalKey};
use winit::platform::windows::WindowAttributesExtWindows;
use winit::window::{CursorIcon, Window, WindowId};

use crate::browser_model::{RecentlyClosed, navigation_target, shortcut, tab_label};
use crate::console_log::ConsoleLog;
use crate::library::Library;
use crate::session_store::{MAX_TABS, SessionStore, Snapshot, persistable};
use crate::toolbar::{self, Toolbar};
use crate::workspace::{self, TabMeta};

pub enum HostEvent {
    Wake,
    Command(u16),
    #[cfg(feature = "owned-download")]
    DownloadFinished(crate::download_consent::DownloadOutcome),
    DividerDrag(i32),
    TabDrop {
        command: u16,
        x: i32,
        y: i32,
    },
}

pub fn run(temporary: bool) -> Result<(), Box<dyn Error>> {
    #[cfg(feature = "local-debugger")]
    if document_inspector_requested()
        && (temporary
            || [
                "URN_SITE_PROFILE_DIR",
                "URN_SESSION_FILE",
                "URN_LIBRARY_FILE",
                "URN_EXPERIMENTAL_MULTIPROCESS",
            ]
            .iter()
            .any(|key| std::env::var_os(key).is_some()))
    {
        return Err(
            "Document inspection requires a nonpersistent, single-process normal preview".into(),
        );
    }
    let event_loop = EventLoop::with_user_event().build()?;
    let start = if temporary {
        None
    } else {
        std::env::args()
            .nth(1)
            .map(|url| navigation_target(&url))
            .transpose()?
    };
    // Persistence is explicitly opt-in and never enabled for a normal preview.
    let session_store = if temporary {
        None
    } else {
        std::env::var_os("URN_SESSION_FILE")
            .map(|path| SessionStore::open(std::path::PathBuf::from(path)))
            .transpose()?
    };
    let library = Library::open(if temporary {
        None
    } else {
        std::env::var_os("URN_LIBRARY_FILE").map(std::path::PathBuf::from)
    })?;
    let mut app = App {
        proxy: event_loop.create_proxy(),
        host: None,
        failure: None,
        start,
        session_store,
        library: Some(library),
        temporary,
    };
    event_loop.run_app(&mut app)?;
    if let Some(error) = app.failure {
        return Err(error);
    }
    Ok(())
}

#[cfg(feature = "local-debugger")]
fn document_inspector_requested() -> bool {
    std::env::var("URN_DOCUMENT_INSPECTOR").as_deref() == Ok("1")
}

struct App {
    proxy: EventLoopProxy<HostEvent>,
    host: Option<Host>,
    failure: Option<Box<dyn Error>>,
    start: Option<Url>,
    session_store: Option<SessionStore>,
    library: Option<Library>,
    temporary: bool,
}

impl ApplicationHandler<HostEvent> for App {
    #[cfg(feature = "local-debugger")]
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(host) = self.host.as_mut() {
            if host.engine.document_sources_pending() {
                host.poll(event_loop);
            }
            if host.engine.document_sources_pending() {
                event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(
                    std::time::Instant::now() + std::time::Duration::from_millis(30),
                ));
                return;
            }
        }
        event_loop.set_control_flow(winit::event_loop::ControlFlow::Wait);
    }
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.host.is_none() {
            match Host::start(
                event_loop,
                self.proxy.clone(),
                self.start.take(),
                self.session_store.take(),
                self.library.take().unwrap_or_default(),
                self.temporary,
            ) {
                Ok(host) => self.host = Some(host),
                Err(error) => {
                    self.failure = Some(error);
                    event_loop.exit();
                }
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: HostEvent) {
        let Some(host) = &mut self.host else { return };
        match event {
            HostEvent::Wake => {
                // Clear before polling, so notifications produced while draining
                // the engine can enqueue another host event without being lost.
                host.wake_pending.store(false, Ordering::Release);
                host.poll(event_loop);
            }
            HostEvent::DividerDrag(x) => host.drag_divider(x),
            HostEvent::TabDrop { command, x, y } => host.drop_active_tab(command, x, y),
            #[cfg(feature = "owned-download")]
            HostEvent::DownloadFinished(outcome) => {
                if host.download_job.take().is_some() {
                    use crate::download_consent::DownloadOutcome;
                    host.toolbar.status(match outcome {
                        DownloadOutcome::Saved => "Attachment saved with Windows zone marker",
                        DownloadOutcome::Cancelled => "Attachment cancelled",
                        DownloadOutcome::Failed => "Attachment failed; no completed file published",
                    });
                }
            }
            HostEvent::Command(toolbar::SPLIT_TOGGLE) => {
                if let Err(error) = host.toggle_split(event_loop) {
                    host.toolbar.status(&error.to_string());
                }
            }
            HostEvent::Command(command) => {
                if let Err(error) = host.command(event_loop, command) {
                    host.toolbar.status(&error.to_string());
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(host) = &mut self.host else { return };
        if id == host.parent.id() {
            match event {
                WindowEvent::CloseRequested => {
                    host.persist_session();
                    host.flush_library();
                    self.host = None;
                    event_loop.exit();
                }
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => host.resize(),
                _ => {}
            }
        } else if id == host.page.id() {
            if let Err(error) = host.page_event(event_loop, event) {
                host.toolbar.status(&error.to_string());
            }
        } else if host
            .split
            .as_ref()
            .is_some_and(|pane| pane.window.id() == id)
        {
            if let Err(error) = host.split_event(event) {
                host.toolbar.status(&error.to_string());
            }
        }
    }
}

struct Tab {
    id: ViewId,
    // In stable mode the native child belongs to exactly this view for its lifetime.
    native_window: Option<Arc<Window>>,
    chrome: TabMeta,
    console: ConsoleLog,
    url: Option<Url>,
    title: Option<String>,
    cursor: Cursor,
    zoom: crate::zoom::Zoom,
    back: bool,
    forward: bool,
    status: &'static str,
    crashed: bool,
    restore_pending: bool,
    awaiting_initial_url: bool,
}

struct SplitPane {
    id: ViewId,
    // A retained tab owns its view; the pane only borrows its native surface.
    retained_tab: bool,
    window: Arc<Window>,
    pointer: Point,
    modifiers: ModifiersState,
    composing: bool,
    crashed: bool,
    occluded: bool,
}

const STABLE_TAB_LIMIT: usize = 6;

struct Host {
    // Cancel and join before the engine and native windows are destroyed.
    #[cfg(feature = "owned-download")]
    download_job: Option<crate::download_consent::DownloadJob>,
    #[cfg(feature = "owned-download")]
    download_proxy: EventLoopProxy<HostEvent>,
    // Destroy the compositor and remove native subclasses before dropping the windows.
    engine: Box<dyn Session>,
    toolbar: Toolbar,
    page: Arc<Window>,
    // The initial painter stays alive but unused in stable-tab mode.
    _base_page: Arc<Window>,
    stable_tabs: bool,
    split: Option<SplitPane>,
    parent: Window,
    views: Vec<Tab>,
    recently_closed: RecentlyClosed,
    active: Option<usize>,
    viewport: Viewport,
    pointer: Point,
    modifiers: ModifiersState,
    occluded: bool,
    minimized: bool,
    composing: bool,
    wake_pending: Arc<AtomicBool>,
    consumed_shortcuts: HashSet<KeyCode>,
    session_store: Option<SessionStore>,
    session_dirty: bool,
    library: Library,
    library_dirty: bool,
    last_bookmarked: Option<bool>,
    current_workspace: usize,
    next_tab_command: u16,
    record_history: bool,
    strip_dirty: bool,
    console_visible: bool,
    console_dirty: bool,
    network_recording: bool,
    response_log: ConsoleLog,
    temporary: bool,
    split_percent: u32,
    panes_swapped: bool,
    next_outline: u64,
    pending_outline: Option<(ViewId, u64)>,
    #[cfg(feature = "local-debugger")]
    document_inspector: bool,
    #[cfg(feature = "local-debugger")]
    document_sources: Option<urn_engine::DocumentSources>,
}

impl Host {
    fn start(
        event_loop: &ActiveEventLoop,
        proxy: EventLoopProxy<HostEvent>,
        start: Option<Url>,
        session_store: Option<SessionStore>,
        library: Library,
        temporary: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let parent = event_loop.create_window(
            Window::default_attributes()
                .with_title(if temporary {
                    "URN Temporary Preview"
                } else {
                    "URN Preview"
                })
                .with_clip_children(true)
                .with_inner_size(LogicalSize::new(1150.0, 750.0))
                .with_min_inner_size(LogicalSize::new(640.0, 480.0)),
        )?;
        let toolbar = Toolbar::new(toolbar::hwnd(&parent)?, proxy.clone())?;
        let parent_handle = parent.window_handle()?.as_raw();
        // SAFETY: The native parent lives through creation and is dropped after the child.
        let attributes = unsafe {
            Window::default_attributes()
                .with_title("")
                .with_decorations(false)
                .with_resizable(false)
                .with_visible(false)
                .with_parent_window(Some(parent_handle))
        };
        let page = Arc::new(event_loop.create_window(attributes)?);
        page.set_ime_allowed(true);
        let (viewport, _) = Self::layout(&parent, &toolbar, &page, None, 50, false)?;
        let stable_tabs = !temporary && std::env::var("URN_STABLE_TAB_HOST").as_deref() == Ok("1");
        // Retain six tab slots, one secondary pane and one recovery slot.
        // Never silently truncate a restored session.
        if stable_tabs
            && session_store
                .as_ref()
                .and_then(|store| store.initial())
                .is_some_and(|snapshot| {
                    snapshot.tabs.len() + if start.is_some() { 1 } else { 0 } > STABLE_TAB_LIMIT
                })
        {
            return Err(
                "Stable painter mode supports at most six restored tabs including the startup URL"
                    .into(),
            );
        }
        page.set_visible(!stable_tabs);
        let wake_pending = Arc::new(AtomicBool::new(false));
        let pending = wake_pending.clone();
        #[cfg(feature = "owned-download")]
        let download_proxy = proxy.clone();
        #[cfg(feature = "local-debugger")]
        let document_inspector = if document_inspector_requested() {
            let owner = toolbar::hwnd(&parent)?;
            // SAFETY: The live parent and static UTF-16 strings outlive the modal call.
            unsafe {
                MessageBoxW(
                    owner,
                    w!(
                        "Enable local read-only source inspection for this nonpersistent preview? Only explicitly selected committed documents are inspected. No debugger socket, execution controls or source contents."
                    ),
                    w!("URN document inspection"),
                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                ) == IDYES
            }
        } else {
            false
        };
        let config = EngineConfig {
            native_context_menus: true,
            #[cfg(feature = "local-debugger")]
            document_inspector_confirmed: document_inspector,
            independent_surface_limit: stable_tabs.then_some(8),
            persistent_profile: if temporary {
                None
            } else {
                std::env::var_os("URN_SITE_PROFILE_DIR").map(std::path::PathBuf::from)
            },
            experimental_multiprocess: std::env::var_os("URN_EXPERIMENTAL_MULTIPROCESS").is_some(),
            #[cfg(feature = "brave-content-blocking")]
            content_filter_list: read_content_filters()?,
            wake: Some(Arc::new(move || {
                if !pending.swap(true, Ordering::AcqRel)
                    && proxy.send_event(HostEvent::Wake).is_err()
                {
                    pending.store(false, Ordering::Release);
                }
            })),
            ..Default::default()
        };
        let engine = Box::new(start_windowed(config, page.clone(), viewport)?);
        toolbar.enable_stop(engine.capabilities().stop);
        let mut host = Self {
            #[cfg(feature = "owned-download")]
            download_job: None,
            #[cfg(feature = "owned-download")]
            download_proxy,
            engine,
            toolbar,
            _base_page: page.clone(),
            page,
            stable_tabs,
            split: None,
            parent,
            viewport,
            views: Vec::new(),
            recently_closed: RecentlyClosed::default(),
            active: None,
            pointer: Point { x: 0.0, y: 0.0 },
            modifiers: ModifiersState::empty(),
            minimized: false,
            occluded: false,
            composing: false,
            wake_pending,
            consumed_shortcuts: HashSet::new(),
            session_store,
            session_dirty: true,
            library,
            library_dirty: true,
            last_bookmarked: None,
            current_workspace: 0,
            next_tab_command: workspace::FIRST_TAB_COMMAND,
            record_history: !temporary,
            strip_dirty: true,
            console_visible: false,
            console_dirty: false,
            network_recording: false,
            response_log: ConsoleLog::default(),
            temporary,
            split_percent: 50,
            panes_swapped: false,
            next_outline: 1,
            pending_outline: None,
            #[cfg(feature = "local-debugger")]
            document_inspector,
            #[cfg(feature = "local-debugger")]
            document_sources: None,
        };
        let restored = host
            .session_store
            .as_ref()
            .and_then(|store| store.initial().cloned());
        if let Some(snapshot) = restored {
            // Create hidden blank views first. Only the selected restored tab
            // navigates immediately; others load when the user selects them.
            host.record_history = snapshot.record_history;
            for (url, (workspace, pinned)) in snapshot.tabs.into_iter().zip(snapshot.tab_metadata) {
                host.current_workspace = workspace;
                host.create_tab(event_loop, Some(url))?;
                host.views.last_mut().expect("created tab").chrome.pinned = pinned;
            }
            host.switch_to(snapshot.active)?;
            if let Some(url) = start {
                host.create_tab(event_loop, Some(url))?;
                host.switch_to(host.views.len() - 1)?;
            }
        } else if let Some(url) = start {
            host.create_tab(event_loop, Some(url))?;
            host.switch_to(0)?;
        } else {
            host.new_view(event_loop)?;
        }
        host.persist_session();
        host.refresh_library();
        host.refresh_strip();
        Ok(host)
    }

    fn layout(
        parent: &Window,
        toolbar: &Toolbar,
        page: &Window,
        split: Option<&Window>,
        split_percent: u32,
        panes_swapped: bool,
    ) -> Result<(Viewport, Option<Viewport>), Box<dyn Error>> {
        let size = parent.inner_size();
        let scale = parent.scale_factor();
        let toolbar_height = toolbar.layout(size.width as i32, scale);
        let height = size.height.saturating_sub(toolbar_height as u32).max(1);
        let width = size.width.max(1);
        let (primary, secondary) = if let Some(window) = split {
            let gutter = (6.0 * scale).round() as u32;
            let (main, auxiliary, divider) =
                crate::split_layout::placements(width, gutter, split_percent, panes_swapped)
                    .ok_or(EngineError::InvalidViewport)?;
            let main_viewport = Viewport::new(main.width, height, scale as f32)?;
            let secondary_viewport = Viewport::new(auxiliary.width, height, scale as f32)?;
            let main_hwnd = toolbar::hwnd(page)?;
            let auxiliary_hwnd = toolbar::hwnd(window)?;
            // Preserve both HWNDs, painter IDs, and WebViews. Their input routing
            // still follows WindowId, independent of physical left/right.
            toolbar.place_divider(divider as i32, toolbar_height, gutter as i32, height as i32);
            toolbar::move_window(
                main_hwnd,
                main.x as i32,
                toolbar_height,
                main.width as i32,
                height as i32,
            );
            toolbar::move_window(
                auxiliary_hwnd,
                auxiliary.x as i32,
                toolbar_height,
                auxiliary.width as i32,
                height as i32,
            );
            (main_viewport, Some(secondary_viewport))
        } else {
            let viewport = Viewport::new(width, height, scale as f32)?;
            toolbar::move_window(
                toolbar::hwnd(page)?,
                0,
                toolbar_height,
                width as i32,
                height as i32,
            );
            (viewport, None)
        };
        Ok((primary, secondary))
    }

    fn swap_live_panes(&mut self) {
        if !self.minimized
            && self.split.as_ref().is_some_and(|pane| !pane.crashed)
            && self.active.is_some_and(|i| !self.views[i].crashed)
        {
            self.panes_swapped = !self.panes_swapped;
            self.resize();
        }
    }

    fn drop_active_tab(&mut self, command: u16, x: i32, y: i32) {
        let Some(index) = self.views.iter().position(|tab| {
            tab.chrome.command == command && tab.chrome.workspace == self.current_workspace
        }) else {
            return;
        };
        if !self
            .split
            .as_ref()
            .and_then(|pane| toolbar::hwnd(&pane.window).ok())
            .is_some_and(|hwnd| toolbar::contains_screen_point(hwnd, x, y))
        {
            return;
        }
        if self.active == Some(index) {
            self.swap_live_panes();
        } else if self.stable_tabs {
            if let Err(error) = self.assign_retained_split(index) {
                self.toolbar.status(&error.to_string());
            }
        }
    }

    /// Replace the secondary role with an existing loaded tab, without a
    /// new view, painter or navigation. Unvisited lazy restores are rejected.
    fn assign_retained_split(&mut self, index: usize) -> Result<(), EngineError> {
        let tab = self
            .views
            .get(index)
            .ok_or(EngineError::BackendFailed("unknown tab"))?;
        if self.minimized
            || !self.stable_tabs
            || self.active == Some(index)
            || tab.chrome.workspace != self.current_workspace
            || tab.crashed
            || (!tab.restore_pending && (tab.awaiting_initial_url || tab.status != "Loaded"))
        {
            return Err(EngineError::BackendFailed(
                "Select a loaded or restorable background tab in this workspace",
            ));
        }
        // An explicit drop is a first-use activation of a lazy restore.
        // Validate before exposing its surface or changing the previous role.
        let restore = if tab.restore_pending {
            let target = tab
                .url
                .clone()
                .ok_or(EngineError::BackendFailed("restoring split tab URL"))?;
            if !RequestPolicy::default().allows_url(&target) {
                return Err(EngineError::NavigationDenied);
            }
            Some(target)
        } else {
            None
        };
        let id = tab.id;
        let window = tab
            .native_window
            .clone()
            .ok_or(EngineError::BackendFailed("missing retained surface"))?;
        let address = tab
            .url
            .as_ref()
            .map_or("about:blank", Url::as_str)
            .to_owned();
        let cursor = tab.cursor;
        let Some(old) = self.split.as_ref() else {
            return Err(EngineError::BackendFailed("open split first"));
        };
        if old.id == id {
            return Ok(());
        }
        let (_, secondary) = Self::layout(
            &self.parent,
            &self.toolbar,
            &self.page,
            Some(&window),
            self.split_percent,
            self.panes_swapped,
        )
        .map_err(|_| EngineError::BackendFailed("placing retained split"))?;
        self.engine
            .resize(id, secondary.ok_or(EngineError::InvalidViewport)?)?;
        self.engine.show_auxiliary(id, true)?;
        if let Some(target) = restore.as_ref() {
            if let Err(error) = self.engine.navigate(id, target) {
                let _ = self.engine.show_auxiliary(id, false);
                return Err(error);
            }
            // The request was accepted. Never issue it again on role release
            // or a later primary selection, even if role replacement fails.
            self.views[index].restore_pending = false;
            self.views[index].status = "Restoring";
        }
        // Release the previous pane only after the replacement is ready.
        let released = if old.retained_tab {
            if old.composing {
                let _ = self.engine.input(
                    old.id,
                    Input::Composition(CompositionEvent {
                        state: CompositionState::End,
                        data: String::new(),
                    }),
                );
            }
            self.engine.show_auxiliary(old.id, false)
        } else {
            self.engine.destroy_view(old.id)
        };
        if let Err(error) = released {
            let _ = self.engine.show_auxiliary(id, false);
            return Err(error);
        }
        old.window.set_visible(false);
        window.set_visible(true);
        set_cursor(&window, cursor);
        self.split = Some(SplitPane {
            id,
            retained_tab: true,
            window,
            pointer: Point { x: 0.0, y: 0.0 },
            modifiers: ModifiersState::empty(),
            composing: false,
            crashed: false,
            occluded: false,
        });
        self.toolbar.set_split_address(&address);
        self.pending_outline = None;
        self.resize();
        self.focus_page()?;
        Ok(())
    }

    fn release_split(&mut self) -> Result<(), EngineError> {
        let Some(pane) = self.split.as_ref() else {
            return Ok(());
        };
        if pane.retained_tab {
            if pane.composing {
                let _ = self.engine.input(
                    pane.id,
                    Input::Composition(CompositionEvent {
                        state: CompositionState::End,
                        data: String::new(),
                    }),
                );
            }
            self.engine.show_auxiliary(pane.id, false)?;
        } else {
            self.engine.destroy_view(pane.id)?;
        }
        pane.window.set_visible(false);
        self.split = None;
        self.panes_swapped = false;
        self.toolbar.set_split_visible(false);
        self.resize();
        Ok(())
    }

    fn drag_divider(&mut self, x: i32) {
        if self.split.is_none() || self.minimized {
            return;
        }
        let width = self.parent.inner_size().width;
        let gutter = (6.0 * self.parent.scale_factor()).round() as u32;
        if let Some(ratio) = crate::split_layout::ratio_at(width, gutter, x) {
            if self.split_percent != ratio {
                self.split_percent = ratio;
                self.resize();
            }
        }
    }

    fn resize(&mut self) {
        self.minimized = self.parent.is_minimized() == Some(true);
        if self.minimized {
            return;
        }
        let resized = Self::layout(
            &self.parent,
            &self.toolbar,
            &self.page,
            self.split.as_ref().map(|pane| pane.window.as_ref()),
            self.split_percent,
            self.panes_swapped,
        )
        .and_then(|(viewport, secondary)| {
            self.viewport = viewport;
            for tab in &self.views {
                if self
                    .split
                    .as_ref()
                    .is_some_and(|pane| pane.retained_tab && pane.id == tab.id)
                {
                    continue;
                }
                self.engine.resize(tab.id, viewport)?;
            }
            if let (Some(pane), Some(size)) = (&self.split, secondary) {
                self.engine.resize(pane.id, size)?;
                pane.window.request_redraw();
            }
            Ok(())
        });
        match resized {
            Ok(()) => {
                self.strip_dirty = true;
                self.refresh_strip();
                self.page.request_redraw();
            }
            Err(error) => self.toolbar.status(&error.to_string()),
        }
    }

    fn toggle_split(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        if self.split.is_some() {
            self.release_split()?;
            self.focus_page()?;
            return Ok(());
        }
        let target = self
            .active
            .and_then(|index| self.views[index].url.clone())
            .unwrap_or_else(|| Url::parse("about:blank").expect("static URL"));
        let parent_handle = self.parent.window_handle()?.as_raw();
        // SAFETY: The parent outlives the independent child and rendering context.
        let attrs = unsafe {
            Window::default_attributes()
                .with_title("")
                .with_decorations(false)
                .with_resizable(false)
                .with_visible(false)
                .with_parent_window(Some(parent_handle))
        };
        let window = Arc::new(event_loop.create_window(attrs)?);
        window.set_ime_allowed(true);
        self.toolbar.set_split_visible(true);
        let result = (|| -> Result<SplitPane, Box<dyn Error>> {
            let (_, viewport) = Self::layout(
                &self.parent,
                &self.toolbar,
                &self.page,
                Some(&window),
                self.split_percent,
                false,
            )?;
            let id = self.engine.create_native_auxiliary(
                Box::new(window.clone()),
                viewport.ok_or(EngineError::InvalidViewport)?,
            )?;
            if let Err(error) = self
                .engine
                .show_auxiliary(id, true)
                .and_then(|_| self.engine.navigate(id, &target).map(|_| ()))
            {
                let _ = self.engine.destroy_view(id);
                return Err(error.into());
            }
            Ok(SplitPane {
                id,
                retained_tab: false,
                window,
                pointer: Point { x: 0.0, y: 0.0 },
                modifiers: ModifiersState::empty(),
                composing: false,
                crashed: false,
                occluded: false,
            })
        })();
        match result {
            Ok(pane) => {
                self.toolbar.set_split_address(target.as_str());
                pane.window.set_visible(true);
                self.split = Some(pane);
                self.resize();
                Ok(())
            }
            Err(error) => {
                self.toolbar.set_split_visible(false);
                self.resize();
                Err(error)
            }
        }
    }

    fn split_event(&mut self, event: WindowEvent) -> Result<(), EngineError> {
        let Some(pane) = &mut self.split else {
            return Ok(());
        };
        let id = pane.id;
        match event {
            WindowEvent::Occluded(value) => {
                pane.occluded = value;
                if !value {
                    pane.window.request_redraw();
                }
                return Ok(());
            }
            WindowEvent::RedrawRequested => {
                if !pane.occluded && !self.minimized {
                    self.engine.present(id)?;
                }
                return Ok(());
            }
            _ if pane.crashed => return Ok(()),
            _ => {}
        }
        let input = match event {
            WindowEvent::Focused(value) => {
                if !value && pane.composing {
                    pane.composing = false;
                    self.engine.input(
                        id,
                        Input::Composition(CompositionEvent {
                            state: CompositionState::End,
                            data: String::new(),
                        }),
                    )?;
                }
                return self.engine.focus(id, value);
            }
            WindowEvent::ModifiersChanged(value) => {
                pane.modifiers = value.state();
                return Ok(());
            }
            WindowEvent::CursorMoved { position, .. } => {
                pane.pointer = Point {
                    x: position.x as f32,
                    y: position.y as f32,
                };
                Input::PointerMoved(pane.pointer)
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    NativeButton::Left => MouseButton::Left,
                    NativeButton::Middle => MouseButton::Middle,
                    NativeButton::Right => MouseButton::Right,
                    _ => return Ok(()),
                };
                let pressed = state == ElementState::Pressed;
                if pressed {
                    let hwnd = toolbar::hwnd(&pane.window)
                        .map_err(|_| EngineError::BackendFailed("split focus"))?;
                    unsafe { SetFocus(hwnd) };
                }
                Input::PointerButton {
                    point: pane.pointer,
                    button,
                    pressed,
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (f64::from(x) * 38.0, f64::from(y) * 38.0),
                    MouseScrollDelta::PixelDelta(p) => (p.x, p.y),
                };
                Input::Wheel {
                    point: pane.pointer,
                    dx,
                    dy,
                    lines: false,
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => Input::Keyboard(keyboard(event, pane.modifiers, pane.composing)),
            WindowEvent::Ime(ime) => match ime {
                Ime::Preedit(text, _) => {
                    if !pane.composing {
                        pane.composing = true;
                        self.engine.input(
                            id,
                            Input::Composition(CompositionEvent {
                                state: CompositionState::Start,
                                data: String::new(),
                            }),
                        )?;
                    }
                    Input::Composition(CompositionEvent {
                        state: CompositionState::Update,
                        data: text,
                    })
                }
                Ime::Commit(text) => {
                    if !pane.composing {
                        self.engine.input(
                            id,
                            Input::Composition(CompositionEvent {
                                state: CompositionState::Start,
                                data: String::new(),
                            }),
                        )?;
                    }
                    self.engine.input(
                        id,
                        Input::Composition(CompositionEvent {
                            state: CompositionState::Update,
                            data: text.clone(),
                        }),
                    )?;
                    pane.composing = false;
                    Input::Composition(CompositionEvent {
                        state: CompositionState::End,
                        data: text,
                    })
                }
                Ime::Disabled if pane.composing => {
                    pane.composing = false;
                    Input::Composition(CompositionEvent {
                        state: CompositionState::End,
                        data: String::new(),
                    })
                }
                _ => return Ok(()),
            },
            _ => return Ok(()),
        };
        self.engine.input(id, input)
    }

    fn active_id(&self) -> Option<ViewId> {
        self.active
            .and_then(|index| self.views.get(index))
            .map(|tab| tab.id)
    }

    fn tab_limit(&self) -> usize {
        if self.stable_tabs {
            STABLE_TAB_LIMIT
        } else {
            MAX_TABS
        }
    }

    fn allocate_tab_surface(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(ViewId, Option<Arc<Window>>), EngineError> {
        if !self.stable_tabs {
            return Ok((self.engine.create_view(self.viewport)?, None));
        }
        let handle = self
            .parent
            .window_handle()
            .map_err(|_| EngineError::BackendFailed("tab parent handle"))?
            .as_raw();
        // SAFETY: The parent outlives each child. Engine owns a clone of the
        // native window until its corresponding view is destroyed.
        let attrs = unsafe {
            Window::default_attributes()
                .with_title("")
                .with_decorations(false)
                .with_resizable(false)
                .with_visible(false)
                .with_parent_window(Some(handle))
        };
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|_| EngineError::BackendFailed("creating stable tab child"))?,
        );
        window.set_ime_allowed(true);
        let id = self
            .engine
            .create_native_auxiliary(Box::new(window.clone()), self.viewport)?;
        Ok((id, Some(window)))
    }

    fn activate_stable_surface(
        &mut self,
        id: ViewId,
        window: Arc<Window>,
    ) -> Result<(), EngineError> {
        if self.page.id() == window.id() {
            return self.engine.show_auxiliary(id, true);
        }
        // Place the hidden new window before visibility changes. If geometry or
        // GPU selection fails, retain the previous visible native child.
        let (viewport, _) = Self::layout(
            &self.parent,
            &self.toolbar,
            &window,
            self.split.as_ref().map(|pane| pane.window.as_ref()),
            self.split_percent,
            self.panes_swapped,
        )
        .map_err(|_| EngineError::BackendFailed("placing stable tab child"))?;
        self.engine.resize(id, viewport)?;
        self.engine.show_auxiliary(id, true)?;
        if let Some(previous) = self.active_id().filter(|previous| *previous != id) {
            if self.composing {
                let _ = self.engine.input(
                    previous,
                    Input::Composition(CompositionEvent {
                        state: CompositionState::End,
                        data: String::new(),
                    }),
                );
            }
            if let Err(error) = self.engine.show_auxiliary(previous, false) {
                let _ = self.engine.show_auxiliary(id, false);
                return Err(error);
            }
        }
        self.page.set_visible(false);
        self.page = window;
        self.viewport = viewport;
        self.pointer = Point { x: 0.0, y: 0.0 };
        self.modifiers = ModifiersState::empty();
        self.composing = false;
        self.consumed_shortcuts.clear();
        self.occluded = false;
        self.page.set_visible(true);
        Ok(())
    }

    fn create_tab(
        &mut self,
        event_loop: &ActiveEventLoop,
        target: Option<Url>,
    ) -> Result<ViewId, EngineError> {
        if self.views.len() >= self.tab_limit() {
            return Err(EngineError::BackendFailed("preview tab limit reached"));
        }
        let command = self.next_tab_command;
        if command > workspace::LAST_TAB_COMMAND {
            return Err(EngineError::BackendFailed(
                "tab command ID budget exhausted; restart preview",
            ));
        }
        let (id, native_window) = self.allocate_tab_surface(event_loop)?;
        if self.toolbar.add_tab_button(command).is_err() {
            let _ = self.engine.destroy_view(id);
            return Err(EngineError::BackendFailed("creating native tab button"));
        }
        self.next_tab_command += 1;
        let restore_pending = target
            .as_ref()
            .is_some_and(|url| url.as_str() != "about:blank");
        let label = tab_label(None, target.as_ref());
        self.views.push(Tab {
            id,
            native_window,
            chrome: TabMeta {
                command,
                workspace: self.current_workspace,
                pinned: false,
            },
            console: ConsoleLog::default(),
            title: None,
            url: target,
            cursor: Cursor::default(),
            zoom: crate::zoom::Zoom::default(),
            back: false,
            forward: false,
            status: if restore_pending {
                "Waiting to restore"
            } else {
                "Ready"
            },
            crashed: false,
            restore_pending,
            awaiting_initial_url: restore_pending,
        });
        self.session_dirty = true;
        self.toolbar.add_view();
        self.toolbar.set_view_label(self.views.len() - 1, &label);
        self.strip_dirty = true;
        Ok(id)
    }

    fn refresh_console(&mut self) {
        if !self.console_visible || !self.console_dirty {
            return;
        }
        self.console_dirty = false;
        let mut text = self
            .active
            .and_then(|i| self.views.get(i))
            .map(|tab| tab.console.text())
            .unwrap_or_default();
        if cfg!(feature = "response-metadata") && self.network_recording {
            text.push_str("\r\n--- Process-wide HTTP response metadata (all tabs) ---\r\n");
            text.push_str(&self.response_log.text());
        }
        #[cfg(feature = "local-debugger")]
        if let Some(sources) = self
            .document_sources
            .as_ref()
            .filter(|s| Some(s.view) == self.active_id())
        {
            text.push_str("\r\n--- Committed document sources (redacted URLs) ---\r\n");
            for url in &sources.sources {
                text.push_str(url);
                text.push_str("\r\n");
            }
        }
        self.toolbar.set_console_text(&text);
    }

    fn refresh_strip(&mut self) {
        if !self.strip_dirty {
            return;
        }
        self.strip_dirty = false;
        let selected = self
            .active
            .and_then(|i| self.views.get(i))
            .map(|t| t.chrome);
        let meta: Vec<_> = self.views.iter().map(|t| t.chrome).collect();
        let size = self.parent.inner_size();
        let scale = self.parent.scale_factor();
        let capacity = (((size.width as f64 / scale) - 10.0) / 115.0)
            .floor()
            .max(1.0) as usize;
        let ids = workspace::visible_tabs(
            &meta,
            self.current_workspace,
            selected.map(|t| t.command),
            capacity,
        );
        let tabs: Vec<_> = ids
            .into_iter()
            .filter_map(|id| {
                let t = self.views.iter().find(|t| t.chrome.command == id)?;
                let label = tab_label(t.title.as_deref(), t.url.as_ref());
                let mark = if selected.is_some_and(|s| s.command == id) {
                    "• "
                } else {
                    ""
                };
                let pin = if t.chrome.pinned { "◆ " } else { "" };
                Some((id, format!("{mark}{pin}{label}")))
            })
            .collect();
        self.toolbar.strip_layout(size.width as i32, scale, &tabs);
        self.toolbar.workspace_state(
            self.current_workspace,
            selected.is_some_and(|t| t.pinned),
            self.record_history,
        );
    }

    fn switch_workspace(
        &mut self,
        event_loop: &ActiveEventLoop,
        workspace: usize,
    ) -> Result<(), EngineError> {
        if workspace >= crate::workspace::WORKSPACES.len() {
            return Ok(());
        }
        if workspace != self.current_workspace
            && self.split.as_ref().is_some_and(|pane| pane.retained_tab)
        {
            self.release_split()?;
        }
        if let Some(index) = self
            .views
            .iter()
            .position(|t| t.chrome.workspace == workspace)
        {
            self.switch_to(index)?;
        } else {
            let previous = self.current_workspace;
            self.current_workspace = workspace;
            if let Err(error) = self.new_view(event_loop) {
                self.current_workspace = previous;
                self.strip_dirty = true;
                self.refresh_strip();
                return Err(error);
            }
        }
        Ok(())
    }

    fn new_view(&mut self, event_loop: &ActiveEventLoop) -> Result<ViewId, EngineError> {
        let id = self.create_tab(event_loop, None)?;
        self.switch_to(self.views.len() - 1)?;
        self.toolbar.focus_address();
        Ok(id)
    }

    fn persist_session(&mut self) {
        if self.session_store.is_none() || self.views.is_empty() || !self.session_dirty {
            return;
        }
        let Some(active) = self.active else { return };
        let blank = Url::parse("about:blank").expect("static URL");
        let snapshot = Snapshot {
            active,
            record_history: self.record_history,
            tab_metadata: self
                .views
                .iter()
                .map(|tab| (tab.chrome.workspace, tab.chrome.pinned))
                .collect(),
            tabs: self
                .views
                .iter()
                .map(|tab| {
                    tab.url
                        .as_ref()
                        .filter(|url| persistable(url))
                        .cloned()
                        .unwrap_or_else(|| blank.clone())
                })
                .collect(),
        };
        self.session_dirty = false;
        if let Some(store) = self.session_store.as_mut()
            && let Err(error) = store.save(&snapshot)
        {
            // Preserve the last good file; do not keep blocking the UI on
            // failed writes during every engine wake event.
            eprintln!("Session save failed: {error}");
            self.toolbar
                .status("Session save failed; persistence disabled");
            self.session_store = None;
        }
    }

    fn refresh_library(&mut self) {
        if self.library_dirty {
            self.toolbar
                .set_library_lists(self.library.bookmarks(), self.library.history());
            self.library_dirty = false;
        }
        self.update_bookmark_state();
    }

    fn update_bookmark_state(&mut self) {
        let marked = self
            .active
            .and_then(|index| self.views.get(index))
            .and_then(|tab| tab.url.as_ref())
            .is_some_and(|url| self.library.contains(url));
        if self.last_bookmarked != Some(marked) {
            self.toolbar.set_bookmarked(marked);
            self.last_bookmarked = Some(marked);
        }
    }

    fn flush_library(&mut self) {
        if let Err(error) = self.library.flush() {
            eprintln!("Library save failed: {error}");
            self.toolbar
                .status("Library save failed; changes retained in memory");
        }
    }

    fn navigate_active(
        &mut self,
        event_loop: &ActiveEventLoop,
        url: &Url,
    ) -> Result<(), EngineError> {
        let Some(id) = self.active_id() else {
            return Ok(());
        };
        if self.active.is_some_and(|index| self.views[index].crashed) {
            self.recover_active(event_loop, url)?;
        } else {
            self.engine.navigate(id, url)?;
            if let Some(index) = self.active {
                self.views[index].restore_pending = false;
                self.views[index].awaiting_initial_url = false;
            }
        }
        self.toolbar.set_address(url.as_str());
        // The observed origin remains unchanged until Servo reports a new URL.
        self.focus_page()?;
        Ok(())
    }

    fn close_active(&mut self, event_loop: &ActiveEventLoop) -> Result<(), EngineError> {
        let Some(index) = self.active else {
            return Ok(());
        };
        if self.views[index].chrome.pinned {
            self.toolbar.status("Unpin the tab before closing it");
            return Ok(());
        }
        // Keep an active view throughout the transition. If showing a
        // replacement fails, retain the original tab instead of leaving the
        // entire command dispatcher without an active target.
        let next = if self.views.len() == 1 {
            self.create_tab(event_loop, None)?;
            1
        } else if let Some(candidate) = (index + 1..self.views.len())
            .chain(0..index)
            .find(|i| self.views[*i].chrome.workspace == self.current_workspace)
        {
            candidate
        } else if self.views.len() < self.tab_limit() {
            self.create_tab(event_loop, None)?;
            self.views.len() - 1
        } else {
            (index + 1) % self.views.len()
        };
        self.switch_to(next)?;
        self.engine.destroy_view(self.views[index].id)?;
        let tab = self.views.remove(index);
        self.recently_closed.remember(tab.url);
        self.toolbar.remove_tab_button(tab.chrome.command);
        self.toolbar.remove_view(index);
        let selected = if next > index { next - 1 } else { next };
        self.active = Some(selected);
        self.strip_dirty = true;
        self.toolbar.select_view(selected);
        self.refresh_strip();
        self.session_dirty = true;
        if self.views.len() == 1 && self.views[0].url.is_none() {
            self.toolbar.focus_address();
        }
        Ok(())
    }

    /// Replace a failed renderer in the same UI slot, only after a new
    /// view accepts navigation. Never retry automatically in a crash loop.
    fn recover_active(
        &mut self,
        event_loop: &ActiveEventLoop,
        target: &Url,
    ) -> Result<(), EngineError> {
        let Some(index) = self.active else {
            return Ok(());
        };
        let old = self.views[index].id;
        let chrome = self.views[index].chrome;
        let zoom = self.views[index].zoom;
        let (fresh, native_window) = self.allocate_tab_surface(event_loop)?;
        if zoom != crate::zoom::Zoom::default() {
            if let Err(error) = self.engine.set_page_zoom(fresh, zoom.factor()) {
                let _ = self.engine.destroy_view(fresh);
                return Err(error);
            }
        }
        if let Err(error) = self.engine.navigate(fresh, target) {
            let _ = self.engine.destroy_view(fresh);
            return Err(error);
        }
        let prior_window = self.views[index].native_window.clone();
        let shown = match native_window.as_ref() {
            Some(window) => self.activate_stable_surface(fresh, window.clone()),
            None => self.engine.show(Some(fresh)),
        };
        if let Err(error) = shown {
            let _ = self.engine.destroy_view(fresh);
            return Err(error);
        }
        if let Err(error) = self.engine.destroy_view(old) {
            if let Some(window) = prior_window {
                let _ = self.engine.show_auxiliary(fresh, false);
                let _ = self.engine.show_auxiliary(old, true);
                self.page.set_visible(false);
                self.page = window;
                self.page.set_visible(true);
            } else {
                let _ = self.engine.show(Some(old));
            }
            let _ = self.engine.destroy_view(fresh);
            return Err(error);
        }
        self.views[index] = Tab {
            id: fresh,
            native_window,
            chrome,
            console: ConsoleLog::default(),
            url: Some(target.clone()),
            title: None,
            cursor: Cursor::default(),
            zoom,
            back: false,
            forward: false,
            status: "Recovering page",
            crashed: false,
            restore_pending: false,
            awaiting_initial_url: target.as_str() != "about:blank",
        };
        self.composing = false;
        self.session_dirty = true;
        self.toolbar
            .set_view_label(index, &tab_label(None, Some(target)));
        self.switch_to(index)?;
        Ok(())
    }

    fn reopen_closed(&mut self, event_loop: &ActiveEventLoop) -> Result<(), EngineError> {
        if let Some(target) = self.recently_closed.latest().cloned() {
            self.create_tab(event_loop, Some(target))?;
            self.switch_to(self.views.len() - 1)?;
            self.recently_closed.forget_latest();
        }
        Ok(())
    }

    fn switch_to(&mut self, index: usize) -> Result<(), EngineError> {
        #[cfg(feature = "local-debugger")]
        if self.active != Some(index) {
            self.clear_document_sources();
        }
        let id = self.views[index].id;
        // No view may occupy both roles. Selecting the secondary tab or a
        // different workspace collapses the borrowed pane without destroying it.
        if self.split.as_ref().is_some_and(|pane| {
            pane.retained_tab
                && (pane.id == id || self.views[index].chrome.workspace != self.current_workspace)
        }) {
            self.release_split()?;
        }
        if self.views[index].restore_pending {
            let target = self.views[index]
                .url
                .clone()
                .ok_or(EngineError::BackendFailed("restoring tab URL"))?;
            self.engine.navigate(id, &target)?;
            self.views[index].restore_pending = false;
            self.views[index].status = "Restoring";
        }
        if let Some(window) = self.views[index].native_window.clone() {
            self.activate_stable_surface(id, window)?;
        } else {
            self.engine.show(Some(id))?;
        }
        let tab = &self.views[index];
        set_cursor(&self.page, tab.cursor);
        self.toolbar.select_view(index);
        self.toolbar
            .set_address(tab.url.as_ref().map_or("about:blank", Url::as_str));
        self.toolbar.status(tab.status);
        self.toolbar.set_origin(tab.url.as_ref().filter(|_| !tab.crashed && !tab.awaiting_initial_url && !tab.restore_pending));
        self.toolbar.set_zoom(tab.zoom, !tab.crashed);
        self.toolbar
            .set_history(tab.back && !tab.crashed, tab.forward && !tab.crashed);
        self.session_dirty |= self.active != Some(index);
        self.active = Some(index);
        self.console_dirty = true;
        self.current_workspace = self.views[index].chrome.workspace;
        self.strip_dirty = true;
        self.refresh_strip();
        self.update_title();
        self.update_bookmark_state();
        self.focus_page()?;
        self.engine.focus(id, true)?;
        self.page.request_redraw();
        Ok(())
    }

    fn focus_page(&self) -> Result<(), EngineError> {
        let page = toolbar::hwnd(&self.page)
            .map_err(|_| EngineError::BackendFailed("setting native focus"))?;
        // SAFETY: The live child window belongs to the current event-loop thread.
        unsafe { SetFocus(page) };
        Ok(())
    }

    fn update_title(&self) {
        let title = self
            .active
            .and_then(|index| self.views[index].title.as_deref());
        let title = title
            .unwrap_or_default()
            .chars()
            .filter(|character| !character.is_control())
            .take(100)
            .collect::<String>();
        let label = if self.temporary {
            "URN Temporary Preview"
        } else if self.stable_tabs {
            "URN Stable Tab Preview"
        } else {
            "URN Preview"
        };
        self.parent.set_title(
            if title.is_empty() {
                label.to_owned()
            } else {
                format!("{title} — {label}")
            }
            .as_str(),
        );
    }

    fn confirm_data_clear(&self, cache_only: bool) -> Result<bool, EngineError> {
        let owner = toolbar::hwnd(&self.parent)
            .map_err(|_| EngineError::BackendFailed("settings dialog"))?;
        let message = if cache_only {
            w!("Clear the HTTP cache for this browser process? This does not clear site storage.")
        } else {
            w!(
                "Clear cookies and local/session Web Storage for all known sites in this browser process? You may be signed out. IndexedDB and other data are not covered."
            )
        };
        // SAFETY: The owner window and static strings remain valid during the modal call.
        Ok(unsafe {
            MessageBoxW(
                owner,
                message,
                w!("URN settings"),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            )
        } == IDYES)
    }

    #[cfg(feature = "local-debugger")]
    fn clear_document_sources(&mut self) {
        self.engine.document_sources_cancel();
        if self.document_sources.take().is_some() {
            self.console_dirty = true;
        }
    }

    fn command(&mut self, event_loop: &ActiveEventLoop, action: u16) -> Result<(), EngineError> {
        #[cfg(feature = "local-debugger")]
        if action != toolbar::DOCUMENT_SOURCES {
            self.clear_document_sources();
        }
        #[cfg(feature = "owned-download")]
        if matches!(
            action,
            toolbar::SAVE_ATTACHMENT | toolbar::CANCEL_ATTACHMENT
        ) {
            if self.temporary {
                self.toolbar
                    .status("Downloads disabled in temporary preview");
                return Ok(());
            }
            if !self.toolbar.address_has_focus() {
                return Ok(());
            }
            if action == toolbar::CANCEL_ATTACHMENT {
                self.toolbar.status(match self.download_job.as_ref() {
                    Some(job) if job.cancel() => "Cancelling attachment",
                    Some(_) => "Attachment already completing or cancelled",
                    None => "No active attachment",
                });
                return Ok(());
            }
            if self.download_job.is_some() {
                self.toolbar
                    .status("One attachment at a time; Ctrl+Shift+Backspace cancels");
                return Ok(());
            }
            let typed = self.toolbar.address();
            let url = Url::parse(typed.trim()).map_err(|_| EngineError::InvalidUrl)?;
            let owner = toolbar::hwnd(&self.parent)
                .map_err(|_| EngineError::BackendFailed("native Save As owner"))?;
            let proxy = self.download_proxy.clone();
            match crate::download_consent::start_direct_job(
                owner,
                &url,
                self.engine.as_mut(),
                move |outcome| {
                    let _ = proxy.send_event(HostEvent::DownloadFinished(outcome));
                },
            ) {
                Ok(Some(job)) => {
                    self.download_job = Some(job);
                    self.toolbar.status(
                        "Saving attachment; focus address and Ctrl+Shift+Backspace to cancel",
                    );
                }
                Ok(None) => self.toolbar.status("Save As cancelled; no request sent"),
                Err(_) => self.toolbar.status("Attachment could not start"),
            }
            return Ok(());
        }
        let Some(id) = self.active_id() else {
            return Ok(());
        };
        // Invalidate pending inspector results for intervening chrome commands.
        // No result is allowed to follow a tab switch or navigation command.
        self.pending_outline = None;
        match action {
            #[cfg(feature = "local-debugger")]
            toolbar::DOCUMENT_SOURCES => {
                if !self.document_inspector {
                    self.toolbar.status("Document inspection disabled");
                    return Ok(());
                }
                if !self
                    .active
                    .is_some_and(|i| self.views[i].status == "Loaded" && !self.views[i].crashed)
                {
                    self.toolbar.status("Wait for a committed document");
                    return Ok(());
                }
                self.engine.document_sources_request(id)?;
                self.document_sources = None;
                self.console_visible = true;
                self.toolbar.set_console_visible(true);
                self.console_dirty = true;
                self.resize();
                self.toolbar.status("Inspecting committed document sources");
            }
            toolbar::FOCUS_ADDRESS => self.toolbar.focus_address(),
            toolbar::SEARCH_ADDRESS => self.toolbar.focus_search(),
            toolbar::REVERT_ADDRESS => {
                let tab = &self.views[self.active.expect("active view")];
                self.toolbar.set_address(tab.url.as_ref().map_or("about:blank", Url::as_str));
                self.focus_page()?;
            }
            toolbar::TOGGLE_TOOLS => {
                self.toolbar.toggle_tools();
                self.resize();
            }
            toolbar::ZOOM_OUT | toolbar::ZOOM_RESET | toolbar::ZOOM_IN => {
                let index = self.active.expect("active view");
                let tab = &mut self.views[index];
                if tab.crashed {
                    return Ok(());
                }
                let zoom = match action {
                    toolbar::ZOOM_OUT => tab.zoom.decrease(),
                    toolbar::ZOOM_IN => tab.zoom.increase(),
                    _ => crate::zoom::Zoom::default(),
                };
                if zoom != tab.zoom {
                    self.engine.set_page_zoom(id, zoom.factor())?;
                    tab.zoom = zoom;
                }
                self.toolbar.set_zoom(tab.zoom, true);
                self.toolbar.status(&format!("Page zoom: {}%", tab.zoom.percent()));
            }
            toolbar::NEXT_VIEW | toolbar::PREVIOUS_VIEW => {
                if let Some(index) = self.active {
                    let meta: Vec<_> = self.views.iter().map(|t| t.chrome).collect();
                    if let Some(next) = workspace::cycle(
                        &meta,
                        self.current_workspace,
                        self.views[index].chrome.command,
                        action == toolbar::PREVIOUS_VIEW,
                    ) {
                        if let Some(next_index) =
                            self.views.iter().position(|t| t.chrome.command == next)
                        {
                            self.switch_to(next_index)?;
                        }
                    }
                }
            }
            toolbar::BACK => self.engine.back(id)?,
            toolbar::FORWARD => self.engine.forward(id)?,
            toolbar::RELOAD => {
                let index = self.active.expect("active view");
                if self.views[index].crashed {
                    let target = self.views[index]
                        .url
                        .clone()
                        .unwrap_or_else(|| Url::parse("about:blank").expect("static URL"));
                    self.recover_active(event_loop, &target)?;
                } else {
                    self.engine.reload(id)?;
                }
            }
            toolbar::STOP => self.engine.stop(id)?,
            toolbar::NEW_VIEW => {
                self.new_view(event_loop)?;
            }
            toolbar::CLOSE_VIEW => self.close_active(event_loop)?,
            toolbar::REOPEN_VIEW => self.reopen_closed(event_loop)?,
            toolbar::VIEWS => {
                if let Some(index) = self
                    .toolbar
                    .selected_view()
                    .filter(|index| *index < self.views.len())
                {
                    self.switch_to(index)?;
                }
            }
            toolbar::WORKSPACE => {
                if let Some(w) = self.toolbar.workspace_selection() {
                    self.switch_workspace(event_loop, w)?;
                }
            }
            toolbar::MOVE_WORKSPACE => {
                if self.split.as_ref().is_some_and(|pane| pane.retained_tab) {
                    self.release_split()?;
                }
                if let Some(index) = self.active {
                    self.views[index].chrome.workspace =
                        (self.current_workspace + 1) % workspace::WORKSPACES.len();
                    self.current_workspace = self.views[index].chrome.workspace;
                    self.strip_dirty = true;
                    self.session_dirty = true;
                }
            }
            toolbar::PIN_TAB => {
                if let Some(index) = self.active {
                    self.views[index].chrome.pinned = !self.views[index].chrome.pinned;
                    self.strip_dirty = true;
                    self.session_dirty = true;
                }
            }
            toolbar::DUPLICATE_TAB => {
                let target = self
                    .active
                    .and_then(|i| self.views.get(i))
                    .and_then(|t| t.url.clone());
                self.create_tab(event_loop, target)?;
                self.switch_to(self.views.len() - 1)?;
            }
            toolbar::SPLIT_NARROWER | toolbar::SPLIT_WIDER => {
                if self.split.is_some() {
                    self.split_percent = if action == toolbar::SPLIT_NARROWER {
                        self.split_percent.saturating_sub(5).max(25)
                    } else {
                        (self.split_percent + 5).min(75)
                    };
                    self.resize();
                }
            }
            toolbar::SPLIT_SWAP => self.swap_live_panes(),
            toolbar::SPLIT_COPY_TAB => {
                if let Some(pane) = &self.split {
                    if !pane.crashed {
                        let target = self
                            .active
                            .and_then(|i| self.views[i].url.clone())
                            .unwrap_or_else(|| Url::parse("about:blank").expect("static URL"));
                        self.engine.navigate(pane.id, &target)?;
                        self.toolbar.set_split_address(target.as_str());
                    }
                }
            }
            toolbar::DOM_OUTLINE => {
                if self.temporary {
                    self.toolbar
                        .status("DOM diagnostics are disabled in temporary windows");
                } else if !self.active.is_some_and(|i| self.views[i].crashed) {
                    if !self.console_visible {
                        self.console_visible = true;
                        self.toolbar.set_console_visible(true);
                        self.resize();
                    }
                    let request = self.next_outline;
                    self.next_outline = request.checked_add(1).ok_or(
                        EngineError::BackendFailed("DOM outline request counter exhausted"),
                    )?;
                    self.engine.request_dom_outline(id, request)?;
                    self.pending_outline = Some((id, request));
                    self.toolbar
                        .status("DOM outline requested (untrusted page diagnostic)");
                }
            }
            toolbar::SETTINGS => {
                self.toolbar.toggle_settings();
                self.resize();
            }
            toolbar::CLEAR_CACHE => {
                if self.confirm_data_clear(true)? {
                    self.engine.clear_http_cache()?;
                    self.toolbar.status("HTTP cache clear requested");
                }
            }
            toolbar::CLEAR_SITE_DATA => {
                if self.confirm_data_clear(false)? {
                    self.engine.clear_cookies_and_web_storage()?;
                    self.toolbar
                        .status("Cookie and Web Storage clear requested");
                }
            }
            toolbar::TEMPORARY_WINDOW => {
                let executable = std::env::current_exe()
                    .map_err(|_| EngineError::BackendFailed("locating URN executable"))?;
                std::process::Command::new(executable)
                    .arg("--temporary-supervisor")
                    .env_remove("URN_SESSION_FILE")
                    .env_remove("URN_LIBRARY_FILE")
                    .env_remove("URN_SITE_PROFILE_DIR")
                    .spawn()
                    .map_err(|_| {
                        EngineError::BackendFailed("starting temporary browser process")
                    })?;
                self.toolbar.status(
                    "Temporary browser process started; not an anonymity or sandbox guarantee",
                );
            }
            toolbar::NETWORK_LOG => {
                if self.temporary {
                    self.toolbar
                        .status("Request recording is disabled in temporary windows");
                } else {
                    let enabled = !self.network_recording;
                    self.engine.observe_requests(enabled)?;
                    #[cfg(feature = "response-metadata")]
                    if let Err(error) = self.engine.observe_responses(enabled) {
                        let _ = self.engine.observe_requests(!enabled);
                        return Err(error);
                    }
                    self.response_log.clear();
                    self.network_recording = enabled;
                    self.toolbar.set_network_recording(enabled);
                    if enabled && !self.console_visible {
                        self.console_visible = true;
                        self.toolbar.set_console_visible(true);
                        self.console_dirty = true;
                        self.resize();
                    }
                    if !enabled {
                        // Clear the mixed transcript to discard every request entry.
                        for tab in &mut self.views {
                            tab.console.clear();
                        }
                        self.console_dirty = true;
                        self.toolbar.set_console_text("");
                    }
                }
            }
            toolbar::CONSOLE => {
                self.console_visible = !self.console_visible;
                self.toolbar.set_console_visible(self.console_visible);
                if !self.console_visible {
                    self.engine.observe_requests(false)?;
                    #[cfg(feature = "response-metadata")]
                    self.engine.observe_responses(false)?;
                    self.response_log.clear();
                    self.network_recording = false;
                    self.toolbar.set_network_recording(false);
                    for tab in &mut self.views {
                        tab.console.clear();
                    }
                    self.toolbar.set_console_text("");
                }
                self.console_dirty = true;
                self.resize();
                self.toolbar.status(if self.console_visible {
                    "Console recording (in memory only)"
                } else {
                    "Console cleared"
                });
            }
            toolbar::RECORD_HISTORY => {
                if self.temporary {
                    self.toolbar
                        .status("History recording is disabled in temporary windows");
                    return Ok(());
                }
                self.record_history = !self.record_history;
                self.strip_dirty = true;
                self.session_dirty = true;
                self.toolbar.status(if self.record_history {
                    "Recording recent pages"
                } else {
                    "Recent-page recording paused"
                });
            }
            workspace::FIRST_TAB_COMMAND..=workspace::LAST_TAB_COMMAND => {
                if let Some(index) = self.views.iter().position(|t| {
                    t.chrome.command == action && t.chrome.workspace == self.current_workspace
                }) {
                    self.switch_to(index)?;
                }
            }
            toolbar::TOGGLE_BOOKMARK => {
                if let Some(index) = self.active {
                    let tab = &self.views[index];
                    if let Some(url) = &tab.url {
                        match self.library.toggle_bookmark(url, tab.title.as_deref()) {
                            Ok(added) => {
                                self.library_dirty = true;
                                self.toolbar.status(if added {
                                    "Bookmark added"
                                } else {
                                    "Bookmark removed"
                                });
                            }
                            Err(error) => self.toolbar.status(&error.to_string()),
                        }
                    }
                }
            }
            toolbar::BOOKMARKS | toolbar::HISTORY => {
                if let Some(index) = self.toolbar.library_selection(action) {
                    let entries = if action == toolbar::BOOKMARKS {
                        self.library.bookmarks()
                    } else {
                        self.library.history()
                    };
                    if let Some(target) = entries.get(index).map(|entry| entry.url.clone()) {
                        self.navigate_active(event_loop, &target)?;
                    }
                }
            }
            toolbar::CLEAR_HISTORY => {
                self.library.clear_history();
                self.library_dirty = true;
                self.toolbar.status("Recent pages cleared");
            }
            toolbar::SPLIT_GO => {
                let target = navigation_target(&self.toolbar.split_address())?;
                if let Some(pane) = &self.split {
                    if pane.crashed {
                        self.toolbar
                            .status("Right pane crashed; close and reopen it");
                    } else {
                        self.engine.navigate(pane.id, &target)?;
                        self.toolbar.set_split_address(target.as_str());
                    }
                }
            }
            toolbar::GO => {
                let typed = self.toolbar.address();
                let url = navigation_target(&typed)?;
                self.navigate_active(event_loop, &url)?;
            }
            _ => {}
        }
        self.persist_session();
        self.refresh_library();
        self.flush_library();
        self.refresh_strip();
        self.refresh_console();
        Ok(())
    }

    fn show_context_menus(&mut self) {
        // Only a foreground, visible native surface can show a menu.
        // Unselected and minimized documents cannot leave a queued popup.
        let primary = self.active_id().map(|id| (id, self.page.clone(), !self.occluded));
        let secondary = self.split.as_ref().map(|pane| (pane.id, pane.window.clone(), !pane.occluded && !pane.crashed));
        for (id, window, visible) in primary.into_iter().chain(secondary) {
            let Some(prompt) = self.engine.context_menu(id) else { continue; };
            let selection = if visible && !self.minimized {
                match (toolbar::hwnd(&self.parent), toolbar::hwnd(&window)) {
                    (Ok(owner), Ok(surface)) => crate::native_menu::choose(owner, surface, &prompt),
                    _ => None,
                }
            } else { None };
            if let Err(error) = self.engine.resolve_context_menu(id, prompt.token, selection) {
                self.toolbar.status(&error.to_string());
            }
        }
    }

    fn poll(&mut self, event_loop: &ActiveEventLoop) {
        for event in self.engine.poll() {
            match event {
                Event::BackendError(error) => self.toolbar.status(&error.to_string()),
                Event::View { id, event } => {
                    let awaiting_restored_url = self.views.iter().any(|tab| {
                        tab.id == id && (tab.restore_pending || tab.awaiting_initial_url)
                    });
                    if let Some(pane) = &mut self.split
                        && pane.id == id
                    {
                        match &event {
                            ViewEvent::FrameReady if !pane.occluded && !self.minimized => {
                                pane.window.request_redraw()
                            }
                            ViewEvent::CursorChanged(cursor) => set_cursor(&pane.window, *cursor),
                            ViewEvent::UrlChanged(url)
                                if !pane.crashed
                                    && RequestPolicy::default().allows_url(url)
                                    && !(pane.retained_tab
                                        && awaiting_restored_url
                                        && url.as_str() == "about:blank")
                                    && !self.toolbar.split_address_has_focus() =>
                            {
                                self.toolbar.set_split_address(url.as_str())
                            }
                            ViewEvent::Crashed => {
                                pane.crashed = true;
                                self.toolbar.status(
                                    "Secondary pane crashed; select tab and reload to retry",
                                );
                            }
                            _ => {}
                        }
                        if !pane.retained_tab {
                            continue;
                        }
                        // Retained panes also update their original tab model,
                        // history, title and session. Never consume those events.
                    }
                    let Some(index) = self.views.iter().position(|tab| tab.id == id) else {
                        continue;
                    };
                    let active = self.active == Some(index);
                    #[cfg(feature = "local-debugger")]
                    if active
                        && matches!(
                            &event,
                            ViewEvent::NavigationRequested(_)
                                | ViewEvent::UrlChanged(_)
                                | ViewEvent::LoadState(NavigationState::Started)
                                | ViewEvent::Crashed
                                | ViewEvent::CloseRequested
                        )
                    {
                        self.clear_document_sources();
                    }
                    if self.pending_outline.is_some_and(|(owner, _)| owner == id)
                        && matches!(
                            &event,
                            ViewEvent::NavigationRequested(_)
                                | ViewEvent::UrlChanged(_)
                                | ViewEvent::LoadState(NavigationState::Started)
                                | ViewEvent::Crashed
                                | ViewEvent::CloseRequested
                        )
                    {
                        self.pending_outline = None;
                    }
                    // Servo may paint an internal crash page. Keep the last
                    // real URL and failed status, so Reload retries that URL
                    // rather than an internal crash-page navigation.
                    if self.views[index].crashed
                        && matches!(
                            &event,
                            ViewEvent::UrlChanged(_)
                                | ViewEvent::TitleChanged(_)
                                | ViewEvent::HistoryChanged { .. }
                                | ViewEvent::LoadState(_)
                        )
                    {
                        continue;
                    }
                    match event {
                        ViewEvent::TitleChanged(title) => {
                            if let Some(index) = self.views.iter().position(|tab| tab.id == id) {
                                let tab = &mut self.views[index];
                                tab.title = title;
                                self.strip_dirty = true;
                                self.toolbar.set_view_label(
                                    index,
                                    &tab_label(tab.title.as_deref(), tab.url.as_ref()),
                                );
                            }
                            if active {
                                self.update_title();
                            }
                        }
                        ViewEvent::UrlChanged(url) => {
                            // Internal error/crash documents are not a restorable address.
                            if !RequestPolicy::default().allows_url(&url) {
                                continue;
                            }
                            if let Some(index) = self.views.iter().position(|tab| tab.id == id) {
                                let tab = &mut self.views[index];
                                // The new WebView emits its initial about:blank before
                                // the requested URL. Do not erase an unvisited restored tab.
                                if tab.restore_pending
                                    || (tab.awaiting_initial_url && url.as_str() == "about:blank")
                                {
                                    continue;
                                }
                                tab.awaiting_initial_url = false;
                                if active {
                                    self.toolbar.set_origin(Some(&url));
                                    if !self.toolbar.address_has_focus() {
                                        self.toolbar.set_address(url.as_str());
                                    }
                                }
                                self.session_dirty |= tab.url.as_ref() != Some(&url);
                                tab.url = Some(url);
                                self.strip_dirty = true;
                                self.toolbar.set_view_label(
                                    index,
                                    &tab_label(tab.title.as_deref(), tab.url.as_ref()),
                                );
                            }
                        }
                        ViewEvent::DomOutline { request, result }
                            if active
                                && self.console_visible
                                && self.pending_outline == Some((id, request)) =>
                        {
                            self.pending_outline = None;
                            match result {
                                Ok(outline) => {
                                    self.views[index]
                                        .console
                                        .push("[DOM outline: page-derived; tag names only]");
                                    for line in outline.lines() {
                                        self.views[index].console.push(line);
                                    }
                                    self.console_dirty = true;
                                }
                                Err(error) => self.toolbar.status(&error.to_string()),
                            }
                        }
                        ViewEvent::ResourceRequested(request) if self.network_recording => {
                            let line = format!(
                                "[request] {} {} {}{}{}",
                                request.method,
                                request.origin,
                                if request.host_policy_allowed {
                                    "host policy: allowed"
                                } else {
                                    "host policy: denied"
                                },
                                if request.redirect { " (redirect)" } else { "" },
                                if request.main_frame {
                                    " (main frame)"
                                } else {
                                    ""
                                }
                            );
                            self.views[index].console.push(&line);
                            self.console_dirty |= active;
                        }
                        ViewEvent::Console(message) if self.console_visible && !self.temporary => {
                            self.views[index].console.push(&message);
                            self.console_dirty |= active;
                        }
                        ViewEvent::CursorChanged(cursor) => {
                            if let Some(tab) = self.views.iter_mut().find(|tab| tab.id == id) {
                                tab.cursor = cursor;
                            }
                            if active {
                                set_cursor(&self.page, cursor);
                            }
                        }
                        ViewEvent::FrameReady if active && !self.occluded && !self.minimized => {
                            self.page.request_redraw();
                        }
                        ViewEvent::HistoryChanged { back, forward } => {
                            if let Some(tab) = self.views.iter_mut().find(|tab| tab.id == id) {
                                tab.back = back;
                                tab.forward = forward;
                            }
                            if active {
                                self.toolbar.set_history(back, forward);
                            }
                        }
                        ViewEvent::LoadState(state) => {
                            let status = match state {
                                NavigationState::Started => "Loading",
                                NavigationState::HeadParsed => "Receiving page",
                                NavigationState::Complete => "Loaded",
                                NavigationState::Stopped => "Stopped",
                            };
                            if let Some(tab) = self.views.iter_mut().find(|tab| tab.id == id) {
                                tab.status = status;
                            }
                            if self.record_history && state == NavigationState::Complete {
                                let tab = &self.views[index];
                                if !tab.restore_pending && !tab.awaiting_initial_url && !tab.crashed
                                {
                                    if let Some(url) = &tab.url {
                                        self.library_dirty |=
                                            self.library.visit(url, tab.title.as_deref());
                                    }
                                }
                            }
                            if active {
                                self.toolbar.status(status);
                            }
                        }
                        ViewEvent::NavigationBlocked if active => {
                            self.toolbar.status("Navigation blocked")
                        }
                        ViewEvent::PermissionDenied(_) if active => {
                            self.toolbar.status("Page permission denied")
                        }
                        ViewEvent::NewWindowDenied if active => {
                            self.toolbar.status("Pop-up blocked")
                        }
                        ViewEvent::Crashed => {
                            if let Some(tab) = self.views.iter_mut().find(|tab| tab.id == id) {
                                tab.status = "Page process failed — reload to retry";
                                tab.crashed = true;
                                tab.restore_pending = false;
                            }
                            if active {
                                self.toolbar.status("Page process failed — reload to retry");
                                self.toolbar.set_history(false, false);
                                self.toolbar.set_zoom(self.views[index].zoom, false);
                                self.toolbar.set_origin(None);
                            }
                        }
                        ViewEvent::CloseRequested if active => {
                            if let Err(error) = self.close_active(event_loop) {
                                self.toolbar.status(&error.to_string());
                            }
                        }
                        ViewEvent::CloseRequested
                            if self
                                .split
                                .as_ref()
                                .is_some_and(|p| p.retained_tab && p.id == id) =>
                        {
                            // Treat a content close request as role release, not
                            // implicit destruction of an ordinary pinned tab.
                            if let Err(error) = self.release_split() {
                                self.toolbar.status(&error.to_string());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        #[cfg(feature = "local-debugger")]
        if self.document_inspector && self.engine.document_sources_pending() {
            match self.engine.document_sources_poll() {
                Ok(Some(result))
                    if Some(result.view) == self.active_id() && self.console_visible =>
                {
                    self.toolbar
                        .status(&format!("{} document sources", result.sources.len()));
                    self.document_sources = Some(result);
                    self.console_dirty = true;
                }
                Ok(_) => {}
                Err(error) => self.toolbar.status(&error.to_string()),
            }
        }
        self.show_context_menus();
        self.persist_session();
        if self.library_dirty {
            self.refresh_library();
            self.flush_library();
        } else {
            self.update_bookmark_state();
        }
        #[cfg(feature = "response-metadata")]
        if self.network_recording && !self.temporary {
            match self.engine.drain_response_metadata() {
                Ok((records, dropped)) => {
                    if dropped != 0 {
                        self.response_log.push(&format!(
                            "[response] {dropped} older completion records dropped"
                        ));
                        self.console_dirty = true;
                    }
                    for record in records {
                        let status = if record.status == 0 {
                            "network error".to_owned()
                        } else {
                            record.status.to_string()
                        };
                        let size = record
                            .decoded_bytes
                            .map(|n| format!("{n} decoded bytes"))
                            .unwrap_or_else(|| "size unknown".to_owned());
                        self.response_log.push(&format!(
                            "[response] {} {} — {} — {}",
                            status,
                            record.origin,
                            size,
                            if record.completed {
                                "complete"
                            } else {
                                "incomplete"
                            }
                        ));
                        self.console_dirty = true;
                    }
                }
                Err(error) => self.toolbar.status(&error.to_string()),
            }
        }
        self.refresh_strip();
        self.refresh_console();
    }

    fn page_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        event: WindowEvent,
    ) -> Result<(), EngineError> {
        let Some(id) = self.active_id() else {
            return Ok(());
        };
        let input = match event {
            WindowEvent::RedrawRequested if !self.occluded && !self.minimized => {
                return self.engine.present(id);
            }
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.consumed_shortcuts.clear();
                }
                if self.active.is_some_and(|index| self.views[index].crashed) {
                    return Ok(());
                }
                return self.engine.focus(id, focused);
            }
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                if !occluded {
                    self.page.request_redraw();
                }
                return Ok(());
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                return Ok(());
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = Point {
                    x: position.x as f32,
                    y: position.y as f32,
                };
                Input::PointerMoved(self.pointer)
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    NativeButton::Left => MouseButton::Left,
                    NativeButton::Middle => MouseButton::Middle,
                    NativeButton::Right => MouseButton::Right,
                    _ => return Ok(()),
                };
                let pressed = state == ElementState::Pressed;
                if pressed {
                    self.focus_page()?;
                }
                Input::PointerButton {
                    point: self.pointer,
                    button,
                    pressed,
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (f64::from(x) * 38.0, f64::from(y) * 38.0),
                    MouseScrollDelta::PixelDelta(delta) => (delta.x, delta.y),
                };
                Input::Wheel {
                    point: self.pointer,
                    dx,
                    dy,
                    lines: false,
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    if event.state == ElementState::Released
                        && self.consumed_shortcuts.remove(&code)
                    {
                        return Ok(());
                    }
                    if event.state == ElementState::Pressed
                        && self.consumed_shortcuts.contains(&code)
                    {
                        return Ok(());
                    }
                }
                let key = match event.physical_key {
                    PhysicalKey::Code(KeyCode::KeyL) => "L",
                    PhysicalKey::Code(KeyCode::KeyD) => "D",
                    PhysicalKey::Code(KeyCode::KeyT) => "T",
                    PhysicalKey::Code(KeyCode::KeyW) => "W",
                    PhysicalKey::Code(KeyCode::KeyR) => "R",
                    PhysicalKey::Code(KeyCode::KeyK) => "K",
                    PhysicalKey::Code(KeyCode::Equal | KeyCode::NumpadAdd) => "+",
                    PhysicalKey::Code(KeyCode::Minus | KeyCode::NumpadSubtract) => "-",
                    PhysicalKey::Code(KeyCode::Digit0 | KeyCode::Numpad0) => "0",
                    PhysicalKey::Code(KeyCode::F5) => "F5",
                    PhysicalKey::Code(KeyCode::Tab) => "Tab",
                    PhysicalKey::Code(KeyCode::ArrowLeft) => "Left",
                    PhysicalKey::Code(KeyCode::ArrowRight) => "Right",
                    _ => "",
                };
                if !self.composing
                    && let Some(action) = shortcut(
                        key,
                        self.modifiers.control_key(),
                        self.modifiers.shift_key(),
                        self.modifiers.alt_key(),
                    )
                {
                    if event.state == ElementState::Pressed && !event.repeat {
                        if let PhysicalKey::Code(code) = event.physical_key {
                            self.consumed_shortcuts.insert(code);
                        }
                        return self.command(event_loop, action);
                    }
                    return Ok(());
                }
                Input::Keyboard(keyboard(event, self.modifiers, self.composing))
            }
            WindowEvent::Ime(ime) => {
                if self.active.is_some_and(|index| self.views[index].crashed) {
                    return Ok(());
                }
                let (state, data) = match ime {
                    Ime::Enabled => return Ok(()),
                    Ime::Preedit(text, _) => {
                        if !self.composing {
                            self.composing = true;
                            self.engine.input(
                                id,
                                Input::Composition(CompositionEvent {
                                    state: CompositionState::Start,
                                    data: String::new(),
                                }),
                            )?;
                        }
                        (CompositionState::Update, text)
                    }
                    Ime::Commit(text) => {
                        // Some IMEs commit without a preceding preedit.
                        if !self.composing {
                            self.engine.input(
                                id,
                                Input::Composition(CompositionEvent {
                                    state: CompositionState::Start,
                                    data: String::new(),
                                }),
                            )?;
                        }
                        self.engine.input(
                            id,
                            Input::Composition(CompositionEvent {
                                state: CompositionState::Update,
                                data: text.clone(),
                            }),
                        )?;
                        self.composing = false;
                        (CompositionState::End, text)
                    }
                    Ime::Disabled if self.composing => {
                        self.composing = false;
                        (CompositionState::End, String::new())
                    }
                    _ => return Ok(()),
                };
                Input::Composition(CompositionEvent { state, data })
            }
            _ => return Ok(()),
        };
        if self.active.is_some_and(|index| self.views[index].crashed) {
            return Ok(());
        }
        self.engine.input(id, input)
    }
}

// Cursor vocabulary matches Servo's reference host at the pinned revision.
fn set_cursor(window: &Window, cursor: Cursor) {
    let icon = match cursor {
        Cursor::Default => CursorIcon::Default,
        Cursor::Pointer => CursorIcon::Pointer,
        Cursor::ContextMenu => CursorIcon::ContextMenu,
        Cursor::Help => CursorIcon::Help,
        Cursor::Progress => CursorIcon::Progress,
        Cursor::Wait => CursorIcon::Wait,
        Cursor::Cell => CursorIcon::Cell,
        Cursor::Crosshair => CursorIcon::Crosshair,
        Cursor::Text => CursorIcon::Text,
        Cursor::VerticalText => CursorIcon::VerticalText,
        Cursor::Alias => CursorIcon::Alias,
        Cursor::Copy => CursorIcon::Copy,
        Cursor::Move => CursorIcon::Move,
        Cursor::NoDrop => CursorIcon::NoDrop,
        Cursor::NotAllowed => CursorIcon::NotAllowed,
        Cursor::Grab => CursorIcon::Grab,
        Cursor::Grabbing => CursorIcon::Grabbing,
        Cursor::EResize => CursorIcon::EResize,
        Cursor::NResize => CursorIcon::NResize,
        Cursor::NeResize => CursorIcon::NeResize,
        Cursor::NwResize => CursorIcon::NwResize,
        Cursor::SResize => CursorIcon::SResize,
        Cursor::SeResize => CursorIcon::SeResize,
        Cursor::SwResize => CursorIcon::SwResize,
        Cursor::WResize => CursorIcon::WResize,
        Cursor::EwResize => CursorIcon::EwResize,
        Cursor::NsResize => CursorIcon::NsResize,
        Cursor::NeswResize => CursorIcon::NeswResize,
        Cursor::NwseResize => CursorIcon::NwseResize,
        Cursor::ColResize => CursorIcon::ColResize,
        Cursor::RowResize => CursorIcon::RowResize,
        Cursor::AllScroll => CursorIcon::AllScroll,
        Cursor::ZoomIn => CursorIcon::ZoomIn,
        Cursor::ZoomOut => CursorIcon::ZoomOut,
        Cursor::None => {
            window.set_cursor_visible(false);
            return;
        }
        _ => CursorIcon::Default,
    };
    window.set_cursor(icon);
    window.set_cursor_visible(true);
}

fn keyboard(
    event: KeyEvent,
    native_modifiers: ModifiersState,
    is_composing: bool,
) -> KeyboardEvent {
    let state = if event.state == ElementState::Pressed {
        KeyState::Down
    } else {
        KeyState::Up
    };
    let key = match event.logical_key {
        NativeKey::Character(character) => Key::Character(character.to_string()),
        NativeKey::Named(named) => Key::Named(
            format!("{named:?}")
                .parse()
                .unwrap_or(NamedKey::Unidentified),
        ),
        NativeKey::Dead(_) => Key::Named(NamedKey::Dead),
        _ => Key::Named(NamedKey::Unidentified),
    };
    let code = match event.physical_key {
        PhysicalKey::Code(code) => format!("{code:?}").parse().unwrap_or(Code::Unidentified),
        _ => Code::Unidentified,
    };
    let location = match event.location {
        KeyLocation::Standard => Location::Standard,
        KeyLocation::Left => Location::Left,
        KeyLocation::Right => Location::Right,
        KeyLocation::Numpad => Location::Numpad,
    };
    let mut modifiers = Modifiers::empty();
    modifiers.set(Modifiers::SHIFT, native_modifiers.shift_key());
    modifiers.set(Modifiers::ALT, native_modifiers.alt_key());
    modifiers.set(Modifiers::CONTROL, native_modifiers.control_key());
    modifiers.set(Modifiers::META, native_modifiers.super_key());
    KeyboardEvent {
        state,
        key,
        code,
        location,
        modifiers,
        repeat: event.repeat,
        is_composing,
    }
}

// Read only an explicitly configured local list; never download rules at startup.
#[cfg(feature = "brave-content-blocking")]
fn read_content_filters() -> Result<Option<String>, Box<dyn Error>> {
    use std::io::Read;

    const LIMIT: u64 = 16 * 1024 * 1024;
    let Some(path) = std::env::var_os("URN_ADBLOCK_FILTERS") else {
        return Ok(None);
    };
    let file = std::fs::File::open(path)?;
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err("content filter list exceeds 16 MiB".into());
    }
    Ok(Some(text))
}
