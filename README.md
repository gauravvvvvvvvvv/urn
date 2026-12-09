<!-- URN engineering maintenance -->
# Urn

A Rust-native, open-source browser for privacy and power users.

Early development: this repository is an application scaffold, not yet a functioning browser.

## Repositories

- [urn](https://github.com/gauravvvvvvvvvv/urn): browser shell, UI, workspaces, profiles and distribution.
- [urn-engine](https://github.com/gauravvvvvvvvvv/urn-engine): rendering and embedding boundary, engine development and privacy integration.

## Direction

Native Rust application, without Electron or an OS webview shell. Evaluate Servo embedding on Windows and study Gecko for compatibility and migration opportunities. The engine backend has not yet been selected or integrated. Existing native dependencies such as SpiderMonkey are transitional; a fully Rust-only dependency graph remains a research goal.

## Development

```sh
cargo test --workspace
cargo run -p urn-browser
```

The initial executable prints scaffold status only. Engine code is pinned to a specific Git revision.

## License

MPL-2.0. Third-party code retains its original licenses and notices.
