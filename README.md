# Oxbow on Servo

An experiment: a small browser on [Servo](https://servo.org), the browser engine written in Rust, that
runs Chrome extensions. It shares nothing with the other Oxbow branches, which use a different engine.

Servo has no extension support, so all of it is here: `src/` is the browser and the `chrome.*` API, and
`patches/` changes three Servo crates where the engine itself was in the way.

## Tried with real extensions

| Extension | Result |
| --- | --- |
| uBlock Origin 1.78 (Manifest V2) | Loads its full filter lists, blocks requests, hides ad boxes. Popup works. |
| uBlock Origin Lite (Manifest V3) | Loads its rulesets and blocks requests. Popup works. |
| Vimium | Link hints work. Its search over bookmarks and history does not. |
| Dark Reader | Popup works. Darkens some page loads and wrongly decides that others are dark already. |

## What does not work

- Extensions and pages share one JavaScript world. Their variables are kept apart, but a hostile page could
  interfere with an extension. Chrome keeps them fully separate. Don't use this for anything private.
- Installing from the Chrome Web Store. Add an unpacked folder, `.crx` or `.zip` on the Extensions page.
- Missing APIs: bookmarks, history, cookies, notifications, downloads, identity, userScripts, native messaging,
  devtools, side panel. The Extensions page lists what an extension asked for and did not get.
- Rules and listeners that read or change headers. Those rules are skipped.
- Whatever Servo itself cannot do yet. Many complex sites look or behave wrong.

## Build

    ./patch-servo.sh          # downloads the three Servo crates and applies patches/
    cargo run --release -- --load-extension=/path/to/extension https://example.org/

The first build compiles all of Servo. `cargo run -- --help` lists the options.
`tests/run.sh` runs two test extensions against a local page and compares their reports with `tests/expected.txt`.

## Changing the patches

Edit `patched/`, then compare with the released crate and save the difference over `patches/NAME.patch`.

## License

MPL-2.0, like Servo.
