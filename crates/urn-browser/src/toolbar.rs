// SPDX-License-Identifier: MPL-2.0

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io;
use std::ptr::null_mut;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::Controls::EM_SETSEL;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetCapture, GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus,
    VK_CONTROL, VK_F5, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CB_ADDSTRING, CB_DELETESTRING, CB_GETCURSEL, CB_INSERTSTRING, CB_RESETCONTENT, CB_SETCURSEL,
    CBN_SELCHANGE, CBS_DROPDOWNLIST, CreateWindowExW, DestroyWindow, ES_AUTOHSCROLL,
    ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, GetCursorPos, GetDlgCtrlID, GetParent,
    GetWindowRect, GetWindowTextW, IDC_SIZEWE, LoadCursorW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE,
    SWP_NOZORDER, SendMessageW, SetCursor, SetWindowPos, SetWindowTextW, ShowWindow, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_COMMAND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_SETCURSOR, WM_SYSKEYDOWN, WS_CHILD, WS_EX_CLIENTEDGE, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows_sys::core::{PCWSTR, w};
use winit::event_loop::EventLoopProxy;
use winit::window::Window;

use crate::windows::HostEvent;

pub const BACK: u16 = 1;
pub const FORWARD: u16 = 2;
pub const RELOAD: u16 = 3;
pub const STOP: u16 = 4;
pub const GO: u16 = 5;
pub const NEW_VIEW: u16 = 6;
pub const CLOSE_VIEW: u16 = 7;
pub const VIEWS: u16 = 8;
const ADDRESS: u16 = 9;
const STATUS: u16 = 10;
pub const FOCUS_ADDRESS: u16 = 11;
pub const NEXT_VIEW: u16 = 12;
pub const PREVIOUS_VIEW: u16 = 13;
pub const REOPEN_VIEW: u16 = 14;
pub const TOGGLE_BOOKMARK: u16 = 15;
pub const BOOKMARKS: u16 = 16;
pub const HISTORY: u16 = 17;
pub const CLEAR_HISTORY: u16 = 18;
pub const WORKSPACE: u16 = 22;
pub const MOVE_WORKSPACE: u16 = 23;
pub const PIN_TAB: u16 = 24;
pub const DUPLICATE_TAB: u16 = 25;
pub const RECORD_HISTORY: u16 = 26;
pub const CONSOLE: u16 = 27;
const CONSOLE_TEXT: u16 = 28;
pub const SPLIT_TOGGLE: u16 = 29;
pub const SPLIT_GO: u16 = 30;
const SPLIT_ADDRESS: u16 = 31;
pub const SETTINGS: u16 = 32;
pub const CLEAR_CACHE: u16 = 33;
pub const CLEAR_SITE_DATA: u16 = 34;
pub const TEMPORARY_WINDOW: u16 = 35;
pub const NETWORK_LOG: u16 = 36;
pub const DOM_OUTLINE: u16 = 37;
pub const SPLIT_NARROWER: u16 = 38;
pub const SPLIT_WIDER: u16 = 39;
pub const SPLIT_COPY_TAB: u16 = 40;
const DIVIDER: u16 = 41;
pub const SPLIT_SWAP: u16 = 42;
pub const ZOOM_OUT: u16 = 46;
pub const ZOOM_RESET: u16 = 47;
pub const ZOOM_IN: u16 = 48;
pub const SEARCH_ADDRESS: u16 = 49;
pub const REVERT_ADDRESS: u16 = 50;
pub const TOGGLE_TOOLS: u16 = 51;
const ORIGIN_LABEL: u16 = 52;
#[cfg(feature = "local-debugger")]
pub const DOCUMENT_SOURCES: u16 = 43;
#[cfg(feature = "owned-download")]
pub const SAVE_ATTACHMENT: u16 = 44;
#[cfg(feature = "owned-download")]
pub const CANCEL_ATTACHMENT: u16 = 45;

pub fn hwnd(window: &Window) -> io::Result<HWND> {
    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => Ok(handle.hwnd.get() as HWND),
        _ => Err(io::Error::other("Win32 window handle is unavailable")),
    }
}

pub fn contains_screen_point(window: HWND, x: i32, y: i32) -> bool {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    (unsafe { GetWindowRect(window, &mut rect) != 0 })
        && x >= rect.left
        && x < rect.right
        && y >= rect.top
        && y < rect.bottom
}

pub fn move_window(window: HWND, x: i32, y: i32, width: i32, height: i32) {
    // SAFETY: Callers hold the live window or its parent on this thread.
    unsafe {
        SetWindowPos(
            window,
            null_mut(),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
    };
}

struct SubclassState {
    proxy: EventLoopProxy<HostEvent>,
    drag_start: Cell<Option<(i32, i32)>>,
}

struct Subclass {
    window: HWND,
    _state: Box<SubclassState>,
}

impl Subclass {
    fn install(window: HWND, proxy: EventLoopProxy<HostEvent>) -> io::Result<Self> {
        let state = Box::new(SubclassState {
            proxy,
            drag_start: Cell::new(None),
        });
        // SAFETY: The window is on this thread and the box stays live until Drop removes the subclass.
        let result =
            unsafe { SetWindowSubclass(window, Some(on_message), 1, &*state as *const _ as usize) };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            window,
            _state: state,
        })
    }
}

