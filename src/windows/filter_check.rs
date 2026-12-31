//! Mide si los sonidos llegan por el micrófono, sin guardar ni mostrar la voz.
//!
//! Abre el micrófono predeterminado de todas las formas en que lo hacen los
//! programas, incluida la que pide audio sin filtros, mientras envía un tono.

use std::{
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};

use soundpad_core::link::RATE;

const FREQUENCY: f64 = 1_000.0;

/// 0 si llega en todas, 2 si falta en alguna y 3 si el micrófono falla.
pub fn modes() -> Result<i32, String> {
    use windows::Win32::{
        Media::Audio::{
            AUDCLNT_STREAMOPTIONS_NONE, AUDCLNT_STREAMOPTIONS_RAW, AudioCategory_Communications,
            AudioCategory_Other, AudioCategory_Speech,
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
            AUDCLNT_SHAREMODE_SHARED, AudioClientProperties, IAudioCaptureClient, IAudioClient2,
            IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole,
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
                    (std::f64::consts::TAU * FREQUENCY * i as f64 / RATE as f64).sin() as f32 * 0.1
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
