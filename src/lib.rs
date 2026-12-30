//! Núcleo del soundpad, independiente del sistema operativo y de la interfaz.

pub mod cable;
pub mod hotkey;
pub mod library;
pub mod mixer;
pub mod settings;
pub mod sound;
pub mod update;

pub use nucleo::{link, mic, resample};
