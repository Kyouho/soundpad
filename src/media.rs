//! Lectura del audio de videos y de formatos que `symphonia` no entiende, como el
//! HE-AAC de TikTok e Instagram, con Media Foundation de Windows.
//!
//! Se carga al usarla: las ediciones N de Windows no la traen, y enlazada
//! impediría abrir el programa.

use std::{ffi::c_void, mem::transmute, path::Path, ptr::null_mut};

use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
    },
    core::{HRESULT, Interface, PCWSTR},
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

use crate::sound::{Clip, MAX_SECONDS, too_long};

type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type CreateMediaType = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type CreateFile = unsafe extern "system" fn(
    MF_FILE_ACCESSMODE,
    MF_FILE_OPENMODE,
    MF_FILE_FLAGS,
    PCWSTR,
    *mut *mut c_void,
) -> HRESULT;
type CreateReader =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;

struct Library {
    startup: Startup,
    shutdown: Shutdown,
    create_media_type: CreateMediaType,
    create_file: CreateFile,
    create_reader: CreateReader,
}

impl Library {
    fn load() -> Option<Self> {
        // SAFETY: los nombres terminan en cero, las bibliotecas no se descargan
        // nunca y cada tipo es el que documenta Windows para esa función.
        unsafe {
            let open = |name: &str| {
                let name = wide(name);
                let library =
                    LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                (!library.is_null()).then_some(library)
            };
            let (platform, reader) = (open("mfplat.dll")?, open("mfreadwrite.dll")?);
            Some(Self {
                startup: transmute::<_, Startup>(GetProcAddress(
                    platform,
                    c"MFStartup".as_ptr().cast(),
                )?),
                shutdown: transmute::<_, Shutdown>(GetProcAddress(
                    platform,
                    c"MFShutdown".as_ptr().cast(),
                )?),
                create_media_type: transmute::<_, CreateMediaType>(GetProcAddress(
                    platform,
                    c"MFCreateMediaType".as_ptr().cast(),
                )?),
                create_file: transmute::<_, CreateFile>(GetProcAddress(
                    platform,
                    c"MFCreateFile".as_ptr().cast(),
                )?),
                create_reader: transmute::<_, CreateReader>(GetProcAddress(
                    reader,
                    c"MFCreateSourceReaderFromByteStream".as_ptr().cast(),
                )?),
            })
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn decode(path: &Path) -> Result<Clip, String> {
    let library = Library::load().ok_or("Media Foundation no está")?;
    // SAFETY: `read` suelta todos sus objetos antes de `shutdown`.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        (library.startup)(MF_VERSION, MFSTARTUP_LITE)
            .ok()
            .map_err(|e| e.to_string())?;
        let result = read(&library, path);
        let _ = (library.shutdown)();
        result.map_err(|e| e.to_string())?
    }
}

/// El error de fuera es de Windows; el de dentro es para la persona.
unsafe fn read(library: &Library, path: &Path) -> windows::core::Result<Result<Clip, String>> {
    const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    let path = wide(&path.to_string_lossy());
    // SAFETY: punteros a variables vivas, y cada objeto creado pasa a tener un
    // único dueño que lo suelta.
    unsafe {
        let mut raw = null_mut();
        (library.create_file)(
            MF_ACCESSMODE_READ,
            MF_OPENMODE_FAIL_IF_NOT_EXIST,
            MF_FILEFLAGS_NONE,
            PCWSTR(path.as_ptr()),
            &mut raw,
        )
        .ok()?;
        let stream = IMFByteStream::from_raw(raw);
        let mut raw = null_mut();
        (library.create_reader)(stream.as_raw(), null_mut(), &mut raw).ok()?;
        let reader = IMFSourceReader::from_raw(raw);
        let mut raw = null_mut();
        (library.create_media_type)(&mut raw).ok()?;
        let wanted = IMFMediaType::from_raw(raw);

        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        wanted.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(AUDIO, true)?;
        reader.SetCurrentMediaType(AUDIO, None, &wanted)?;

        let format = || -> windows::core::Result<(u32, usize)> {
            let current = reader.GetCurrentMediaType(AUDIO)?;
            let rate = current.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
            let channels = current.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?;
            Ok((rate, channels.max(1) as usize))
        };
        let (mut rate, mut channels) = format()?;
        let mut mono: Vec<i16> = Vec::new();
        loop {
            let (mut flags, mut sample) = (0, None);
            reader.ReadSample(AUDIO, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                let previous = rate;
                (rate, channels) = format()?;
                if rate != previous && !mono.is_empty() {
                    return Err(MF_E_INVALIDMEDIATYPE.into());
                }
            }
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut length) = (null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut length))?;
                let bytes = std::slice::from_raw_parts(data, length as usize);
                mono.extend(bytes.chunks_exact(2 * channels).map(|frame| {
                    let sum: i32 = frame
                        .chunks_exact(2)
                        .map(|s| i16::from_le_bytes([s[0], s[1]]) as i32)
                        .sum();
                    (sum / channels as i32) as i16
                }));
                buffer.Unlock()?;
            }
            if mono.len() > MAX_SECONDS * rate as usize {
                return Ok(Err(too_long()));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        if mono.is_empty() || rate == 0 {
            return Err(MF_E_INVALIDMEDIATYPE.into());
        }
        Ok(Ok(Clip {
            samples: mono.into(),
            rate,
        }))
    }
}
