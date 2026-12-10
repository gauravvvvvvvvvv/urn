// SPDX-License-Identifier: MPL-2.0
// Adapted from Hermes Browser / Talaria, Copyright Kayk Caputo and contributors.
mod address;
mod browser;
mod controller;
mod input;
mod page_icon;
mod tab;
mod web_view;

pub use address::{AddressResolutionError, NavigationTarget, classify_address, resolve_address};
pub use browser::{
    BrowserCommand, BrowserEvent, BrowserState, LoadState, PointerButton, PointerButtonAction,
    ZoomAction,
};
pub use controller::BrowserController;
pub use input::{
    CompositionState, ImeInput, KeyLocation, KeyState, KeyboardInput, KeyboardModifiers,
};
pub use page_icon::PageIcon;
pub use tab::{Tab, TabCommand, TabEvent, TabId};
pub use web_view::{WebView, dispatch_command};