impl Drop for Subclass {
    fn drop(&mut self) {
        // SAFETY: Removal occurs on the registering thread before dropping the proxy.
        unsafe { RemoveWindowSubclass(self.window, Some(on_message), 1) };
    }
}

unsafe extern "system" fn on_message(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    reference: usize,
) -> LRESULT {
    // SAFETY: SetWindowSubclass receives the stable Box owned by Subclass.
    let state = unsafe { &*(reference as *const SubclassState) };
    let command = unsafe { GetDlgCtrlID(window) };
    // The ordinary native button still handles click, focus and capture.
    // Observe a real press/release pair; only the host may decide whether
    // this is a drop onto its other live pane.
    if (i32::from(crate::workspace::FIRST_TAB_COMMAND)
        ..=i32::from(crate::workspace::LAST_TAB_COMMAND))
        .contains(&command)
    {
        match msg {
            WM_LBUTTONDOWN => {
                let mut point = POINT { x: 0, y: 0 };
                state
                    .drag_start
                    .set(if unsafe { GetCursorPos(&mut point) } != 0 {
                        Some((point.x, point.y))
                    } else {
                        None
                    });
            }
            WM_LBUTTONUP => {
                let start = state.drag_start.take();
                if let Some((x, y)) = start.filter(|_| unsafe { GetCapture() } == window) {
                    let mut point = POINT { x: 0, y: 0 };
                    if unsafe { GetCursorPos(&mut point) } != 0
                        && (point.x.abs_diff(x) >= 8 || point.y.abs_diff(y) >= 8)
                    {
                        let _ = state.proxy.send_event(HostEvent::TabDrop {
                            command: command as u16,
                            x: point.x,
                            y: point.y,
                        });
                    }
                }
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => state.drag_start.set(None),
            _ => {}
        }
    }
    // A dedicated native gutter owns mouse capture. ScreenToClient avoids
    // using coordinates relative to a child that moves during the drag.
    if unsafe { GetDlgCtrlID(window) } == i32::from(DIVIDER) {
        match msg {
            WM_SETCURSOR => {
                unsafe {
                    SetCursor(LoadCursorW(null_mut(), IDC_SIZEWE));
                }
                return 1;
            }
            WM_LBUTTONDOWN => {
                unsafe {
                    SetCapture(window);
                }
                return 0;
            }
            WM_MOUSEMOVE | WM_LBUTTONUP if unsafe { GetCapture() } == window => {
                let mut point = POINT { x: 0, y: 0 };
                if unsafe {
                    GetCursorPos(&mut point) != 0
                        && ScreenToClient(GetParent(window), &mut point) != 0
                } {
                    let proxy = &state.proxy;
                    let _ = proxy.send_event(HostEvent::DividerDrag(point.x));
                }
                if msg == WM_LBUTTONUP {
                    unsafe {
                        ReleaseCapture();
                    }
                }
                return 0;
            }
            WM_CANCELMODE => {
                if unsafe { GetCapture() } == window {
                    unsafe {
                        ReleaseCapture();
                    }
                }
                return 0;
            }
            _ => {}
        }
    }
    let action = match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let key = match wparam as u16 {
                0x4c => "L",
                0x44 => "D",
                0x54 => "T",
                0x57 => "W",
                0x52 => "R",
                0x4b => "K",
                0xbb | 0x6b => "+", // VK_OEM_PLUS / VK_ADD
                0xbd | 0x6d => "-", // VK_OEM_MINUS / VK_SUBTRACT
                0x30 | 0x60 => "0", // top-row and numpad zero
                VK_TAB => "Tab",
                VK_F5 => "F5",
                VK_LEFT => "Left",
                VK_RIGHT => "Right",
                _ => "",
            };
            // SAFETY: These query the registering UI thread's keyboard state.
            let (ctrl, shift, alt, address) = unsafe {
                (
                    GetKeyState(i32::from(VK_CONTROL)) < 0,
                    GetKeyState(i32::from(VK_SHIFT)) < 0,
                    GetKeyState(i32::from(VK_MENU)) < 0,
                    GetDlgCtrlID(window),
                )
            };
            #[cfg(feature = "owned-download")]
            if address == i32::from(ADDRESS)
                && ctrl
                && shift
                && !alt
                && (wparam == usize::from(VK_RETURN) || wparam == 0x08)
            {
                if (lparam & (1 << 30)) == 0 {
                    let _ = state.proxy.send_event(HostEvent::Command(
                        if wparam == usize::from(VK_RETURN) {
                            SAVE_ATTACHMENT
                        } else {
                            CANCEL_ATTACHMENT
                        },
                    ));
                }
                return 0;
            }
            #[cfg(feature = "local-debugger")]
            if address == i32::from(ADDRESS) && wparam == 0x49 && ctrl && shift && !alt {
                if (lparam & (1 << 30)) == 0 {
                    let _ = state.proxy.send_event(HostEvent::Command(DOCUMENT_SOURCES));
                }
                return 0;
            }
            if address == i32::from(ADDRESS) && wparam == 0x1b && !ctrl && !alt && !shift {
                Some(REVERT_ADDRESS)
            } else if (address == i32::from(ADDRESS) || address == i32::from(SPLIT_ADDRESS))
                && wparam == usize::from(VK_RETURN)
                && !ctrl
                && !alt
            {
                Some(if address == i32::from(SPLIT_ADDRESS) {
                    SPLIT_GO
                } else {
                    GO
                })
            } else {
                let action = crate::browser_model::shortcut(key, ctrl, shift, alt);
                // Bit 30 is the previous key state; do not repeat destructive
                // tab commands while the key is held.
                if action.is_some() && (lparam & (1 << 30)) != 0 {
                    return 0;
                }
                action
            }
        }
        WM_COMMAND if lparam != 0 => {
            let id = wparam as u16;
            let notification = (wparam >> 16) as u32;
            match id {
                BACK..=CLOSE_VIEW
                | REOPEN_VIEW
                | TOGGLE_BOOKMARK
                | CLEAR_HISTORY
                | MOVE_WORKSPACE
                | PIN_TAB
                | DUPLICATE_TAB
                | RECORD_HISTORY
                | CONSOLE
                | SPLIT_TOGGLE
                | SPLIT_GO
                | SETTINGS
                | CLEAR_CACHE
                | CLEAR_SITE_DATA
                | TEMPORARY_WINDOW
                | NETWORK_LOG
                | DOM_OUTLINE
                | SPLIT_NARROWER
                | SPLIT_WIDER
                | SPLIT_COPY_TAB
                | SPLIT_SWAP
                | ZOOM_OUT
                | ZOOM_RESET
                | ZOOM_IN
                | SEARCH_ADDRESS
                | TOGGLE_TOOLS
                    if notification == 0 =>
                {
                    Some(id)
                }
                VIEWS | BOOKMARKS | HISTORY | WORKSPACE if notification == CBN_SELCHANGE => {
                    Some(id)
                }
                crate::workspace::FIRST_TAB_COMMAND..=crate::workspace::LAST_TAB_COMMAND
                    if notification == 0 =>
                {
                    Some(id)
                }
                _ => None,
            }
        }
        _ => None,
    };
    if let Some(action) = action {
        // SAFETY: The proxy is owned by the live subclass.
        let proxy = &state.proxy;
        let _ = proxy.send_event(HostEvent::Command(action));
        return 0;
    }
    // SAFETY: Forward the original message in the active subclass chain.
    unsafe { DefSubclassProc(window, msg, wparam, lparam) }
}

