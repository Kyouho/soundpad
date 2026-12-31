//! Pequeñas llamadas a Windows.

use std::{
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, SYSTEMTIME},
    System::{
        Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
            RegCreateKeyExW, RegDeleteKeyValueW, RegFlushKey, RegSetValueExW,
        },
        SystemInformation::GetLocalTime,
        Threading::{CreateMutexW, WaitForSingleObject},
    },
    UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, MB_ICONERROR, MB_OK, MessageBoxW, SW_RESTORE, SetForegroundWindow,
        ShowWindow,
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

const RUN_ONCE: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
const RUN_ONCE_NAME: &str = "Soundpad";
/// Windows no ejecuta desde ahí órdenes más largas.
const RUN_ONCE_MAX: usize = 260;

/// Pide a Windows ejecutar `command` una vez, al iniciar sesión. Al volver ya
/// está en el disco, así que resiste un corte de luz.
pub fn run_at_next_login(command: &str) -> Result<(), String> {
    let (path, name, value) = (wide(RUN_ONCE), wide(RUN_ONCE_NAME), wide(command));
    if value.len() > RUN_ONCE_MAX {
        return Err("la ruta del programa es muy larga".into());
    }
    // SAFETY: los textos terminan en cero, el tamaño es el de `value` y la clave
    // abierta se cierra una vez.
    let code = unsafe {
        let mut key: HKEY = null_mut();
        let mut code = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            null(),
            &mut key,
            null_mut(),
        );
        if code == 0 {
            let size = size_of_val(value.as_slice()) as u32;
            code = RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, value.as_ptr().cast(), size);
            if code == 0 {
                code = RegFlushKey(key);
            }
            RegCloseKey(key);
        }
        code
    };
    match code {
        0 => Ok(()),
        code => Err(std::io::Error::from_raw_os_error(code as i32).to_string()),
    }
}

pub fn cancel_run_at_next_login() {
    let (path, name) = (wide(RUN_ONCE), wide(RUN_ONCE_NAME));
    // SAFETY: ambos textos terminan en cero. Si no existe, no pasa nada.
    unsafe {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, path.as_ptr(), name.as_ptr());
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
