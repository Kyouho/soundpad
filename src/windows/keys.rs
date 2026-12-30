//! Lee del teclado la combinación para un atajo nuevo. Usa los eventos de la
//! propia ventana, así que nunca ve lo que se escribe en otros programas.

use slint::winit_030::winit::{
    event::{ElementState, KeyEvent},
    keyboard::{Key, KeyCode, ModifiersState, PhysicalKey},
    platform::modifier_supplement::KeyEventExtModifierSupplement,
};
use soundpad_core::hotkey::Hotkey;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};

pub enum Capture {
    /// Escape: deja el atajo como estaba.
    Cancel,
    Hotkey(Hotkey),
}

/// `None` si todavía no hay combinación: se soltó una tecla o solo se ha pulsado
/// Ctrl, Alt, Shift o Win.
pub fn read(event: &KeyEvent, held: ModifiersState) -> Option<Capture> {
    if event.state != ElementState::Pressed || event.repeat {
        return None;
    }
    let mut modifiers = 0;
    for (bit, held) in [
        (MOD_CONTROL, held.control_key()),
        (MOD_ALT, held.alt_key()),
        (MOD_SHIFT, held.shift_key()),
        (MOD_WIN, held.super_key()),
    ] {
        if held {
            modifiers |= bit;
        }
    }
    let code = match event.physical_key {
        PhysicalKey::Code(code) => Some(code),
        PhysicalKey::Unidentified(_) => None,
    };
    if code == Some(KeyCode::Escape) {
        return Some(Capture::Cancel);
    }
    if code.is_some_and(is_modifier) {
        return None;
    }
    let key = code
        .and_then(virtual_key)
        .or_else(|| match event.key_without_modifiers() {
            // La letra que muestra el teclado, sea cual sea su distribución.
            Key::Character(text) => match text.to_ascii_uppercase().as_bytes() {
                &[c] if c.is_ascii_alphanumeric() => Some(c.into()),
                _ => None,
            },
            _ => None,
        });
    // Con 0, `Hotkey::checked` explica que esa tecla no sirve.
    let key = key.unwrap_or(0);
    Some(Capture::Hotkey(Hotkey { modifiers, key }))
}

fn is_modifier(code: KeyCode) -> bool {
    use KeyCode::*;
    matches!(
        code,
        ControlLeft
            | ControlRight
            | AltLeft
            | AltRight
            | ShiftLeft
            | ShiftRight
            | SuperLeft
            | SuperRight
    )
}

/// Código de Windows de las teclas que no son letras ni números.
fn virtual_key(code: KeyCode) -> Option<u32> {
    use KeyCode::*;
    const FUNCTION: [KeyCode; 24] = [
        F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20,
        F21, F22, F23, F24,
    ];
    const NUMPAD: [KeyCode; 10] = [
        Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9,
    ];
    if let Some(i) = FUNCTION.iter().position(|k| *k == code) {
        return Some(0x70 + i as u32);
    }
    if let Some(i) = NUMPAD.iter().position(|k| *k == code) {
        return Some(0x60 + i as u32);
    }
    Some(match code {
        Backspace => 0x08,
        Tab => 0x09,
        Enter | NumpadEnter => 0x0D,
        Pause => 0x13,
        Space => 0x20,
        PageUp => 0x21,
        PageDown => 0x22,
        End => 0x23,
        Home => 0x24,
        ArrowLeft => 0x25,
        ArrowUp => 0x26,
        ArrowRight => 0x27,
        ArrowDown => 0x28,
        Insert => 0x2D,
        Delete => 0x2E,
        NumpadMultiply => 0x6A,
        NumpadAdd => 0x6B,
        NumpadSubtract => 0x6D,
        NumpadDecimal => 0x6E,
        NumpadDivide => 0x6F,
        ScrollLock => 0x91,
        _ => return None,
    })
}