pub struct Toolbar {
    _parent_subclass: Subclass,
    _control_subclasses: Vec<Subclass>,
    _icons: Vec<crate::native_icons::ButtonImage>,
    buttons: [(HWND, i32); 8],
    address: HWND,
    views: HWND,
    status: HWND,
    search: HWND,
    zoom: [HWND; 3],
    origin: HWND,
    tools: HWND,
    tools_visible: bool,
    bookmark: HWND,
    bookmarks: HWND,
    history: HWND,
    clear_history: HWND,
    workspace: HWND,
    move_workspace: HWND,
    pin_tab: HWND,
    duplicate_tab: HWND,
    record_history: HWND,
    console_button: HWND,
    console_text: HWND,
    console_visible: bool,
    split_button: HWND,
    split_address: HWND,
    split_go: HWND,
    split_visible: bool,
    settings_visible: bool,
    settings: HWND,
    settings_buttons: [HWND; 5],
    split_controls: [HWND; 4],
    divider: HWND,
    parent: HWND,
    proxy: EventLoopProxy<HostEvent>,
    strip: BTreeMap<u16, (HWND, Subclass)>,
}

impl Toolbar {
    pub fn new(parent: HWND, proxy: EventLoopProxy<HostEvent>) -> io::Result<Self> {
        let buttons = [
            (control(parent, BACK, w!("BUTTON"), w!("Back"), 0, 0)?, 74),
            (
                control(parent, FORWARD, w!("BUTTON"), w!("Forward"), 0, 0)?,
                88,
            ),
            (
                control(parent, RELOAD, w!("BUTTON"), w!("Reload"), 0, 0)?,
                84,
            ),
            (control(parent, STOP, w!("BUTTON"), w!("Stop"), 0, 0)?, 68),
            (control(parent, GO, w!("BUTTON"), w!("Go"), 0, 0)?, 45),
            (
                control(parent, NEW_VIEW, w!("BUTTON"), w!("New tab"), 0, 0)?,
                100,
            ),
            (
                control(parent, CLOSE_VIEW, w!("BUTTON"), w!("Close tab"), 0, 0)?,
                112,
            ),
            (
                control(parent, REOPEN_VIEW, w!("BUTTON"), w!("Reopen"), 0, 0)?,
                75,
            ),
        ];
        let address = control(
            parent,
            ADDRESS,
            w!("EDIT"),
            w!("about:blank"),
            ES_AUTOHSCROLL as u32,
            WS_EX_CLIENTEDGE,
        )?;
        let views = control(
            parent,
            VIEWS,
            w!("COMBOBOX"),
            w!(""),
            CBS_DROPDOWNLIST as u32,
            0,
        )?;
        let status = control(parent, STATUS, w!("STATIC"), w!("Ready"), 0, 0)?;
        let search = control(parent, SEARCH_ADDRESS, w!("BUTTON"), w!("Search..."), 0, 0)?;
        let tools = control(parent, TOGGLE_TOOLS, w!("BUTTON"), w!("Tools"), 0, 0)?;
        // An independent read-only native field keeps the committed origin
        // visible even while the editable address bar contains a draft.
        let origin = control(parent, ORIGIN_LABEL, w!("EDIT"), w!("Origin: No web origin"),
            ES_READONLY as u32 | ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE)?;
        let zoom = [
            control(parent, ZOOM_OUT, w!("BUTTON"), w!("-"), 0, 0)?,
            control(parent, ZOOM_RESET, w!("BUTTON"), w!("100%"), 0, 0)?,
            control(parent, ZOOM_IN, w!("BUTTON"), w!("+"), 0, 0)?,
        ];
        let bookmark = control(parent, TOGGLE_BOOKMARK, w!("BUTTON"), w!("Bookmark"), 0, 0)?;
        let bookmarks = control(
            parent,
            BOOKMARKS,
            w!("COMBOBOX"),
            w!(""),
            CBS_DROPDOWNLIST as u32,
            0,
        )?;
        let history = control(
            parent,
            HISTORY,
            w!("COMBOBOX"),
            w!(""),
            CBS_DROPDOWNLIST as u32,
            0,
        )?;
        let clear_history = control(
            parent,
            CLEAR_HISTORY,
            w!("BUTTON"),
            w!("Clear history"),
            0,
            0,
        )?;
        let workspace = control(
            parent,
            WORKSPACE,
            w!("COMBOBOX"),
            w!(""),
            CBS_DROPDOWNLIST as u32,
            0,
        )?;
        for label in crate::workspace::WORKSPACES {
            let text = wide(label);
            unsafe { SendMessageW(workspace, CB_ADDSTRING, 0, text.as_ptr() as LPARAM) };
        }
        unsafe { SendMessageW(workspace, CB_SETCURSEL, 0, 0) };
        let move_workspace = control(parent, MOVE_WORKSPACE, w!("BUTTON"), w!("Move tab"), 0, 0)?;
        let pin_tab = control(parent, PIN_TAB, w!("BUTTON"), w!("Pin"), 0, 0)?;
        let duplicate_tab = control(parent, DUPLICATE_TAB, w!("BUTTON"), w!("Duplicate"), 0, 0)?;
        let record_history = control(
            parent,
            RECORD_HISTORY,
            w!("BUTTON"),
            w!("History: on"),
            0,
            0,
        )?;
        let console_button = control(parent, CONSOLE, w!("BUTTON"), w!("Console"), 0, 0)?;
        let console_text = control(
            parent,
            CONSOLE_TEXT,
            w!("EDIT"),
            w!(""),
            ES_MULTILINE as u32 | ES_READONLY as u32 | ES_AUTOVSCROLL as u32 | WS_VSCROLL,
            WS_EX_CLIENTEDGE,
        )?;
        let split_button = control(parent, SPLIT_TOGGLE, w!("BUTTON"), w!("Split"), 0, 0)?;
        let split_address = control(
            parent,
            SPLIT_ADDRESS,
            w!("EDIT"),
            w!("about:blank"),
            ES_AUTOHSCROLL as u32,
            WS_EX_CLIENTEDGE,
        )?;
        let split_go = control(parent, SPLIT_GO, w!("BUTTON"), w!("Split: Go"), 0, 0)?;
        unsafe {
            ShowWindow(console_text, SW_HIDE);
            ShowWindow(split_address, SW_HIDE);
            ShowWindow(split_go, SW_HIDE);
        };
        let settings = control(parent, SETTINGS, w!("BUTTON"), w!("Settings"), 0, 0)?;
        let settings_buttons = [
            control(parent, CLEAR_CACHE, w!("BUTTON"), w!("Clear cache"), 0, 0)?,
            control(
                parent,
                CLEAR_SITE_DATA,
                w!("BUTTON"),
                w!("Clear cookies/storage"),
                0,
                0,
            )?,
            control(
                parent,
                TEMPORARY_WINDOW,
                w!("BUTTON"),
                w!("Temporary window"),
                0,
                0,
            )?,
            control(parent, NETWORK_LOG, w!("BUTTON"), w!("Requests: off"), 0, 0)?,
            control(parent, DOM_OUTLINE, w!("BUTTON"), w!("DOM outline"), 0, 0)?,
        ];
        let split_controls = [
            control(parent, SPLIT_NARROWER, w!("BUTTON"), w!("Left -"), 0, 0)?,
            control(parent, SPLIT_WIDER, w!("BUTTON"), w!("Left +"), 0, 0)?,
            control(
                parent,
                SPLIT_COPY_TAB,
                w!("BUTTON"),
                w!("Copy to split"),
                0,
                0,
            )?,
            control(parent, SPLIT_SWAP, w!("BUTTON"), w!("Swap sides"), 0, 0)?,
        ];
        for window in settings_buttons.into_iter().chain(split_controls) {
            unsafe { ShowWindow(window, SW_HIDE) };
        }
        // SS_NOTIFY makes the static gutter participate in mouse hit testing.
        let divider = control(
            parent,
            DIVIDER,
            w!("STATIC"),
            w!(""),
            0x0100,
            WS_EX_CLIENTEDGE,
        )?;
        unsafe {
            ShowWindow(divider, SW_HIDE);
        }
        // Begin with a compact everyday chrome; tools remain one click away.
        for window in [bookmark, bookmarks, history, clear_history, workspace,
            move_workspace, pin_tab, duplicate_tab, record_history, console_button] {
            unsafe { ShowWindow(window, SW_HIDE) };
        }
        let parent_subclass = Subclass::install(parent, proxy.clone())?;
        let mut control_subclasses = Vec::new();
        for window in std::iter::once(address)
            .chain(std::iter::once(views))
            .chain([
                bookmark,
                bookmarks,
                history,
                clear_history,
                workspace,
                move_workspace,
                pin_tab,
                duplicate_tab,
                record_history,
                console_button,
                console_text,
                split_button,
                split_address,
                split_go,
                settings,
            ])
            .chain([search, tools, origin])
            .chain(zoom)
            .chain(settings_buttons)
            .chain(split_controls)
            .chain([divider])
            .chain(buttons.iter().map(|(window, _)| *window))
        {
            control_subclasses.push(Subclass::install(window, proxy.clone())?);
        }
        let icons = [
            (buttons[0].0, crate::native_icons::BACK),
            (buttons[1].0, crate::native_icons::FORWARD),
            (buttons[2].0, crate::native_icons::RELOAD),
            (buttons[3].0, crate::native_icons::CLOSE),
            (buttons[5].0, crate::native_icons::PLUS),
            (buttons[6].0, crate::native_icons::CLOSE),
            (search, crate::native_icons::SEARCH),
        ].into_iter().filter_map(|(button, alpha)| crate::native_icons::ButtonImage::attach(button, alpha)).collect();
        Ok(Self {
            _icons: icons,
            _parent_subclass: parent_subclass,
            _control_subclasses: control_subclasses,
            buttons,
            address,
            views,
            status,
            search,
            zoom,
            origin,
            tools,
            tools_visible: false,
            bookmark,
            bookmarks,
            history,
            clear_history,
            workspace,
            move_workspace,
            pin_tab,
            duplicate_tab,
            record_history,
            console_button,
            console_text,
            console_visible: false,
            split_button,
            split_address,
            split_go,
            split_visible: false,
            settings_visible: false,
            settings,
            settings_buttons,
            split_controls,
            divider,
            parent,
            proxy,
            strip: BTreeMap::new(),
        })
    }

