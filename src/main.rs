//! Soundpad con una consola provisional; la ventana llega en el paso 3.

#[cfg(windows)]
mod console;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
fn main() {
    eprintln!("El soundpad solo funciona en Windows.");
}

/// Lo que despierta al programa. Entre eventos no hace nada.
#[cfg(windows)]
pub enum Event {
    Line(String),
    InputClosed,
    Hotkey(usize),
    /// Se desconectó el micrófono o el cable.
    DeviceLost,
    /// Cambió la salida por la que te escuchas.
    MonitorChanged,
}

#[cfg(windows)]
fn main() {
    if let Err(error) = console::run() {
        println!("\nNo se pudo continuar: {error}.");
        println!("Pulsa Enter para cerrar.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}
