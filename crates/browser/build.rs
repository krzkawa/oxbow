fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    // The package keeps Chromium's library next to the program.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo::rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    }
}