    pub fn layout(&self, width: i32, scale: f64) -> i32 {
        let scaled = |v| (f64::from(v) * scale).round() as i32;
        let gap = scaled(4);
        let edge = scaled(5);
        let row_height = scaled(28);
        // Keep tab commands on their own row. At the minimum supported
        // width, neither the tab picker nor the address field overlaps buttons.
        let mut right = width - edge;
        for (button, logical_width) in self.buttons[5..].iter().rev() {
            right -= scaled(*logical_width);
            move_window(*button, right, edge, scaled(*logical_width), row_height);
            right -= gap;
        }
        right -= scaled(80);
        move_window(self.settings, right, edge, scaled(80), row_height);
        right -= gap;
        right -= scaled(86);
        move_window(self.split_button, right, edge, scaled(86), row_height);
        right -= gap;
        right -= scaled(78);
        move_window(self.tools, right, edge, scaled(78), row_height);
        right -= gap;
        move_window(self.views, edge, edge, (right - edge).max(1), scaled(220));
        let mut x = edge;
        for (button, logical_width) in &self.buttons[..5] {
            move_window(*button, x, scaled(37), scaled(*logical_width), row_height);
            x += scaled(*logical_width) + gap;
        }
        move_window(self.search, x, scaled(37), scaled(100), row_height);
        x += scaled(100) + gap;
        move_window(
            self.address,
            x,
            scaled(37),
            (width - x - edge).max(1),
            row_height,
        );

        if self.tools_visible {
            let bookmark_width = scaled(105);
            let clear_width = scaled(110);
            let available = (width - 2 * edge - bookmark_width - clear_width - 3 * gap).max(2);
            let first = available / 2;
            let y = scaled(69);
            move_window(self.bookmark, edge, y, bookmark_width, row_height);
            let bx = edge + bookmark_width + gap;
            move_window(self.bookmarks, bx, y, first, scaled(220));
            let hx = bx + first + gap;
            move_window(self.history, hx, y, available - first, scaled(220));
            move_window(
                self.clear_history,
                width - edge - clear_width,
                y,
                clear_width,
                row_height,
            );
            let mut x = edge;
            for (window, logical_width) in [
                (self.workspace, 125),
                (self.move_workspace, 95),
                (self.pin_tab, 60),
                (self.duplicate_tab, 86),
                (self.record_history, 105),
                (self.console_button, 80),
            ] {
                let h = if window == self.workspace {
                    scaled(220)
                } else {
                    row_height
                };
                move_window(window, x, scaled(101), scaled(logical_width), h);
                x += scaled(logical_width) + gap;
            }
        }
        let status_top = if self.tools_visible { 165 } else { 101 };
        let mut right = width - edge;
        for (window, logical_width) in self.zoom.iter().zip([38, 65, 38]).rev() {
            right -= scaled(logical_width);
            move_window(*window, right, scaled(status_top - 2), scaled(logical_width), scaled(24));
            right -= gap;
        }
        let status_width = ((right - edge) / 2).max(1);
        move_window(self.status, edge, scaled(status_top), status_width, scaled(19));
        let origin_x = edge + status_width + gap;
        move_window(self.origin, origin_x, scaled(status_top - 2),
            (right - origin_x).max(1), scaled(24));
        let mut top = status_top + 24;
        if self.settings_visible {
            let available = (width - 2 * edge - 4 * gap).max(5);
            let unit = available / 5;
            for (i, window) in self.settings_buttons.iter().enumerate() {
                move_window(
                    *window,
                    edge + i as i32 * (unit + gap),
                    scaled(top),
                    unit,
                    row_height,
                );
            }
            top += 32;
        }
        if self.split_visible {
            let mut right = width - edge;
            for (window, logical) in [
                (self.split_controls[3], 82),
                (self.split_controls[2], 100),
                (self.split_controls[1], 66),
                (self.split_controls[0], 66),
                (self.split_go, 85),
            ] {
                right -= scaled(logical);
                move_window(window, right, scaled(top), scaled(logical), row_height);
                right -= gap;
            }
            move_window(
                self.split_address,
                edge,
                scaled(top),
                (right - edge).max(1),
                row_height,
            );
            top += 32;
        }
        if self.console_visible {
            move_window(
                self.console_text,
                edge,
                scaled(top),
                (width - 2 * edge).max(1),
                scaled(100),
            );
            top += 105;
        }
        scaled(top)
    }

