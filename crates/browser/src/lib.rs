//! The Oxbow desktop browser: Chromium's own window, tabs, extensions and
//! settings, driven from Rust, with Shields deciding what pages may load.

mod app;
mod client;
#[cfg(target_os = "macos")]
mod mac;
mod requests;
mod toolbar;
mod ui;

use std::{path::PathBuf, sync::Arc};

use cef::*;
use oxbow_shields::Shields;

/// Loads Chromium's library. Keep the result alive until the process ends.
#[cfg(target_os = "macos")]
fn load_engine() -> library_loader::LibraryLoader {
    let exe = std::env::current_exe().expect("own path");
    let loader = library_loader::LibraryLoader::new(&exe, false);
    assert!(
        loader.load(),
        "Chromium framework is missing from the app bundle"
    );
    mac::create_application();
    loader
}

/// Elsewhere the system loader has already done it.
#[cfg(not(target_os = "macos"))]
fn load_engine() -> impl Sized {}

/// Runs whichever Chromium process this is and returns its exit code.
///
/// `args` is called once the engine is loaded, because building arguments
/// already calls into it. `sandbox` comes from the Windows bootstrap program
/// and is null elsewhere.
pub fn run(args: impl FnOnce() -> args::Args, sandbox: *mut u8) -> i32 {
    let _engine = load_engine();
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    let args = args();
    let main_args = args.as_main_args();
    let code = execute_process(Some(main_args), None::<&mut App>, sandbox);
    if code >= 0 {
        return code; // a renderer, GPU or utility process, now finished
    }

    let profile = profile_dir();
    let shields = Arc::new(Shields::open(profile.join("Shields")));
    let default_profile = profile.join("Default");
    if let Err(e) = ui::write_first_preferences(&default_profile) {
        eprintln!("oxbow: starting settings not written: {e}");
    }
    let has_button = toolbar::connect(&shields);
    let ui_dir = ui::install(&profile, has_button)
        .expect("profile folder is writable")
        .to_string_lossy()
        .into_owned();
    let mut app = app::OxbowApp::new(shields.clone(), ui_dir);
    let settings = Settings {
        no_sandbox: i32::from(!cfg!(feature = "sandbox")),
        root_cache_path: CefString::from(profile.to_string_lossy().as_ref()),
        cache_path: CefString::from(default_profile.to_string_lossy().as_ref()),
        ..Default::default()
    };
    if initialize(Some(main_args), Some(&settings), Some(&mut app), sandbox) != 1 {
        // Also the normal path when another copy is running: it opens the window.
        return get_exit_code();
    }

    #[cfg(feature = "download")]
    refresh_lists(shields.clone());

    run_message_loop();
    if let Err(e) = shields.save() {
        eprintln!("oxbow: Shields total not saved: {e}");
    }
    shutdown();
    0
}

#[cfg(feature = "download")]
fn refresh_lists(shields: Arc<Shields>) {
    std::thread::spawn(
        move || match oxbow_shields::update::refresh(shields.dir()) {
            Ok(true) => shields.reload_lists(),
            Ok(false) => {}
            Err(e) => eprintln!("oxbow: filter lists not updated: {e}"),
        },
    );
}

/// `OXBOW_PROFILE` overrides the location, for tests and portable installs.
fn profile_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("OXBOW_PROFILE") {
        return std::path::absolute(PathBuf::from(dir)).expect("valid OXBOW_PROFILE");
    }
    directories::ProjectDirs::from("", "", "Oxbow")
        .expect("home folder")
        .data_local_dir()
        .to_owned()
}

/// Entry point that CEF's `bootstrap.exe` calls on Windows.
#[cfg(all(target_os = "windows", feature = "sandbox"))]
#[unsafe(no_mangle)]
unsafe extern "C" fn RunWinMain(
    instance: sys::HINSTANCE,
    _command_line: *const u8,
    _show: i32,
    sandbox_info: *mut u8,
) -> i32 {
    run(|| args::Args::from(MainArgs { instance }), sandbox_info)
}
