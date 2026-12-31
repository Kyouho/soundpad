//! Pone y quita el filtro que suma los sonidos al micrófono.
//!
//! Hace falta permiso de administrador, y el soundpad no lo tiene ni debe
//! tenerlo: para eso se ejecuta a sí mismo aparte con [`ADMIN_ARG`], y Windows
//! pregunta a la persona. Esa copia escribe los scripts en una carpeta que solo
//! los administradores pueden cambiar y los ejecuta.

use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
};

use windows::Win32::{
    Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole},
    System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    },
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError},
    System::{
        Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ, RegGetValueW},
        Threading::{CREATE_NO_WINDOW, GetExitCodeProcess, INFINITE, WaitForSingleObject},
    },
    UI::{
        Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_HIDE,
    },
};

use soundpad_core::{lang, say};

use super::{filter_check, system::wide};

const ADMIN_ARG: &str = "--filtro";
const CHECK_ARG: &str = "--probar-filtro";
const INSTALL: &str = "instalar";
const REMOVE: &str = "quitar";

const COMMON: &[u8] = include_bytes!("../../filtro/instalador/comun.ps1");
const INSTALL_SCRIPT: &[u8] = include_bytes!("../../filtro/instalador/instalar.ps1");
const REMOVE_SCRIPT: &[u8] = include_bytes!("../../filtro/instalador/deshacer.ps1");
const DLL: &[u8] = include_bytes!(env!("SOUNDPAD_FILTRO"));

const CLSID: &str = "{7C0B5E52-3D0C-4E1B-9A57-5B6F2D1E8A34}";
const STREAM_EFFECTS: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13";

/// `Some` si este proceso solo venía a trabajar con el filtro.
pub fn run_if_asked() -> Option<i32> {
    let mut args = env::args().skip(1);
    match args.next()?.as_str() {
        CHECK_ARG => Some(filter_check::modes().unwrap_or_else(|error| {
            println!("ERROR: {error}");
            3
        })),
        ADMIN_ARG => {
            let action = args.next().unwrap_or_default();
            let mic = args.next().unwrap_or_default();
            Some(administer(&action, &mic).unwrap_or(1))
        }
        _ => None,
    }
}

fn folder() -> PathBuf {
    let base = env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
    PathBuf::from(base).join("Soundpad")
}

fn log() -> PathBuf {
    folder().join("instalacion.log")
}

/// Parte que corre como administrador.
fn administer(action: &str, mic: &str) -> std::io::Result<i32> {
    let dir = folder().join("instalador");
    fs::create_dir_all(&dir)?;
    let result = run_script(&dir, action, mic);
    let _ = fs::remove_dir_all(&dir);
    result
}

fn run_script(dir: &Path, action: &str, mic: &str) -> std::io::Result<i32> {
    fs::write(dir.join("comun.ps1"), COMMON)?;
    fs::write(dir.join("instalar.ps1"), INSTALL_SCRIPT)?;
    fs::write(dir.join("deshacer.ps1"), REMOVE_SCRIPT)?;
    fs::write(dir.join("soundpad_filtro.dll"), DLL)?;

    let system = env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let shell = Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut command = Command::new(shell);
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .arg("-File");
    if action == INSTALL {
        command
            .arg(dir.join("instalar.ps1"))
            .args(["-Microfono", mic, "-Reemplazar", "-Registro"])
            .arg(log())
            .arg("-Prueba")
            .arg(env::current_exe()?);
    } else {
        command
            .arg(dir.join("deshacer.ps1"))
            .args(["-SinPausa", "-SinCerrar"]);
    }
    Ok(command.status()?.code().unwrap_or(1))
}

/// Qué pasa con el filtro y el micrófono que se usa ahora.
#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Ready,
    /// Se puso en un micrófono que ya no es el predeterminado.
    OtherMic,
    /// Windows o el fabricante lo quitaron, por ejemplo al actualizar.
    Lost,
}

pub fn state() -> State {
    // Sin micrófono, o si no se puede mirar, no hay nada mejor que ofrecer.
    let (Some(mic), Some(installed)) = (default_mic(), installed_mic()) else {
        return State::Ready;
    };
    if !mic.eq_ignore_ascii_case(&installed) {
        State::OtherMic
    } else if !is_registered(&mic) {
        State::Lost
    } else {
        State::Ready
    }
}

fn installed_mic() -> Option<String> {
    let text = fs::read_to_string(folder().join("estado.json")).ok()?;
    let state: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    Some(state["Microfono"].as_str()?.to_owned())
}