    pub fn toggle_tools(&mut self) {
        self.tools_visible = !self.tools_visible;
        set_text(self.tools, if self.tools_visible { "Hide tools" } else { "Tools" });
        for window in [self.bookmark, self.bookmarks, self.history, self.clear_history,
            self.workspace, self.move_workspace, self.pin_tab, self.duplicate_tab,
            self.record_history, self.console_button] {
            unsafe { ShowWindow(window, if self.tools_visible { SW_SHOWNA } else { SW_HIDE }) };
        }
    }

    pub fn set_origin(&self, url: Option<&urn_engine::Url>) {
        set_text(self.origin, &format!("Origin: {}", crate::browser_model::committed_origin(url)));
    }

    pub fn toggle_settings(&mut self) {
        self.settings_visible = !self.settings_visible;
        set_text(
            self.settings,
            if self.settings_visible {
                "Hide settings"
            } else {
                "Settings"
            },
        );
        for window in self.settings_buttons {
            unsafe {
                ShowWindow(
                    window,
                    if self.settings_visible {
                        SW_SHOWNA
                    } else {
                        SW_HIDE
                    },
                )
            };
        }
    }

    pub fn set_network_recording(&self, enabled: bool) {
        set_text(
            self.settings_buttons[3],
            if enabled {
                "Requests: on"
            } else {
                "Requests: off"
            },
        );
    }

