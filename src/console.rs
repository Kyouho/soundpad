//! Consola provisional para probar todas las funciones.

use std::{
    fmt::Display,
    io::{self, Write},
    path::{Path, PathBuf},
    str::FromStr,
    sync::{
        atomic::Ordering::Relaxed,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::Duration,
};

use soundpad_core::{
    hotkey::Hotkey,
    library::{Library, MAX_SOUND_VOLUME},
    sound,
};

use crate::{
    Event,
    windows::{
        engine::{self, Engine},
        hotkeys::Hotkeys,
        instance,
    },
};

const RETRY: Duration = Duration::from_secs(2);

const HELP: &str = "
  Arrastra un audio a esta ventana y pulsa Enter para añadirlo.

  3              reproducir el sonido 3
  s              detener todo
  v 80           volumen de los sonidos para los demás
  v 3 120        volumen solo del sonido 3 (hasta 200)
  mv 200         volumen de tu voz (hasta 400)
  o              escucharte: activar o desactivar
  o 50           volumen con el que te escuchas
  t 3 Ctrl+Alt+R cambiar el atajo del sonido 3 (\"t 3 no\" lo quita)
  b 3            borrar el sonido 3 de la lista
  m              elegir el micrófono
  l              ver la lista
  e              ver el estado
  q              salir
";

pub fn run() -> Result<(), String> {
    println!("Soundpad {}\n", env!("CARGO_PKG_VERSION"));
    if !instance::claim() {
        return Err("ya hay un soundpad abierto".into());
    }
    let data = std::env::var_os("APPDATA").ok_or("no encuentro la carpeta APPDATA")?;
    let (library, damaged) = Library::open(PathBuf::from(data).join("Soundpad"))?;
    if damaged {
        println!("Los ajustes estaban dañados. Empiezo de cero y dejé copia en config.json.bak.");
    }

    let (events, incoming) = channel();
    let pressed = events.clone();
    let hotkeys = Hotkeys::new(move |id| {
        let _ = pressed.send(Event::Hotkey(id));
    });
    let mut app = App {
        library,
        hotkeys,
        hotkey_sounds: Vec::new(),
        engine: None,
        engine_error: None,
        events: events.clone(),
    };
    for path in std::env::args_os().skip(1) {
        app.add(Path::new(&path));
    }
    app.register_hotkeys();
    app.connect();
    app.print_list();
    println!("{HELP}");

    thread::spawn(move || read_lines(events));
    app.run(incoming);
    Ok(())
}

fn read_lines(events: Sender<Event>) {
    for line in io::stdin().lines() {
        let Ok(line) = line else { break };
        if events.send(Event::Line(line)).is_err() {
            return;
        }
    }
    let _ = events.send(Event::InputClosed);
}

struct App {
    library: Library,
    hotkeys: Hotkeys,
    /// Qué hace cada atajo registrado: un sonido, o `None` para detener todo.
    hotkey_sounds: Vec<Option<usize>>,
    engine: Option<Engine>,
    engine_error: Option<String>,
    events: Sender<Event>,
}

impl App {
    fn run(&mut self, incoming: Receiver<Event>) {
        loop {
            print!("> ");
            let _ = io::stdout().flush();
            let event = loop {
                if self.engine.is_some() {
                    match incoming.recv() {
                        Ok(event) => break event,
                        Err(_) => return,
                    }
                }
                match incoming.recv_timeout(RETRY) {
                    Ok(event) => break event,
                    Err(RecvTimeoutError::Timeout) => self.connect(),
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            match event {
                Event::Line(line) => {
                    if !self.command(line.trim()) {
                        return;
                    }
                }
                Event::InputClosed => return,
                Event::Hotkey(id) => match self.hotkey_sounds.get(id) {
                    Some(Some(index)) => self.play(*index),
                    Some(None) => self.stop(),
                    None => {}
                },
                Event::DeviceLost => {
                    if self.engine.take().is_some() {
                        println!("\nSe desconectó un dispositivo de audio. Reconectando...");
                        self.connect();
                    }
                }
                Event::MonitorChanged => {
                    if let Some(engine) = &mut self.engine {
                        engine.refresh_monitor(&self.library.settings);
                    }
                }
            }
        }
    }

    /// Devuelve `false` para salir.
    fn command(&mut self, line: &str) -> bool {
        let dropped = line.trim_matches('"');
        if Path::new(dropped).is_file() {
            self.add(Path::new(dropped));
            self.register_hotkeys();
            return true;
        }
        let mut words = line.split_whitespace();
        let command = words.next().unwrap_or("").to_lowercase();
        let args: Vec<&str> = words.collect();
        let result = match (command.as_str(), args.as_slice()) {
            ("", _) => Ok(()),
            ("s", []) => {
                self.stop();
                Ok(())
            }
            ("v", [volume]) => self.set_volume(volume),
            ("v", [sound, volume]) => self.set_sound_volume(sound, volume),
            ("mv", [volume]) => self.set_mic_volume(volume),
            ("o", []) => self.set_monitor(None),
            ("o", [volume]) => self.set_monitor(Some(volume)),
            ("t", [sound, keys @ ..]) if !keys.is_empty() => self.set_hotkey(sound, &keys.concat()),
            ("b", [sound]) => self.remove(sound),
            ("m", _) => self.choose_mic(args.first().copied()),
            ("l", []) => {
                self.print_list();
                Ok(())
            }
            ("e", []) => {
                self.print_status();
                Ok(())
            }
            ("q", []) => return false,
            (number, []) if number.parse::<usize>().is_ok() => {
                index(number).map(|index| self.play(index))
            }
            _ => {
                println!("{HELP}");
                Ok(())
            }
        };
        if let Err(error) = result {
            println!("{}.", capitalize(&error));
        }
        true
    }

    fn connect(&mut self) {
        match Engine::start(&self.library.settings, self.events.clone()) {
            Ok(engine) => {
                println!("\nConectado. Micrófono: {}.", engine.mic_name);
                println!("En Discord o en el juego, elige \"CABLE Output\" como micrófono.");
                if let Some(error) = &engine.monitor_error {
                    println!("No te oirás los sonidos: {error}.");
                }
                self.engine = Some(engine);
                self.engine_error = None;
            }
            Err(error) => {
                // Se reintenta cada pocos segundos; solo avisa si cambia el motivo.
                if self.engine_error.as_ref() != Some(&error) {
                    println!("\nSin audio: {error}. Sigo intentándolo.");
                    self.engine_error = Some(error);
                }
            }
        }
    }

    fn add(&mut self, path: &Path) {
        match self.library.add(path) {
            Ok(index) => {
                let entry = &self.library.settings.sounds[index];
                let hotkey = entry.hotkey.map_or("sin atajo".into(), |h| h.to_string());
                println!("Añadido: {}. {} ({hotkey}).", index + 1, entry.name);
            }
            Err(error) => {
                println!("No pude añadir {}: {error}.", path.display());
                println!("Formatos: {}.", sound::EXTENSIONS.join(", "));
            }
        }
    }

    fn play(&mut self, index: usize) {
        let Some(engine) = &mut self.engine else {
            println!("Sin audio todavía.");
            return;
        };
        match self.library.sound(index) {
            Ok((sound, gain)) => {
                if engine.monitor_error.is_some() {
                    engine.refresh_monitor(&self.library.settings);
                }
                engine.play(sound, gain);
            }
            Err(error) => println!("No pude reproducirlo: {error}."),
        }
    }

    fn stop(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.stop_all();
        }
    }

    fn set_volume(&mut self, volume: &str) -> Result<(), String> {
        let volume = percent(volume, 100)?;
        self.library.settings.volume = volume;
        if let Some(engine) = &self.engine {
            engine.set_volume(volume);
        }
        println!("Volumen para los demás: {volume} %.");
        self.library.save()
    }

    fn set_mic_volume(&mut self, volume: &str) -> Result<(), String> {
        let volume = percent(volume, 400)?;
        self.library.settings.mic_volume = volume;
        if let Some(engine) = &self.engine {
            engine.set_mic_volume(volume);
        }
        println!("Volumen de tu voz: {volume} %.");
        self.library.save()
    }

    fn set_sound_volume(&mut self, sound: &str, volume: &str) -> Result<(), String> {
        let index = index(sound)?;
        let volume = percent(volume, MAX_SOUND_VOLUME)?;
        self.library.entry(index)?;
        let entry = &mut self.library.settings.sounds[index];
        entry.volume = volume;
        println!(
            "{}: {volume} %. Se aplica la próxima vez que suene.",
            entry.name
        );
        self.library.save()
    }

    fn set_monitor(&mut self, volume: Option<&str>) -> Result<(), String> {
        let was_on = self.library.settings.monitor;
        match volume {
            Some(volume) => {
                self.library.settings.monitor_volume = percent(volume, 100)?;
                self.library.settings.monitor = true;
            }
            None => self.library.settings.monitor = !was_on,
        }
        let settings = &self.library.settings;
        if let Some(engine) = &mut self.engine {
            if settings.monitor != was_on {
                engine.refresh_monitor(settings);
            }
            engine.set_monitor_volume(settings.monitor_volume);
            if let Some(error) = &engine.monitor_error {
                println!("No te oirás los sonidos: {error}.");
            }
        }
        if settings.monitor {
            println!("Te escuchas al {} %.", settings.monitor_volume);
        } else {
            println!("Ya no te escuchas. Los demás sí oyen los sonidos.");
        }
        self.library.save()
    }

    fn set_hotkey(&mut self, sound: &str, keys: &str) -> Result<(), String> {
        let index = index(sound)?;
        let hotkey: Option<Hotkey> = match keys.to_lowercase().as_str() {
            "no" => None,
            _ => Some(keys.parse()?),
        };
        self.library.set_hotkey(index, hotkey)?;
        let name = &self.library.entry(index)?.name;
        match hotkey {
            Some(hotkey) => println!("{name}: {hotkey}."),
            None => println!("{name}: sin atajo."),
        }
        self.register_hotkeys();
        Ok(())
    }

    fn remove(&mut self, sound: &str) -> Result<(), String> {
        let entry = self.library.remove(index(sound)?)?;
        println!(
            "Borrado: {}. Tu archivo original sigue donde estaba.",
            entry.name
        );
        self.register_hotkeys();
        self.print_list();
        Ok(())
    }

    fn choose_mic(&mut self, choice: Option<&str>) -> Result<(), String> {
        let mut names = engine::mic_names();
        let Some(choice) = choice else {
            for (i, name) in names.iter().enumerate() {
                println!("  {}. {name}", i + 1);
            }
            println!("Escribe \"m\" y el número, por ejemplo: m 1");
            return Ok(());
        };
        let index = index(choice)?;
        if index >= names.len() {
            return Err("no hay un micrófono con ese número".into());
        }
        self.library.settings.mic = Some(names.swap_remove(index));
        self.engine = None;
        self.connect();
        self.library.save()
    }

    fn register_hotkeys(&mut self) {
        let settings = &self.library.settings;
        let sounds = settings.sounds.iter().enumerate();
        let (targets, hotkeys): (Vec<_>, Vec<_>) = sounds
            .filter_map(|(i, sound)| Some((Some(i), sound.hotkey?)))
            .chain(settings.stop_hotkey.map(|hotkey| (None, hotkey)))
            .unzip();
        for rejected in self.hotkeys.set(hotkeys.clone()) {
            println!(
                "El atajo {} no funcionará: ya lo usa otro programa.",
                hotkeys[rejected]
            );
        }
        self.hotkey_sounds = targets;
    }

    fn print_list(&self) {
        let settings = &self.library.settings;
        if settings.sounds.is_empty() {
            println!("\nTodavía no hay sonidos.");
            return;
        }
        println!("\nSonidos:");
        for (i, sound) in settings.sounds.iter().enumerate() {
            let hotkey = sound.hotkey.map_or("sin atajo".into(), |h| h.to_string());
            println!("  {}. {} [{hotkey}] {} %", i + 1, sound.name, sound.volume);
        }
        if let Some(hotkey) = settings.stop_hotkey {
            println!("  Detener todo [{hotkey}]");
        }
    }

    fn print_status(&self) {
        let settings = &self.library.settings;
        println!(
            "Sonidos: {} %. Tu voz: {} %. Te escuchas: {}.",
            settings.volume,
            settings.mic_volume,
            match settings.monitor {
                true => format!("sí, al {} %", settings.monitor_volume),
                false => "no".into(),
            }
        );
        let Some(engine) = &self.engine else {
            let error = self.engine_error.as_deref().unwrap_or("reconectando");
            println!("Sin audio: {error}.");
            return;
        };
        if let Some(error) = &engine.monitor_error {
            println!("No te oirás los sonidos: {error}.");
        }
        let stats = &engine.stats;
        let played = stats.played_ms.load(Relaxed);
        let underruns = stats.underruns.load(Relaxed);
        println!("Micrófono: {}.", engine.mic_name);
        println!(
            "Pico: {:.0} %. Voz en espera: {} ms (objetivo {} ms).",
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
}

/// Convierte el número que ve la persona en una posición.
fn index(text: &str) -> Result<usize, String> {
    match text.parse::<usize>() {
        Ok(n) if n > 0 => Ok(n - 1),
        _ => Err(format!("\"{text}\" no es un número de la lista")),
    }
}

fn percent<T: FromStr + PartialOrd + Display>(text: &str, max: T) -> Result<T, String> {
    text.trim_end_matches('%')
        .parse()
        .ok()
        .filter(|n| *n <= max)
        .ok_or_else(|| format!("el volumen va de 0 a {max}"))
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
