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
- `crates/rename`: puts Oxbow's name and logo into Chromium's own texts and
  pictures, in every language. Credits to the Chromium project stay.

## Build

```sh
cargo install cef --version 158.1.1 --locked --bin bundle-cef-app
export CEF_PATH=$PWD/.cef                # where the engine is downloaded to
cargo run -p oxbow-rename -- "$CEF_PATH"
bundle-cef-app oxbow -o dist --release   # on macOS, leave out --release
```

The first build downloads Chromium (CEF). To type-check without it:

```sh
cargo clippy -p oxbow --no-default-features --features check-only,download
cargo test -p oxbow-shields -p oxbow-rename
```

## Platforms

| | x64 | arm64 |
|-|-|-|
| Windows, macOS, Linux | built and checked | built and checked |
| Android | in progress | in progress |

CEF has no Android version. Android needs its own build of Chromium's source
with the experimental desktop-Android extension support; `oxbow-shields`
already type-checks for both Android targets.

## Check a build

`node tests/smoke.mjs <path to oxbow>` starts the browser and tests an
extension, Shields, the Shields panel and the new tab page. It needs Node 22.

## Extensions

Manifest V3 extensions work. Manifest V2 is switched off inside the ready-made
Chromium engine, with no setting to turn it back on. The code is still there,
so `engine/enable-manifest-v2.patch` re-enables it in an engine you build
yourself with `engine/build.sh`. That has not been run yet. It needs 100 GB or
more of disk, once per system and chip, and again for every Chromium update.
After that:

```sh
CEF_PATH=<your engine> OXBOW_TEST_ENGINE=1 node tests/smoke.mjs <path to oxbow>
```

The Chrome Web Store no longer offers Manifest V2 extensions, so they have to
be installed from files. A later Chromium may delete the remaining code.

## Shields button

The Shields button is a small extension that ships inside the browser, because
the ready-made engine has no way to add a button of our own to the toolbar.
Oxbow's own engine is meant to replace it with a built-in button.

## Settings

`OXBOW_PROFILE` sets the profile folder. `--url=` sets the first page.
