#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(not(all(target_os = "windows", feature = "sandbox")))]
fn main() {
    let code = oxbow_browser::run(cef::args::Args::new, std::ptr::null_mut());
    std::process::exit(code);
}

#[cfg(all(target_os = "windows", feature = "sandbox"))]
fn main() {
    eprintln!("Start the packaged oxbow.exe: the sandbox needs CEF's bootstrap program.");
    std::process::exit(1);
}
