//! El archivo que hace de memoria compartida entre el soundpad y el filtro.
//!
//! Es un archivo y no un objeto con nombre porque el servicio de audio corre en
//! otra sesión y aislado: solo ve lo que el instalador le permite por permisos.

use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::PathBuf,
    ptr::null,
    sync::OnceLock,
};

use nucleo::link::{LINK_BYTES, Link};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError},
    Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE},
    System::Memory::{
        CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile, PAGE_READONLY,
        PAGE_READWRITE,
    },
};

/// Lo crea el instalador del filtro. Si existe, el filtro está instalado.
pub fn path() -> PathBuf {
    let base =
        std::env::var_os("ProgramData").unwrap_or_else(|| OsStr::new(r"C:\ProgramData").into());
    PathBuf::from(base).join("Soundpad").join("enlace.bin")
}

/// Añade una línea al diagnóstico. No hace nada si el archivo no existe: lo crea
/// el instalador mientras prueba. No debe llamarse desde el hilo de audio.
pub(crate) fn note(line: &str) {
    if let Ok(mut file) = OpenOptions::new()
        .append(true)
        .open(path().with_file_name("diagnostico.txt"))
    {
        let _ = writeln!(file, "{line}");
    }
}

/// Vista del archivo. Nunca se cierra: dura lo que el proceso.
fn map(write: bool) -> io::Result<&'static Link> {
    let file: File = OpenOptions::new()
        .read(true)
        .write(write)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(path())?;
    // Leer más allá del archivo tumbaría el servicio de audio.
    if file.metadata()?.len() < LINK_BYTES as u64 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let (protection, access) = if write {
        (PAGE_READWRITE, FILE_MAP_READ | FILE_MAP_WRITE)
    } else {
        (PAGE_READONLY, FILE_MAP_READ)
    };
    unsafe {
        let mapping = CreateFileMappingW(file.as_raw_handle(), null(), protection, 0, 0, null());
        if mapping.is_null() {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        let view = MapViewOfFile(mapping, access, 0, 0, LINK_BYTES);
        let error = GetLastError();
        CloseHandle(mapping);
        if view.Value.is_null() {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        Ok(Link::at(view.Value.cast()))
    }
}

/// Para el filtro: solo lectura. Si falla, lo intenta de nuevo la próxima vez.
pub fn for_filter() -> Option<&'static Link> {
    static LINK: OnceLock<&'static Link> = OnceLock::new();
    if let Some(link) = LINK.get() {
        return Some(link);
    }
    let link = map(false).ok()?;
    Some(LINK.get_or_init(|| link))
}

/// Para el soundpad.
pub fn for_soundpad() -> io::Result<&'static Link> {
    static LINK: OnceLock<&'static Link> = OnceLock::new();
    if let Some(link) = LINK.get() {
        return Ok(link);
    }
    let link = map(true)?;
    link.open();
    Ok(LINK.get_or_init(|| link))
}
