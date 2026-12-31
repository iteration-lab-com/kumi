// Written once by `kumi desktop {{PLATFORM}}`; yours from here on.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod generated;

fn main() {
    if let Err(err) = generated::shell::run() {
        eprintln!("desktop error: {err}");
        std::process::exit(1);
    }
}
