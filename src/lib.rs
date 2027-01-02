//! Núcleo del soundpad, independiente del sistema operativo y de la interfaz.

pub mod hotkey;
pub mod lang;
pub mod level;
pub mod library;
pub mod links;
#[cfg(windows)]
mod media;
pub mod mixer;
pub mod settings;
pub mod sound;
pub mod update;

pub use nucleo::{link, resample};
