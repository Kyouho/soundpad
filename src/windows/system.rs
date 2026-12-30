//! Pequeñas llamadas a Windows.

use std::ptr::{null, null_mut};

use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::Threading::CreateMutexW,
    UI::{
        Shell::ShellExecuteW,
        WindowsAndMessaging::{
            FindWindowW, IsIconic, MB_ICONERROR, MB_OK, MessageBoxW, SW_RESTORE, SW_SHOWNORMAL,
            SetForegroundWindow, ShowWindow,
        },
    },
};

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// `true` si no hay otro soundpad abierto: con dos, la voz saldría duplicada.
/// Windows libera la marca al cerrar el proceso.
pub fn claim_instance() -> bool {
    let name = wide("Local\\Kyouho.Soundpad");
    // SAFETY: `name` termina en cero y vive durante la llamada.
    unsafe {
        let mutex = CreateMutexW(null(), 0, name.as_ptr());
        mutex.is_null() || GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// Trae al frente la ventana con ese título.
pub fn focus_window(title: &str) {
    let title = wide(title);
    // SAFETY: `title` termina en cero; las demás llamadas aceptan cualquier ventana.
    unsafe {
        let window = FindWindowW(null(), title.as_ptr());
        if !window.is_null() {
            if IsIconic(window) != 0 {
                ShowWindow(window, SW_RESTORE);
            }
            SetForegroundWindow(window);
        }
    }
}

pub fn show_error(message: &str) {
    let (message, title) = (wide(message), wide("Soundpad"));
    // SAFETY: ambos textos terminan en cero y viven durante la llamada.
    unsafe {
        MessageBoxW(
            null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Abre una dirección en el navegador.
pub fn open_url(url: &str) {
    let (verb, url) = (wide("open"), wide(url));
    // SAFETY: ambos textos terminan en cero y viven durante la llamada.
    unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            url.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}
