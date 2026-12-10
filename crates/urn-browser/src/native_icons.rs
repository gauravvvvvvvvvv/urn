// SPDX-License-Identifier: MPL-2.0
//! Pinned Firefox artwork on native themed buttons, preserving text captions.
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{COLOR_BTNTEXT, GetSysColor};
use windows_sys::Win32::UI::Controls::{
    BCM_SETIMAGELIST, BUTTON_IMAGELIST, BUTTON_IMAGELIST_ALIGN_LEFT, HIMAGELIST,
    ILC_COLOR32, ILC_MASK, ImageList_Create, ImageList_Destroy, ImageList_ReplaceIcon,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, DestroyIcon, IsWindow, SendMessageW,
};
pub const BACK: &str = include_str!("../assets/firefox/back.alpha");
pub const FORWARD: &str = include_str!("../assets/firefox/forward.alpha");
pub const RELOAD: &str = include_str!("../assets/firefox/reload.alpha");
pub const CLOSE: &str = include_str!("../assets/firefox/close.alpha");
pub const SEARCH: &str = include_str!("../assets/firefox/search-glass.alpha");
pub const PLUS: &str = include_str!("../assets/firefox/plus.alpha");

fn decode(source: &str) -> Option<[u8; 256]> {
    let digits: String = source.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if digits.len() != 512 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut alpha = [0; 256];
    for (i, value) in alpha.iter_mut().enumerate() {
        *value = u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(alpha)
}

// DWORD-aligned bottom-up 32-bit RT_ICON DIB with explicit AND mask.
fn resource(alpha: &[u8; 256], color: u32) -> [u32; 282] {
    let mut words = [0u32; 282];
    words[0] = 40;
    words[1] = 16;
    words[2] = 32;
    words[3] = 1 | (32 << 16);
    words[5] = 1024;
    let (r, g, b) = (color & 255, (color >> 8) & 255, (color >> 16) & 255);
    for y in 0..16 {
        let mut mask = [0u8; 4];
        for x in 0..16 {
            let a = u32::from(alpha[(15 - y) * 16 + x]);
            if a == 0 { mask[x / 8] |= 0x80 >> (x % 8); }
            words[10 + y * 16 + x] = b | g << 8 | r << 16 | a << 24;
        }
        words[266 + y] = u32::from_le_bytes(mask);
    }
    words
}

pub struct ButtonImage { button: HWND, list: HIMAGELIST }

impl ButtonImage {
    pub fn attach(button: HWND, source: &str) -> Option<Self> {
        let alpha = decode(source)?;
        // SAFETY: local aligned resource; Win32 copies the pixels.
        let color = unsafe { GetSysColor(COLOR_BTNTEXT) };
        let data = resource(&alpha, color);
        let icon = unsafe { CreateIconFromResourceEx(data.as_ptr().cast(), 1128, 1, 0x00030000, 16, 16, 0) };
        if icon == 0 as _ { return None; }
        let list = unsafe { ImageList_Create(16, 16, ILC_COLOR32 | ILC_MASK, 1, 0) };
        if list == 0 as _ {
            unsafe { DestroyIcon(icon); }
            return None;
        }
        let added = unsafe { ImageList_ReplaceIcon(list, -1, icon) };
        unsafe { DestroyIcon(icon); }
        let image = BUTTON_IMAGELIST {
            himl: list,
            margin: RECT { left: 4, top: 0, right: 4, bottom: 0 },
            uAlign: BUTTON_IMAGELIST_ALIGN_LEFT,
        };
        // A caption-only button remains usable if themed controls are unavailable.
        if added < 0 || unsafe { SendMessageW(button, BCM_SETIMAGELIST, 0, &image as *const _ as isize) } == 0 {
            unsafe { ImageList_Destroy(list); }
            return None;
        }
        Some(Self { button, list })
    }
}

impl Drop for ButtonImage {
    fn drop(&mut self) {
        if unsafe { IsWindow(self.button) } != 0 {
            let image = BUTTON_IMAGELIST {
                himl: -1isize as _,
                margin: RECT { left: 0, top: 0, right: 0, bottom: 0 },
                uAlign: BUTTON_IMAGELIST_ALIGN_LEFT,
            };
            unsafe { SendMessageW(self.button, BCM_SETIMAGELIST, 0, &image as *const _ as isize); }
        }
        unsafe { ImageList_Destroy(self.list); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_masks_and_resource_layout() {
        for source in [BACK, FORWARD, RELOAD, CLOSE, SEARCH, PLUS] {
            let alpha = decode(source).unwrap();
            assert!(alpha.contains(&255) && alpha.contains(&0));
            let dib = resource(&alpha, 0x00332211);
            assert_eq!(dib[0..4], [40, 16, 32, 0x00200001]);
            for y in 0..16 {
                for x in 0..16 {
                    let a = alpha[(15-y)*16+x];
                    assert_eq!(dib[10+y*16+x] >> 24, u32::from(a));
                    let mask = dib[266+y].to_le_bytes();
                    assert_eq!(mask[x/8] & (0x80 >> (x%8)) != 0, a == 0);
                }
            }
        }
        assert!(decode("bad").is_none());
    }
}
