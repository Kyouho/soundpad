//! Prueba de audio del paso 1: micrófono + sonido hacia VB-CABLE.

#[cfg(not(windows))]
fn main() {
    eprintln!("Esta prueba solo funciona en Windows.");
}

#[cfg(windows)]
fn main() {
    if let Err(error) = app::run() {
        println!("\nNo se pudo continuar: {error}");
    }
    println!("\nPulsa Enter para cerrar.");
    let _ = std::io::stdin().read_line(&mut String::new());
}

#[cfg(windows)]
mod app {
    use std::{
        error::Error,
        io::{self, Write},
        path::Path,
        sync::atomic::Ordering::Relaxed,
    };

    use cpal::{
        Device, ErrorKind, StreamConfig,
        traits::{DeviceTrait, HostTrait, StreamTrait},
    };
    use soundpad::{
        cable, mic,
        mixer::{Command, Mixer},
        sound,
    };

    type Result<T> = std::result::Result<T, Box<dyn Error>>;

    pub fn run() -> Result<()> {
        println!("Soundpad: prueba de audio, versión 3\n");
        let host = cpal::default_host();

        let mut outputs: Vec<(String, Device)> =
            host.output_devices()?.map(|d| (name(&d), d)).collect();
        let names: Vec<&str> = outputs.iter().map(|(name, _)| name.as_str()).collect();
        let output = cable::find_input(&names).map(|i| outputs.swap_remove(i));
        let Some((output_name, output)) = output else {
            return Err("no encontré VB-CABLE. Instálalo desde \
                https://vb-audio.com/Cable/, reinicia el PC y vuelve a abrir la prueba."
                .into());
        };

        let default_id = host.default_input_device().and_then(|d| d.id().ok());
        // El propio cable no sirve como micrófono: se realimentaría.
        let mics: Vec<(String, Device)> = host
            .input_devices()?
            .map(|d| (name(&d), d))
            .filter(|(name, _)| !name.to_lowercase().contains("vb-audio"))
            .collect();
        if mics.is_empty() {
            return Err("no encontré ningún micrófono.".into());
        }
        let default = mics
            .iter()
            .position(|(_, d)| default_id.is_some() && d.id().ok() == default_id)
            .unwrap_or(0);
        println!("Micrófonos:");
        for (i, (name, _)) in mics.iter().enumerate() {
            println!("  {}. {name}", i + 1);
        }
        let chosen = loop {
            let answer = ask(&format!("Número del micrófono [{}]: ", default + 1))?;
            match answer.as_deref() {
                None => return Ok(()),
                Some("") => break default,
                Some(text) => match text.parse::<usize>() {
                    Ok(n) if (1..=mics.len()).contains(&n) => break n - 1,
                    _ => println!("Escribe un número de la lista."),
                },
            }
        };
        let (mic_name, mic_device) = &mics[chosen];

        let mic_config: StreamConfig = mic_device.default_input_config()?.into();
        let out_config: StreamConfig = output.default_output_config()?.into();

        let sound = match std::env::args_os().nth(1) {
            Some(path) => sound::load_wav(Path::new(&path), out_config.sample_rate)
                .map_err(|e| format!("no pude leer el WAV: {e}"))?,
            None => sound::chime(out_config.sample_rate),
        };

        let (mut writer, reader, stats) = mic::bridge(
            mic_config.sample_rate,
            mic_config.channels,
            out_config.sample_rate,
        );
        let (mut mixer, mut commands) = Mixer::new(reader, out_config.channels);

        let input_stream = mic_device
            .build_input_stream(
                mic_config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| writer.write(data),
                |e| report("micrófono", e),
                None,
            )
            .map_err(|e| mic_error(&e))?;
        let output_stream = output.build_output_stream(
            out_config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| mixer.render(data),
            |e| report("salida", e),
            None,
        )?;
        output_stream.play()?;
        input_stream.play().map_err(|e| mic_error(&e))?;

        println!("\nMicrófono: {mic_name} ({} Hz)", mic_config.sample_rate);
        println!("Salida:    {output_name} ({} Hz)", out_config.sample_rate);
        println!("\nEn Discord elige \"CABLE Output\" como dispositivo de entrada.");
        println!("\n  Enter      reproducir el sonido");
        println!("  s + Enter  detener los sonidos");
        println!("  e + Enter  ver el estado");
        println!("  q + Enter  salir\n");

        while let Some(line) = ask("> ")? {
            match line.to_lowercase().as_str() {
                "" => {
                    let _ = commands.push(Command::Play(sound.clone()));
                }
                "s" => {
                    let _ = commands.push(Command::StopAll);
                }
                "e" => print_status(&stats),
                "q" => break,
                _ => println!("Usa Enter, s, e o q."),
            }
        }
        Ok(())
    }

    fn print_status(stats: &mic::Stats) {
        let played = stats.played_ms.load(Relaxed);
        let underruns = stats.underruns.load(Relaxed);
        println!(
            "Pico del micrófono: {:.0} %. Voz en espera: {} ms (objetivo {} ms).",
            stats.take_peak() * 100.0,
            stats.buffered_us.load(Relaxed) / 1000,
            stats.target_ms.load(Relaxed),
        );
        print!("Cortes: {underruns} en {} s", played / 1000);
        if underruns > 0 {
            let ago = played.saturating_sub(stats.last_underrun_ms.load(Relaxed));
            print!(", el último hace {} s", ago / 1000);
        }
        println!(
            ". Saltos: {}. Mayor espera del micrófono: {} ms.",
            stats.skips.load(Relaxed),
            stats.max_gap_us.load(Relaxed) / 1000,
        );
    }

    fn name(device: &Device) -> String {
        device
            .description()
            .map(|d| d.name().to_owned())
            .unwrap_or_else(|_| "(sin nombre)".to_owned())
    }

    /// `None` cuando se cierra la entrada.
    fn ask(prompt: &str) -> io::Result<Option<String>> {
        print!("{prompt}");
        io::stdout().flush()?;
        let mut line = String::new();
        let read = io::stdin().read_line(&mut line)?;
        Ok((read > 0).then(|| line.trim().to_owned()))
    }

    fn mic_error(error: &cpal::Error) -> String {
        if error.kind() == ErrorKind::PermissionDenied {
            "Windows bloqueó el micrófono. Actívalo en Configuración > Privacidad y \
             seguridad > Micrófono, incluida la opción para aplicaciones de escritorio."
                .to_owned()
        } else {
            format!("falló el micrófono: {error}")
        }
    }

    fn report(source: &str, error: cpal::Error) {
        match error.kind() {
            ErrorKind::Xrun => {}
            ErrorKind::RealtimeDenied => {
                eprintln!("\nWindows no dio prioridad al audio ({source}); podría haber cortes.")
            }
            ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => eprintln!(
                "\nSe desconectó o cambió el dispositivo ({source}). Cierra y abre la prueba."
            ),
            _ => eprintln!("\nError de audio ({source}): {error}"),
        }
    }
}
