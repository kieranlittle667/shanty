//! `cargo xtask release` builds Shanty and packages it with `shipfitter`.

mod notices;
mod release;

use std::{env, process::ExitCode};

fn main() -> ExitCode {
    let mut arguments = env::args().skip(1);
    let task = arguments.next();
    let options: Vec<String> = arguments.collect();
    let result = match task.as_deref() {
        Some("release") => release::release(&options),
        _ => {
            println!("Tasks:");
            println!("    release [--installer]    Build and package Shanty for this system.");
            println!("                             --installer also makes a Windows installer, which");
            println!("                             downloads Inno Setup if it isn't installed.");
            Ok(())
        }
    };
    // Printed here, since returning it from main would show it in its debug form.
    if let Err(error) = result {
        eprintln!("Error: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
