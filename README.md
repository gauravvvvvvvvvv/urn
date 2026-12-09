# Urn

A Rust-native, open-source browser for privacy and power users.

Urn is in early development. It is not yet a functional web browser and is not suitable for daily browsing.

## Direction

- Native Rust browser application and interface; no Electron, Chromium or OS webview shell.
- Evaluate Servo as the rendering engine, with a pinned upstream revision after a working Windows embedding spike.
- Native request filtering and site-specific privacy policies; workspace and identity isolation.
- Windows first, with Linux and macOS planned.

Rust-native refers to Urn-owned code. Servo currently uses SpiderMonkey (C++) for JavaScript; a strictly Rust-only dependency graph is a separate research goal.

## Development

```sh
cargo test --workspace
cargo run -p urn-browser
```

The initial executable is a development scaffold, not a renderer. See [architecture](docs/architecture.md) for milestones and security gates.

## License

MPL-2.0 (see LICENSE). Third-party dependencies retain their respective licenses.
