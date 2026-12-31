//! Pequeñas llamadas a Windows.

use std::{
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, SYSTEMTIME},
    System::{
        SystemInformation::GetLocalTime,
        Threading::{CreateMutexW, WaitForSingleObject},
    },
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
/// Windows libera la marca al cerrar el proceso. Con `patience`, espera a que se
/// cierre el otro.
pub fn claim_instance(patience: Duration) -> bool {
    let start = Instant::now();
    while !try_claim() {
        if start.elapsed() >= patience {
            return false;
        }
        thread::sleep(Duration::from_millis(100));
    }
    true
}

fn try_claim() -> bool {
    let name = wide("Local\\Kyouho.Soundpad");
    // SAFETY: `name` termina en cero y vive durante la llamada.
    unsafe {
        let mutex = CreateMutexW(null(), 0, name.as_ptr());
        let taken = !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS;
        if taken {
            CloseHandle(mutex);
        }
        !taken
    }
}

/// Espera a que ningún otro proceso tenga esa marca y la toma hasta terminar.
pub fn wait_turn(name: &str, limit: Duration) {
    let name = wide(name);
    // SAFETY: `name` termina en cero; Windows libera la marca al salir.
    unsafe {
        let mutex = CreateMutexW(null(), 0, name.as_ptr());
        if !mutex.is_null() {
            WaitForSingleObject(mutex, limit.as_millis() as u32);
        }
    }
}

/// Fecha y hora de este PC.
pub fn local_time() -> String {
    // SAFETY: `SYSTEMTIME` solo tiene números y la llamada la rellena.
    let now = unsafe {
        let mut now: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut now);
        now
    };
    format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    )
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
