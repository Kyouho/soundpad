//! Idioma de los textos: español o inglés.

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set_english(on: bool) {
    ENGLISH.store(on, Ordering::Relaxed);
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// Como `format!`, con el texto en español y en inglés.
#[macro_export]
macro_rules! say {
    ($spanish:literal, $english:literal $(,)?) => {
        if $crate::lang::english() {
            format!($english)
        } else {
            format!($spanish)
        }
    };
}
