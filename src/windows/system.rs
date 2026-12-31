//! Pequeñas llamadas a Windows.

use std::{
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, SYSTEMTIME, WAIT_OBJECT_0},
    System::{
        Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
            RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW,
            RegFlushKey, RegGetValueW, RegSetValueExW,
        },
        SystemInformation::GetLocalTime,
        Threading::{
            CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent,
            WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, FindWindowW, IsIconic, MB_ICONERROR, MB_OK,
        MessageBoxW, SW_RESTORE, SetForegroundWindow, ShowWindow,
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
/// Lo que Windows abre siempre al iniciar sesión.
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Ahí apunta el Administrador de tareas lo que la persona deshabilitó.
const RUN_APPROVED: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const RUN_NAME: &str = "Soundpad";
/// Windows no ejecuta desde ahí órdenes más largas.
const RUN_MAX: usize = 260;

/// Pide a Windows ejecutar `command` una vez, al iniciar sesión. Al volver ya
/// está en el disco, así que resiste un corte de luz.
pub fn run_at_next_login(command: &str) -> Result<(), String> {
    write_command(RUN_ONCE, command)
}

fn write_command(path: &str, command: &str) -> Result<(), String> {
    let (path, name, value) = (wide(path), wide(RUN_NAME), wide(command));
    if value.len() > RUN_MAX {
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
    delete_value(RUN_ONCE);
}

fn delete_value(path: &str) {
    let (path, name) = (wide(path), wide(RUN_NAME));
    // SAFETY: ambos textos terminan en cero. Si no existe, no pasa nada.
    unsafe {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, path.as_ptr(), name.as_ptr());
    }
}

fn read_value(path: &str, kind: u32) -> Option<Vec<u16>> {
    let (path, name) = (wide(path), wide(RUN_NAME));
    let mut value = vec![0u16; 1024];
    let mut size = size_of_val(value.as_slice()) as u32;
    // SAFETY: los textos terminan en cero y `size` es el tamaño de `value`.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            name.as_ptr(),
            kind,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    };
    value.truncate(size as usize / 2);
    (code == 0).then_some(value)
}

/// La orden con la que Windows abre el soundpad al iniciar sesión.
fn login_command() -> Option<String> {
    let value = read_value(RUN, RRF_RT_REG_SZ)?;
    Some(
        String::from_utf16_lossy(&value)
            .trim_end_matches('\0')
            .into(),
    )
}

/// `true` si Windows abre el soundpad al iniciar sesión.
pub fn runs_at_login() -> bool {
    // El primer byte es impar si se deshabilitó en el Administrador de tareas.
    let disabled = read_value(RUN_APPROVED, RRF_RT_REG_BINARY)
        .is_some_and(|v| v.first().is_some_and(|first| first & 1 == 1));
    login_command().is_some() && !disabled
}

/// `argument` es lo que recibirá el programa cuando lo abra Windows.
pub fn set_run_at_login(on: bool, argument: &str) -> Result<(), String> {
    if !on {
        delete_value(RUN);
        return Ok(());
    }
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    write_command(RUN, &format!("\"{}\" {argument}", program.display()))?;
    delete_value(RUN_APPROVED);
    Ok(())
}

/// Si movieron el programa de carpeta, corrige la orden.
pub fn repair_run_at_login(argument: &str) {
    let moved = login_command().is_some_and(|command| {
        let program = command.trim_start_matches('"').split('"').next();
        program.is_some_and(|p| !std::path::Path::new(p).exists())
    });
    if moved && runs_at_login() {
        let _ = set_run_at_login(true, argument);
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

const OPEN_EVENT: &str = "Local\\Kyouho.Soundpad.Abrir";

/// Llama a `open` cada vez que se intenta abrir otro soundpad.
pub fn on_second_opening(open: impl Fn() + Send + 'static) {
    let name = wide(OPEN_EVENT);
    // SAFETY: `name` termina en cero. Windows libera la señal al salir.
    let event = unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) } as usize;
    if event == 0 {
        return;
    }
    // SAFETY: la señal dura lo que el proceso.
    thread::spawn(move || {
        while unsafe { WaitForSingleObject(event as _, INFINITE) } == WAIT_OBJECT_0 {
            open();
        }
    });
}

/// Pide al soundpad ya abierto que muestre su ventana, aunque esté escondida.
pub fn show_other_instance() {
    let name = wide(OPEN_EVENT);
    // SAFETY: `name` termina en cero y la señal abierta se cierra una vez.
    let asked = unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if event.is_null() {
            false
        } else {
            // Si no, Windows no dejaría que el otro se ponga al frente.
            AllowSetForegroundWindow(ASFW_ANY);
            let asked = SetEvent(event) != 0;
            CloseHandle(event);
            asked
        }
    };
    if !asked {
        focus_window("Soundpad");
    }
}

/// Trae al frente la ventana con ese título.
fn focus_window(title: &str) {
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
