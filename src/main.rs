#![cfg_attr(not(test), windows_subsystem = "windows")]
//! Soundpad: mezcla la voz con sonidos y los envía a un cable de audio virtual.

#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
fn main() {
    eprintln!("El soundpad solo funciona en Windows.");
}

#[cfg(windows)]
fn main() {
    if let Err(error) = windows::ui::run() {
        windows::system::show_error(&error);
    }
}
