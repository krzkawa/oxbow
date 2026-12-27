//! Child-process program for macOS, where each Chromium process type runs from
//! its own helper bundle.

use cef::{args::Args, *};

fn main() {
    let args = Args::new();

    #[cfg(all(target_os = "macos", feature = "sandbox"))]
    let _sandbox = {
        let mut sandbox = cef::sandbox::Sandbox::new();
        sandbox.initialize(args.as_main_args());
        sandbox
    };

    #[cfg(target_os = "macos")]
    let _engine = {
        let exe = std::env::current_exe().expect("own path");
        let loader = library_loader::LibraryLoader::new(&exe, true);
        assert!(
            loader.load(),
            "Chromium framework is missing from the app bundle"
        );
        loader
    };

    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let code = execute_process(
        Some(args.as_main_args()),
        None::<&mut App>,
        std::ptr::null_mut(),
    );
    std::process::exit(code);
}
