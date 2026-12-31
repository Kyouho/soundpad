//! Accesos directos en el escritorio y en el menú Inicio. El programa no se
//! instala, así que los crea él mismo la primera vez.

use std::{env, fs, path::Path, path::PathBuf};

use windows::{
    Win32::{
        Storage::FileSystem::WIN32_FIND_DATAW,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, IPersistFile, STGM_READ,
        },
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT,
            SHGetKnownFolderPath, ShellLink,
        },
    },
    core::{GUID, HSTRING, Interface, Result},
};

const NAME: &str = "Soundpad.lnk";

/// Con `first` los crea; después solo corrige los suyos si movieron el programa,
/// para no devolver uno que la persona borró. Es `true` si ya quedaron hechos.
pub fn prepare(first: bool) -> bool {
    let Ok(program) = env::current_exe() else {
        return false;
    };
    // Abierto desde un .zip o un adjunto: el acceso dejaría de servir.
    if program.starts_with(env::temp_dir()) {
        return false;
    }
    // SAFETY: inicia COM en este hilo, que solo se usa para esto.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    [FOLDERID_Desktop, FOLDERID_Programs]
        .iter()
        .map(|id| folder(id).and_then(|folder| prepare_in(&folder, &program, first)))
        .fold(true, |done, result| done && result.is_ok())
}

fn prepare_in(folder: &Path, program: &Path, first: bool) -> Result<()> {
    let own = folder.join(NAME);
    let needed = if own.exists() {
        !target(&own).is_ok_and(|t| t.exists())
    } else {
        first && !has_program(folder, program)
    };
    if needed {
        create(&own, program)
    } else {
        Ok(())
    }
}

/// Ahí está el propio programa, o un acceso directo que la persona ya le hizo.
fn has_program(folder: &Path, program: &Path) -> bool {
    let same = |path: &Path| {
        let (a, b) = (path.to_string_lossy(), program.to_string_lossy());
        a.to_lowercase() == b.to_lowercase()
    };
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    files.map(|file| file.path()).any(|path| {
        let link = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        same(&path) || link && target(&path).is_ok_and(|t| same(&t))
    })
}

fn create(link: &Path, program: &Path) -> Result<()> {
    // SAFETY: los textos viven durante cada llamada.
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shell.SetPath(&HSTRING::from(program))?;
        if let Some(folder) = program.parent() {
            shell.SetWorkingDirectory(&HSTRING::from(folder))?;
        }
        shell
            .cast::<IPersistFile>()?
            .Save(&HSTRING::from(link), true)
    }
}

/// A dónde lleva un acceso directo.
fn target(link: &Path) -> Result<PathBuf> {
    let mut path = [0u16; 1024];
    // SAFETY: `path` y los textos viven durante cada llamada.
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shell
            .cast::<IPersistFile>()?
            .Load(&HSTRING::from(link), STGM_READ)?;
        shell.GetPath(&mut path, std::ptr::null_mut::<WIN32_FIND_DATAW>(), 0)?;
    }
    let length = path.iter().position(|c| *c == 0).unwrap_or(path.len());
    Ok(String::from_utf16_lossy(&path[..length]).into())
}

/// Donde esté de verdad: el escritorio puede vivir en OneDrive.
fn folder(id: &GUID) -> Result<PathBuf> {
    // SAFETY: Windows reserva el texto y aquí se libera una vez.
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        Ok(path?.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_once_and_follows_the_program() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let dir = tempfile::tempdir().unwrap();
        let (desk, apps) = (dir.path().join("Escritorio ñ"), dir.path().join("apps"));
        fs::create_dir_all(&desk).unwrap();
        fs::create_dir_all(&apps).unwrap();
        let program = apps.join("Soundpad.exe");
        fs::write(&program, "x").unwrap();
        let own = desk.join(NAME);

        prepare_in(&desk, &program, true).unwrap();
        assert_eq!(target(&own).unwrap(), program);

        // Si la persona lo borra, no vuelve.
        fs::remove_file(&own).unwrap();
        prepare_in(&desk, &program, false).unwrap();
        assert!(!own.exists());

        // Si ya tenía uno con otro nombre, no se duplica.
        let other = desk.join("Mis sonidos.lnk");
        create(&other, &program).unwrap();
        prepare_in(&desk, &program, true).unwrap();
        assert!(!own.exists());
        fs::remove_file(other).unwrap();

        // Si movió el programa, el acceso lo sigue.
        prepare_in(&desk, &program, true).unwrap();
        let moved = apps.join("otro.exe");
        fs::rename(&program, &moved).unwrap();
        prepare_in(&desk, &moved, false).unwrap();
        assert_eq!(target(&own).unwrap(), moved);

        // En la misma carpeta que el programa sobra.
        prepare_in(&apps, &moved, true).unwrap();
        assert!(!apps.join(NAME).exists());
    }
}
