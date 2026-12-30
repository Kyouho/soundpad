//! Evita abrir dos soundpads a la vez: la voz saldría duplicada.

use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::Threading::CreateMutexW,
};

/// `true` si no hay otro abierto. Windows libera la marca al cerrar el proceso.
pub fn claim() -> bool {
    let name: Vec<u16> = "Local\\Kyouho.Soundpad\0".encode_utf16().collect();
    // SAFETY: `name` termina en cero y vive durante la llamada.
    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        mutex.is_null() || GetLastError() != ERROR_ALREADY_EXISTS
    }
}
