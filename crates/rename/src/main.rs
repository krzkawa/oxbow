//! Usage: oxbow-rename <engine folder>. Run it before packaging.

use std::{env, path::Path, process::ExitCode};

fn main() -> ExitCode {
    let Some(dir) = env::args_os().nth(1) else {
        eprintln!("usage: oxbow-rename <engine folder>");
        return ExitCode::FAILURE;
    };
    match oxbow_rename::rename_engine(Path::new(&dir)) {
        Ok(changed) => {
            println!(
                "{} texts and {} logos replaced",
                changed.texts, changed.logos
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("oxbow-rename: {e}");
            ExitCode::FAILURE
        }
    }
}
