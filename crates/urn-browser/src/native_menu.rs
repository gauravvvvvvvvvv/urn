// SPDX-License-Identifier: MPL-2.0
//! Adapt Servo servoshell's ContextMenuItem/selected-action flow to the
//! native Windows popup menu. The original action objects stay in the engine.
//! Source: servo/servo@4e136d8ef31b7c4748fbfac606ca463f3efd7537
//! ports/servoshell/desktop/dialog.rs.
use urn_engine::{ContextMenuPrompt, MenuEntry};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetClientRect, GetForegroundWindow, HMENU,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenu,
};

struct Popup(HMENU);
impl Drop for Popup {
    fn drop(&mut self) { unsafe { DestroyMenu(self.0); } }
}

fn native_label(label: &str) -> Vec<u16> {
    // Win32 interprets ampersands as mnemonic markers. Page-derived strings
    // are always displayed as text, never as accelerators or menu commands.
    label.replace('&', "&&").encode_utf16().chain(Some(0)).collect()
}

pub fn choose(owner: HWND, surface: HWND, prompt: &ContextMenuPrompt) -> Option<usize> {
    if unsafe { GetForegroundWindow() } != owner || prompt.entries.len() > 128 {
        return None;
    }
    let handle = unsafe { CreatePopupMenu() };
    if handle == 0 as _ { return None; }
    let popup = Popup(handle);
    for (index, item) in prompt.entries.iter().enumerate() {
        let appended = match item {
            MenuEntry::Separator => unsafe { AppendMenuW(popup.0, MF_SEPARATOR, 0, std::ptr::null()) },
            MenuEntry::Item { label, enabled } => {
                let label = native_label(label);
                let flags = MF_STRING | if *enabled { 0 } else { MF_GRAYED };
                unsafe { AppendMenuW(popup.0, flags, index + 1, label.as_ptr()) }
            }
        };
        if appended == 0 { return None; }
    }
    let mut bounds = RECT::default();
    if unsafe { GetClientRect(surface, &mut bounds) } == 0 ||
        bounds.right <= bounds.left || bounds.bottom <= bounds.top { return None; }
    // Servo reports physical viewport coordinates. Clamp to the originating
    // surface and translate through its own HWND, not another tab's window.
    let mut point = POINT {
        x: prompt.x.clamp(bounds.left, bounds.right - 1),
        y: prompt.y.clamp(bounds.top, bounds.bottom - 1),
    };
    if unsafe { ClientToScreen(surface, &mut point) } == 0 { return None; }
    // TPM_RETURNCMD gives the chosen ID directly; no WM_COMMAND dispatch into
    // URN's toolbar and no accidental collision with browser command IDs.
    let chosen = unsafe { TrackPopupMenu(popup.0, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
        point.x, point.y, 0, owner, std::ptr::null()) };
    let index = usize::try_from(chosen).ok()?.checked_sub(1)?;
    match prompt.entries.get(index) {
        Some(MenuEntry::Item { enabled: true, .. }) => Some(index),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_keep_literal_ampersands_and_unicode() {
        let label = native_label("Copy A&B ✓");
        assert_eq!(String::from_utf16(&label[..label.len()-1]).unwrap(), "Copy A&&B ✓");
        assert_eq!(label.last(), Some(&0));
    }
}
