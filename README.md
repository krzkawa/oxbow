# Oxbow

A desktop browser written in Rust on the Chromium engine, inspired by Brave.
It is an independent project with its own name and code, not a Brave product.

- `crates/shields`: blocks ads and trackers, strips tracking parameters, hides
  ad placeholders, remembers sites where it is off. Uses Brave's open-source
  [adblock](https://github.com/brave/adblock-rust) crate (MPL-2.0).
- `crates/browser`: the application. Chromium runs through
  [CEF](https://github.com/chromiumembedded/cef) and
  [cef-rs](https://github.com/tauri-apps/cef-rs), using Chromium's own window,
  tabs and extension system. Right-click a page to turn Shields on or off.

## Build

```sh
cargo install cef --version 158.1.1 --locked --bin bundle-cef-app
bundle-cef-app oxbow -o dist --release   # on macOS, leave out --release
```

The first build downloads Chromium (CEF). To type-check without it:

```sh
cargo clippy -p oxbow --no-default-features --features check-only,download
cargo test -p oxbow-shields
```

## Platforms

| | x64 | arm64 |
|-|-|-|
| Windows, macOS, Linux | targeted | targeted |
| Android | not started | not started |

CEF has no Android version. Android needs its own build of Chromium's source
with the experimental desktop-Android extension support; `oxbow-shields`
already type-checks for both Android targets.

## Limits

- Extensions must be ones current Chromium accepts, so Manifest V3.
- `OXBOW_PROFILE` sets the profile folder. `--url=` sets the first page.
