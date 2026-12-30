//! Lee y cambia el micrófono predeterminado de Windows.

use core::ffi::c_void;

use soundpad_core::{
    default_mic::{self, Mics},
    library::Library,
};
use windows::{
    Win32::{
        Media::Audio::{
            ERole, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eCommunications, eConsole,
            eMultimedia,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        },
    },
    core::{GUID, HRESULT, IUnknown, Interface, PCWSTR},
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
};

use super::{engine, system::wide};

const ROLES: [ERole; default_mic::ROLES] = [eConsole, eMultimedia, eCommunications];
/// Argumento con el que Windows abre el soundpad al iniciar sesión, solo para
/// devolver el micrófono.
pub const RESTORE_ARGUMENT: &str = "--devolver-microfono";
const RUN_ONCE: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
const RUN_ONCE_VALUE: &str = "SoundpadMicrofono";

/// Pone CABLE Output como micrófono predeterminado.
pub fn take(library: &mut Library) -> Result<(), String> {
    let cable = engine::cable_mic_id().ok_or("no encuentro CABLE Output")?;
    let current = current()?;
    let settings = &mut library.settings;
    let previous = default_mic::remember(&current, &cable, settings.previous_mics.as_ref());
    settings.previous_mics = Some(previous);
    // Primero queda apuntado cómo volver; solo después se cambia.
    library.save()?;
    schedule_restore();
    set(&std::array::from_fn(|_| Some(cable.clone())))
}

/// Devuelve los micrófonos que había. No hace nada si no se cambiaron.
pub fn give_back(library: &mut Library) -> Result<(), String> {
    let Some(previous) = library.settings.previous_mics.clone() else {
        return Ok(());
    };
    // Sin el cable, Windows ya eligió otro micrófono por su cuenta.
    if let Some(cable) = engine::cable_mic_id() {
        set(&default_mic::restore(&current()?, &cable, &previous))?;
    }
    library.settings.previous_mics = None;
    library.save()?;
    cancel_restore();
    Ok(())
}

fn current() -> Result<Mics, String> {
    let error = |e: windows::core::Error| format!("no pude leer el micrófono de Windows: {e}");
    // SAFETY: la memoria del identificador se libera una vez, después de copiarla.
    unsafe {
        // Si el hilo ya usa COM, basta con lo que tiene.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(error)?;
        Ok(ROLES.map(|role| {
            let id = devices
                .GetDefaultAudioEndpoint(eCapture, role)
                .and_then(|device| device.GetId())
                .ok()?;
            let text = id.to_string().ok();
            CoTaskMemFree(Some(id.0.cast()));
            text
        }))
    }
}

fn set(mics: &Mics) -> Result<(), String> {
    let mut result = Ok(());
    for (role, id) in ROLES.iter().zip(mics) {
        if let Some(id) = id {
            result = result.and(set_default(id, *role));
        }
    }
    result
}

/// Windows no documenta cómo cambiarlo. Esta es la interfaz que usan su propio
/// panel de sonido y programas como EarTrumpet, igual desde Windows 7.
fn set_default(id: &str, role: ERole) -> Result<(), String> {
    const CLIENT: GUID = GUID::from_u128(0x870AF99C_171D_4F9E_AF0D_E63DF40C2BC9);
    const POLICY: GUID = GUID::from_u128(0xF8679F50_850A_41CF_9C72_430F290290C8);
    /// Las tres de `IUnknown` y otras diez van antes.
    const SET_DEFAULT_ENDPOINT: usize = 13;
    type SetDefaultEndpoint = unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT;

    let id = wide(id);
    // SAFETY: `query` confirma que el objeto tiene esa interfaz, cuya tabla
    // contiene la función en esa posición. `id` termina en cero.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let run = || {
            let client: IUnknown = CoCreateInstance(&CLIENT, None, CLSCTX_ALL)?;
            let mut policy = std::ptr::null_mut();
            client.query(&POLICY, &mut policy).ok()?;
            let policy = IUnknown::from_raw(policy);
            let table = *policy.as_raw().cast::<*const *const c_void>();
            let function: SetDefaultEndpoint =
                std::mem::transmute(*table.add(SET_DEFAULT_ENDPOINT));
            function(policy.as_raw(), PCWSTR(id.as_ptr()), role).ok()
        };
        run().map_err(|e| format!("no pude cambiar el micrófono de Windows: {e}"))
    }
}

/// Si el PC se apaga con el soundpad abierto, Windows lo ejecuta una vez en el
/// próximo inicio de sesión para devolver el micrófono.
fn schedule_restore() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let command = wide(&format!("\"{}\" {RESTORE_ARGUMENT}", exe.display()));
    let (key, value) = (wide(RUN_ONCE), wide(RUN_ONCE_VALUE));
    // SAFETY: los textos terminan en cero y el tamaño va en bytes.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            command.as_ptr().cast(),
            (command.len() * 2) as u32,
        );
    }
}

fn cancel_restore() {
    let (key, value) = (wide(RUN_ONCE), wide(RUN_ONCE_VALUE));
    // SAFETY: ambos textos terminan en cero.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
}
