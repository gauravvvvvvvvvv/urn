# Browser source provenance and third-party notices

The native window, controls and input translation in `crates/urn-browser/src/{main,windows,toolbar,browser_model}.rs` are adapted from the URN Engine MPL-2.0 reference host at [1b05ebf](https://github.com/gauravvvvvvvvvv/urn-engine/tree/1b05ebf40cb6e9b26a41c01218734ee962194f6a/apps/urn-engine-demo). The reference host in turn follows the [pinned Servo desktop GUI](https://github.com/servo/servo/blob/4e136d8ef31b7c4748fbfac606ca463f3efd7537/ports/servoshell/desktop/gui.rs). The browser uses the same Rust embedding interface, winit, keyboard-types, raw-window-handle, windows-sys, and rust-url (through the engine).

The renderer is Servo 0.8.0, with its existing Stylo, WebRender, SpiderMonkey, ANGLE and FreeType dependencies. Network filtering uses Brave adblock-rust 0.13.6 when the user supplies a local filter list. IPC adaptations are based on ipc-channel 0.23.1 (MIT OR Apache-2.0). See the engine's [third-party inventory](https://github.com/gauravvvvvvvvvv/urn-engine/blob/1b05ebf40cb6e9b26a41c01218734ee962194f6a/THIRD_PARTY_NOTICES.md). Preserve license files and source availability as applicable.

No proprietary browser code, proprietary DRM, or filter list is included. The local development preview does not yet have the complete transitive license and codec inventory required for release distribution. The local preview staging script records the dependency lock and includes the pinned IPC license texts, but does not certify redistribution readiness.

## Firefox navigation artwork

The original SVG files in `crates/urn-browser/assets/firefox/` are copied from Mozilla gecko-dev at [5836a062726f715fda621338a17b51aff30d0a8c](https://github.com/mozilla/gecko-dev/tree/5836a062726f715fda621338a17b51aff30d0a8c), under MPL-2.0. Original license headers are preserved; provenance.json records original paths and Git blob hashes. The .alpha files are 16-by-16 alpha rasterizations of the paths, rendered with CairoSVG; native buttons use the system button text color. No Firefox logos or branding are used.

## Native page context menu

The browser's page menu uses Servo's existing context-menu item model and original action objects, following the MPL-2.0 reference shell [dialog implementation](https://github.com/servo/servo/blob/4e136d8ef31b7c4748fbfac606ca463f3efd7537/ports/servoshell/desktop/dialog.rs). URN adapts presentation to Win32 native menus without implementing alternate page actions or JavaScript injection. Windows runtime verification is required.