    pub fn place_divider(&self, x: i32, y: i32, width: i32, height: i32) {
        move_window(self.divider, x, y, width.max(1), height.max(1));
    }

    pub fn set_split_visible(&mut self, visible: bool) {
        unsafe {
            if !visible && GetCapture() == self.divider {
                ReleaseCapture();
            }
            ShowWindow(self.divider, if visible { SW_SHOWNA } else { SW_HIDE });
        }
        self.split_visible = visible;
        for window in self.split_controls {
            unsafe { ShowWindow(window, if visible { SW_SHOWNA } else { SW_HIDE }) };
        }
        set_text(
            self.split_button,
            if visible { "Close split" } else { "Split" },
        );
        unsafe {
            ShowWindow(
                self.split_address,
                if visible { SW_SHOWNA } else { SW_HIDE },
            );
            ShowWindow(self.split_go, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }

    pub fn split_address(&self) -> String {
        let mut buffer = vec![0; 16_385];
        let len =
            unsafe { GetWindowTextW(self.split_address, buffer.as_mut_ptr(), buffer.len() as i32) };
        String::from_utf16_lossy(&buffer[..len.max(0) as usize])
    }

    pub fn set_split_address(&self, address: &str) {
        set_text(self.split_address, address);
    }
    pub fn split_address_has_focus(&self) -> bool {
        unsafe { GetFocus() == self.split_address }
    }

    pub fn set_console_visible(&mut self, visible: bool) {
        self.console_visible = visible;
        set_text(
            self.console_button,
            if visible { "Hide logs" } else { "Console" },
        );
        unsafe { ShowWindow(self.console_text, if visible { SW_SHOWNA } else { SW_HIDE }) };
    }

    pub fn set_console_text(&self, text: &str) {
        set_text(self.console_text, text);
    }

    pub fn add_tab_button(&mut self, command: u16) -> io::Result<()> {
        if self.strip.contains_key(&command) {
            return Err(io::Error::other("Duplicate tab command"));
        }
        let window = control(self.parent, command, w!("BUTTON"), w!("New tab"), 0, 0)?;
        unsafe { ShowWindow(window, SW_HIDE) };
        match Subclass::install(window, self.proxy.clone()) {
            Ok(subclass) => {
                self.strip.insert(command, (window, subclass));
                Ok(())
            }
            Err(error) => {
                unsafe { DestroyWindow(window) };
                Err(error)
            }
        }
    }

    pub fn remove_tab_button(&mut self, command: u16) {
        if let Some((window, subclass)) = self.strip.remove(&command) {
            drop(subclass);
            unsafe { DestroyWindow(window) };
        }
    }

    pub fn strip_layout(&self, width: i32, scale: f64, tabs: &[(u16, String)]) {
        let scaled = |v| (f64::from(v) * scale).round() as i32;
        for (id, (window, _)) in &self.strip {
            if !tabs.iter().any(|(candidate, _)| candidate == id) {
                unsafe { ShowWindow(*window, SW_HIDE) };
            }
        }
        let edge = scaled(5);
        let gap = scaled(4);
        let count = tabs.len().max(1) as i32;
        let item_width = ((width - 2 * edge - gap * (count - 1)) / count)
            .max(1)
            .min(scaled(220));
        for (index, (id, label)) in tabs.iter().enumerate() {
            if let Some((window, _)) = self.strip.get(id) {
                set_text(*window, label);
                move_window(
                    *window,
                    edge + index as i32 * (item_width + gap),
                    scaled(if self.tools_visible { 133 } else { 69 }),
                    item_width,
                    scaled(28),
                );
                unsafe { ShowWindow(*window, SW_SHOWNA) };
            }
        }
    }

    pub fn workspace_selection(&self) -> Option<usize> {
        usize::try_from(unsafe { SendMessageW(self.workspace, CB_GETCURSEL, 0, 0) })
            .ok()
            .filter(|index| *index < crate::workspace::WORKSPACES.len())
    }

    pub fn workspace_state(&self, workspace: usize, pinned: bool, record_history: bool) {
        unsafe { SendMessageW(self.workspace, CB_SETCURSEL, workspace, 0) };
        set_text(self.pin_tab, if pinned { "Unpin" } else { "Pin" });
        set_text(
            self.record_history,
            if record_history {
                "History: on"
            } else {
                "History: off"
            },
        );
    }

    pub fn set_bookmarked(&self, bookmarked: bool) {
        set_text(
            self.bookmark,
            if bookmarked { "Unbookmark" } else { "Bookmark" },
        );
    }

    pub fn set_library_lists(
        &self,
        bookmarks: &[crate::library::Entry],
        history: &[crate::library::Entry],
    ) {
        fill_library_combo(self.bookmarks, "Bookmarks", bookmarks);
        fill_library_combo(self.history, "Recent pages", history);
    }

    pub fn library_selection(&self, command: u16) -> Option<usize> {
        let window = match command {
            BOOKMARKS => self.bookmarks,
            HISTORY => self.history,
            _ => return None,
        };
        // The first item is a placeholder. Reset selection after use.
        let selected = unsafe { SendMessageW(window, CB_GETCURSEL, 0, 0) };
        unsafe { SendMessageW(window, CB_SETCURSEL, 0, 0) };
        usize::try_from(selected).ok()?.checked_sub(1)
    }

    pub fn address(&self) -> String {
        let mut buffer = vec![0; 16_385];
        // SAFETY: Writable buffer remains live and capacity matches the explicit Win32 limit.
        let len = unsafe { GetWindowTextW(self.address, buffer.as_mut_ptr(), buffer.len() as i32) };
        String::from_utf16_lossy(&buffer[..len.max(0) as usize])
    }

    pub fn address_has_focus(&self) -> bool {
        // SAFETY: The edit control belongs to this UI thread.
        unsafe { GetFocus() == self.address }
    }

    pub fn focus_address(&self) {
        // SAFETY: The edit control remains live on this UI thread.
        unsafe {
            SetFocus(self.address);
            SendMessageW(self.address, EM_SETSEL, 0, -1);
        }
    }

    pub fn set_history(&self, back: bool, forward: bool) {
        // SAFETY: Both controls belong to the live toolbar.
        unsafe {
            EnableWindow(self.buttons[0].0, i32::from(back));
            EnableWindow(self.buttons[1].0, i32::from(forward));
        }
    }

    pub fn focus_search(&self) {
        self.set_address("? ");
        // Keep the explicit search prefix and place the caret after it.
        unsafe {
            SetFocus(self.address);
            SendMessageW(self.address, EM_SETSEL, 2, 2);
        }
    }

    pub fn set_zoom(&self, zoom: crate::zoom::Zoom, available: bool) {
        set_text(self.zoom[1], &format!("{}%", zoom.percent()));
        // SAFETY: all controls belong to the live toolbar.
        unsafe {
            EnableWindow(self.zoom[0], i32::from(available && zoom.can_decrease()));
            EnableWindow(self.zoom[1], i32::from(available));
            EnableWindow(self.zoom[2], i32::from(available && zoom.can_increase()));
        }
    }

    pub fn set_address(&self, address: &str) {
        set_text(self.address, address);
    }

    pub fn status(&self, status: &str) {
        set_text(self.status, status);
    }

    pub fn enable_stop(&self, enabled: bool) {
        // SAFETY: The toolbar's Stop button is a live child on this thread.
        unsafe { EnableWindow(self.buttons[3].0, i32::from(enabled)) };
    }

    pub fn add_view(&self) {
        let label = wide("New tab");
        // SAFETY: Pointer remains valid through the synchronous native message.
        unsafe { SendMessageW(self.views, CB_ADDSTRING, 0, label.as_ptr() as LPARAM) };
    }

    pub fn set_view_label(&self, index: usize, text: &str) {
        let label = wide(text);
        let selected = self.selected_view();
        // SAFETY: The combo box owns the copied string; the pointer remains live.
        unsafe {
            SendMessageW(self.views, CB_DELETESTRING, index, 0);
            SendMessageW(self.views, CB_INSERTSTRING, index, label.as_ptr() as LPARAM);
            if let Some(selected) = selected {
                SendMessageW(self.views, CB_SETCURSEL, selected, 0);
            }
        }
    }

    pub fn remove_view(&self, index: usize) {
        // SAFETY: The combo box is a live child on this thread.
        unsafe { SendMessageW(self.views, CB_DELETESTRING, index, 0) };
    }

    pub fn select_view(&self, index: usize) {
        // SAFETY: The combo box is a live child on this thread.
        unsafe { SendMessageW(self.views, CB_SETCURSEL, index, 0) };
    }

    pub fn selected_view(&self) -> Option<usize> {
        // SAFETY: The combo box is a live child on this thread.
        let index = unsafe { SendMessageW(self.views, CB_GETCURSEL, 0, 0) };
        usize::try_from(index).ok()
    }
}

fn fill_library_combo(window: HWND, title: &str, entries: &[crate::library::Entry]) {
    // The combo owns the copied text. All pointers are valid for synchronous messages.
    unsafe {
        SendMessageW(window, CB_RESETCONTENT, 0, 0);
        let header = wide(&format!("{title} ({})", entries.len()));
        SendMessageW(window, CB_ADDSTRING, 0, header.as_ptr() as LPARAM);
        for entry in entries {
            let label = wide(&entry.label());
            SendMessageW(window, CB_ADDSTRING, 0, label.as_ptr() as LPARAM);
        }
        SendMessageW(window, CB_SETCURSEL, 0, 0);
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn set_text(window: HWND, text: &str) {
    let text = wide(text);
    // SAFETY: The string is terminated and the window has a live parent.
    unsafe { SetWindowTextW(window, text.as_ptr()) };
}

fn control(
    parent: HWND,
    id: u16,
    class: PCWSTR,
    title: PCWSTR,
    style: u32,
    ex_style: u32,
) -> io::Result<HWND> {
    // SAFETY: The parent is live and the class and title are static UTF-16 strings.
    let window = unsafe {
        CreateWindowExW(
            ex_style,
            class,
            title,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
            0,
            0,
            1,
            1,
            parent,
            usize::from(id) as _,
            null_mut(),
            std::ptr::null(),
        )
    };
    if window.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(window)
    }
}
