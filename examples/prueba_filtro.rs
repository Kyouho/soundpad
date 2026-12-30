//! Comprueba en Windows que el filtro funciona, sin guardar ni mostrar la voz.
//!
//! `prueba_filtro.exe dll RUTA` carga la DLL y crea el filtro sin instalarlo.
//! `prueba_filtro.exe microfono` graba el micrófono predeterminado mientras envía
//! un tono de 1 kHz y mide cuánto tono llega. Termina con 0 si llega, 2 si el
//! micrófono funciona pero no llega y 3 si el micrófono no entrega audio.
//! `prueba_filtro.exe modos` repite la medida abriendo el micrófono de todas las
//! formas en que lo hacen los programas, incluida la que pide audio sin filtros.

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["dll", path] => test::dll(path),
        ["microfono"] => test::microphone(),
        ["modos"] => test::modes(),
        _ => Err("uso: dll RUTA | microfono | modos".into()),
    };
    match code {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            println!("ERROR: {error}");
            std::process::exit(3);
        }
    }
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod test {
    use std::{
        ffi::c_void,
        ptr::null_mut,
        sync::{Arc, Mutex},
        thread,
        time::{Duration, Instant},
    };

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use soundpad_core::link::RATE;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    const FREQUENCY: f64 = 1_000.0;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);
    const CLSID: Guid = Guid(
        0x7C0B5E52,
        0x3D0C,
        0x4E1B,
        [0x9A, 0x57, 0x5B, 0x6F, 0x2D, 0x1E, 0x8A, 0x34],
    );
    const UNKNOWN: Guid = Guid(0, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
    const FACTORY: Guid = Guid(1, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);

    pub fn dll(path: &str) -> Result<i32, String> {
        type GetClass =
            unsafe extern "system" fn(*const Guid, *const Guid, *mut *mut c_void) -> i32;
        type Create = unsafe extern "system" fn(
            *mut c_void,
            *mut c_void,
            *const Guid,
            *mut *mut c_void,
        ) -> i32;
        type Release = unsafe extern "system" fn(*mut c_void) -> u32;
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        unsafe {
            let library = LoadLibraryW(path.as_ptr());
            if library.is_null() {
                return Err(format!("no carga: {}", std::io::Error::last_os_error()));
            }
            let function = GetProcAddress(library, c"DllGetClassObject".as_ptr().cast());
            let get_class: GetClass =
                std::mem::transmute(function.ok_or("falta DllGetClassObject")?);
            let (mut factory, mut object) = (null_mut(), null_mut());
            let result = get_class(&CLSID, &FACTORY, &mut factory);
            if result != 0 {
                return Err(format!("DllGetClassObject: {result:#x}"));
            }
            let table = *factory.cast::<*const *const c_void>();
            let create: Create = std::mem::transmute(*table.add(3));
            let result = create(factory, null_mut(), &UNKNOWN, &mut object);
            if result != 0 {
                return Err(format!("CreateInstance: {result:#x}"));
            }
            let table = *object.cast::<*const *const c_void>();
            let release: Release = std::mem::transmute(*table.add(2));
            println!("DLL correcta; referencias al soltar: {}", release(object));
        }
        Ok(0)
    }

    pub fn microphone() -> Result<i32, String> {
        let text = |e: cpal::Error| e.to_string();
        let device = cpal::default_host()
            .default_input_device()
            .ok_or("no hay micrófono")?;
        println!("Micrófono: {}", device.description().map_err(text)?.name());
        let config: cpal::StreamConfig = device.default_input_config().map_err(text)?.into();
        let (rate, channels) = (config.sample_rate, config.channels as usize);
        println!("Formato: {rate} Hz, {channels} canales");
        let heard: Arc<Mutex<Vec<f32>>> = Arc::default();
        let sink = heard.clone();
        let stream = device
            .build_input_stream(
                config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    sink.lock().unwrap().extend(data.iter().step_by(channels));
                },
                |error| println!("Aviso del micrófono: {error}"),
                None,
            )
            .map_err(text)?;
        stream.play().map_err(text)?;
        thread::sleep(Duration::from_millis(1_500));
        let before = std::mem::take(&mut *heard.lock().unwrap());

        let link = soundpad_filtro::shared::for_soundpad().map_err(|e| format!("enlace: {e}"))?;
        link.set_active(true);
        let start = Instant::now();
        let mut written = 0usize;
        while start.elapsed() < Duration::from_secs(3) {
            let due = (start.elapsed().as_secs_f64() * RATE as f64) as usize + 1_920;
            let block: Vec<f32> = (written..due)
                .map(|i| {
                    (std::f64::consts::TAU * FREQUENCY * i as f64 / RATE as f64).sin() as f32 * 0.1
                })
                .collect();
            link.write(&block);
            written = due;
            thread::sleep(Duration::from_millis(10));
        }
        link.set_active(false);
        let during = std::mem::take(&mut *heard.lock().unwrap());
        drop(stream);

        println!("Muestras: {} antes, {} durante", before.len(), during.len());
        if during.len() < rate as usize {
            println!("El micrófono no entrega audio.");
            return Ok(3);
        }
        // Se descarta el arranque del tono.
        let quiet = level(&before, rate);
        let tone = level(&during[during.len() / 4..], rate);
        println!("Tono de 1 kHz: {quiet:.5} antes, {tone:.5} durante (enviado 0.1)");
        let arrives = tone > 0.05 && tone > quiet * 4.0;
        println!(
            "{}",
            if arrives {
                "EL FILTRO FUNCIONA"
            } else {
                "EL TONO NO LLEGA"
            }
        );
        Ok(if arrives { 0 } else { 2 })
    }

    pub fn modes() -> Result<i32, String> {
        use windows::Win32::{
            Media::Audio::{
                AUDCLNT_STREAMOPTIONS_NONE, AUDCLNT_STREAMOPTIONS_RAW,
                AudioCategory_Communications, AudioCategory_Other, AudioCategory_Speech,
            },
            System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
        };
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.map_err(|e| e.to_string())?;
        let (mut missing, mut broken) = (0, 0);
        for (name, category, options) in [
            ("normal", AudioCategory_Other, AUDCLNT_STREAMOPTIONS_NONE),
            (
                "normal sin filtros",
                AudioCategory_Other,
                AUDCLNT_STREAMOPTIONS_RAW,
            ),
            (
                "llamada",
                AudioCategory_Communications,
                AUDCLNT_STREAMOPTIONS_NONE,
            ),
            (
                "llamada sin filtros",
                AudioCategory_Communications,
                AUDCLNT_STREAMOPTIONS_RAW,
            ),
            ("dictado", AudioCategory_Speech, AUDCLNT_STREAMOPTIONS_NONE),
        ] {
            match unsafe { capture(category, options) } {
                // Se esperan 2 s: con menos de la mitad, el micrófono falla.
                Ok((samples, rate)) if samples.len() >= rate as usize => {
                    let tone = level(&samples[samples.len() / 2..], rate);
                    let arrives = tone > 0.05;
                    missing += i32::from(!arrives);
                    println!(
                        "{name}: {} muestras, tono {tone:.5}, {}",
                        samples.len(),
                        if arrives { "LLEGA" } else { "NO LLEGA" }
                    );
                }
                Ok((samples, _)) => {
                    broken += 1;
                    println!("{name}: solo {} muestras", samples.len());
                }
                Err(error) => {
                    broken += 1;
                    println!("{name}: no se puede abrir: {error}");
                }
            }
        }
        Ok(match (broken, missing) {
            (0, 0) => 0,
            (0, _) => 2,
            _ => 3,
        })
    }

    /// Graba 2 s del micrófono mientras envía el tono.
    unsafe fn capture(
        category: windows::Win32::Media::Audio::AUDIO_STREAM_CATEGORY,
        options: windows::Win32::Media::Audio::AUDCLNT_STREAMOPTIONS,
    ) -> Result<(Vec<f32>, u32), String> {
        use windows::Win32::{
            Media::Audio::{
                AUDCLNT_SHAREMODE_SHARED, AudioClientProperties, IAudioCaptureClient,
                IAudioClient2, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole,
            },
            System::Com::{CLSCTX_ALL, CoCreateInstance},
        };
        let text = |e: windows::core::Error| e.to_string();
        let link = soundpad_filtro::shared::for_soundpad().map_err(|e| format!("enlace: {e}"))?;
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(text)?;
            let device = devices
                .GetDefaultAudioEndpoint(eCapture, eConsole)
                .map_err(text)?;
            let client: IAudioClient2 = device.Activate(CLSCTX_ALL, None).map_err(text)?;
            let properties = AudioClientProperties {
                cbSize: size_of::<AudioClientProperties>() as u32,
                bIsOffload: false.into(),
                eCategory: category,
                Options: options,
            };
            client.SetClientProperties(&properties).map_err(text)?;
            let format = client.GetMixFormat().map_err(text)?;
            let (rate, channels) = ((*format).nSamplesPerSec, (*format).nChannels as usize);
            // El formato compartido de Windows siempre es f32.
            client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, format, None)
                .map_err(text)?;
            let reader: IAudioCaptureClient = client.GetService().map_err(text)?;
            client.Start().map_err(text)?;
            link.set_active(true);
            let start = Instant::now();
            let (mut written, mut samples) = (0usize, Vec::new());
            while start.elapsed() < Duration::from_secs(2) {
                let due = (start.elapsed().as_secs_f64() * RATE as f64) as usize + 1_920;
                let block: Vec<f32> = (written..due)
                    .map(|i| {
                        (std::f64::consts::TAU * FREQUENCY * i as f64 / RATE as f64).sin() as f32
                            * 0.1
                    })
                    .collect();
                link.write(&block);
                written = due;
                while reader.GetNextPacketSize().map_err(text)? > 0 {
                    let (mut data, mut frames, mut flags) = (null_mut(), 0, 0);
                    reader
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                        .map_err(text)?;
                    // 2 es AUDCLNT_BUFFERFLAGS_SILENT.
                    for i in 0..frames as usize {
                        let sample = *data.cast::<f32>().add(i * channels);
                        samples.push(if flags & 2 != 0 { 0.0 } else { sample });
                    }
                    reader.ReleaseBuffer(frames).map_err(text)?;
                }
                thread::sleep(Duration::from_millis(10));
            }
            link.set_active(false);
            let _ = client.Stop();
            Ok((samples, rate))
        }
    }

    /// Amplitud media del tono en tramos de 50 ms.
    fn level(samples: &[f32], rate: u32) -> f32 {
        let size = rate as usize / 20;
        let levels: Vec<f64> = samples
            .chunks_exact(size)
            .map(|chunk| {
                let (mut re, mut im) = (0.0, 0.0);
                for (i, sample) in chunk.iter().enumerate() {
                    let angle = std::f64::consts::TAU * FREQUENCY * i as f64 / rate as f64;
                    re += *sample as f64 * angle.cos();
                    im += *sample as f64 * angle.sin();
                }
                2.0 * re.hypot(im) / size as f64
            })
            .collect();
        (levels.iter().sum::<f64>() / levels.len().max(1) as f64) as f32
    }
}