/// Identificador del micrófono predeterminado, con llaves.
fn default_mic() -> Option<String> {
    // SAFETY: llamadas COM normales; el texto se libera tras copiarlo.
    let id = unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let id = devices
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .ok()?
            .GetId()
            .ok()?;
        let text = id.to_string();
        CoTaskMemFree(Some(id.as_ptr().cast()));
        text.ok()?
    };
    // {0.0.1.00000000}.{identificador}
    Some(id.rsplit_once('.')?.1.to_owned())
}

/// `true` también si el registro no se puede leer.
fn is_registered(mic: &str) -> bool {
    let key = wide(&format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\{mic}\FxProperties"
    ));
    let name = wide(STREAM_EFFECTS);
    let mut data = [0u16; 2048];
    let mut size = size_of_val(&data) as u32;
    // SAFETY: los textos terminan en cero y `size` es el tamaño de `data`.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_MULTI_SZ,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    const NOT_FOUND: u32 = 2;
    match result {
        0 => String::from_utf16_lossy(&data[..size as usize / 2])
            .to_uppercase()
            .contains(CLSID),
        error => error != NOT_FOUND,
    }
}

/// Pone el filtro en el micrófono predeterminado. Tarda hasta un minuto: hay que
/// llamarlo desde un hilo aparte y con el enlace cerrado.
pub fn install() -> Result<String, String> {
    let mic = default_mic().ok_or_else(|| {
        say!(
            "no encuentro ningún micrófono",
            "couldn't find any microphone"
        )
    })?;
    match elevate(&format!("{ADMIN_ARG} {INSTALL} {mic}"))? {
        0 => Ok(say!(
            "Listo. Si Discord, WhatsApp o un juego estaban abiertos, reinícialos.",
            "Done. If Discord, WhatsApp or a game were open, restart them."
        )),
        2 => Ok(say!(
            "Listo, pero en este micrófono WhatsApp puede no recibir los sonidos.",
            "Done, but WhatsApp may not get the sounds with this microphone."
        )),
        _ => {
            let reason = failure();
            Err(say!(
                "no se pudo activar: {reason}",
                "couldn't turn it on: {reason}"
            ))
        }
    }
}

pub fn remove() -> Result<String, String> {
    match elevate(&format!("{ADMIN_ARG} {REMOVE}"))? {
        0 => Ok(say!(
            "Listo: tu micrófono quedó como antes.",
            "Done: your microphone is back to how it was."
        )),
        _ => Err(say!(
            "no se pudo quitar del todo. Reinicia el PC y vuelve a intentarlo",
            "couldn't remove it completely. Restart the PC and try again"
        )),
    }
}

/// Por qué falló, según el registro del instalador.
fn failure() -> String {
    let text = fs::read(log()).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .find_map(|line| line.trim_start_matches('\u{feff}').strip_prefix("ERROR: "))
        .map(|reason| translate(reason.trim().trim_end_matches('.')).to_owned())
        .unwrap_or_else(|| say!("el instalador no terminó", "the installer didn't finish"))
}

/// El instalador escribe en español.
fn translate(reason: &str) -> &str {
    if !lang::english() {
        return reason;
    }
    match reason {
        "Este micrófono no admite filtros de Windows" => {
            "this microphone doesn't support Windows filters"
        }
        "Otro programa ya puso su filtro en este micrófono" => {
            "another program already put its filter on this microphone"
        }
        "No pude quitar el filtro anterior" => "couldn't remove the previous filter",
        "El micrófono no funciona con el filtro" => "the microphone doesn't work with the filter",
        "El sonido no llega en ningún modo" => "the sound doesn't get through",
        other => other,
    }
}

/// Ejecuta este programa como administrador y espera su resultado.
fn elevate(arguments: &str) -> Result<u32, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let (verb, file) = (wide("runas"), wide(&exe.to_string_lossy()));
    let arguments = wide(arguments);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: arguments.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: los textos terminan en cero y viven hasta el final; el proceso
    // devuelto es nuestro y se cierra una vez.
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            return Err(if GetLastError() == ERROR_CANCELLED {
                say!(
                    "no se cambió nada: hace falta tu permiso",
                    "nothing was changed: your permission is needed"
                )
            } else {
                say!(
                    "Windows no dejó pedir permiso de administrador",
                    "Windows didn't allow asking for administrator permission"
                )
            });
        }
        let mut code = 1;
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        Ok(code)
    }
}
