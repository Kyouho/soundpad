//! Controla el audio, los atajos y los ajustes en su propio hilo. La ventana le
//! envía eventos y recibe copias del estado para mostrar.

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

use soundpad_core::{
    hotkey::Hotkey,
    library::{Library, MAX_MIC_VOLUME, MAX_SOUND_VOLUME},
    mixer::loudness,
};

use super::{
    engine::{self, Engine, StartError},
    filter,
    hotkeys::Hotkeys,
    mic_level::MicLevel,
};

const RETRY: Duration = Duration::from_secs(2);
/// Espera tras mover un volumen antes de guardarlo.
const SAVE_DELAY: Duration = Duration::from_millis(700);

/// Los sonidos se identifican por el nombre de su archivo.
pub enum Event {
    Play(String),
    Stop,
    Add(Vec<PathBuf>),
    Remove(String),
    SoundVolume(String, f32),
    Volume(f32),
    MicVolume(f32),
    MonitorVolume(f32),
    Monitor(bool),
    ProtectMic(bool),
    MicLevel(f32),
    /// Otro programa cambió el volumen del micrófono en Windows.
    MicLevelChanged,
    RefreshMics,
    Mic(String),
    StartCapture(Target),
    CancelCapture,
    ClearHotkey(Target),
    /// Combinación pulsada mientras se asigna un atajo.
    Captured(Hotkey),
    /// Posición del atajo global pulsado.
    Pressed(usize),
    /// Se desconectó el micrófono o el cable.
    DeviceLost,
    /// Cambió la salida por la que se oyen los sonidos.
    MonitorChanged,
    /// Poner los sonidos en el propio micrófono.
    InstallFilter,
    RemoveFilter,
    FilterChanged(Result<String, String>),
    /// Reiniciar para instalar la versión nueva.
    Update,
    Quit,
}

#[derive(Clone, PartialEq)]
pub enum Target {
    Stop,
    Sound(String),
}

/// Lo que muestra la ventana.
#[derive(Default)]
pub struct View {
    pub sounds: Vec<SoundView>,
    pub connected: bool,
    pub problem: String,
    /// Se arregla poniendo el filtro en el micrófono.
    pub needs_filter: bool,
    /// Se está poniendo o quitando el filtro.
    pub busy: bool,
    pub monitor_problem: String,
    pub mic: String,
    /// Los sonidos salen por el propio micrófono, sin elegir nada.
    pub filter: bool,
    pub stop_hotkey: String,
    pub stop_hotkey_rejected: bool,
    pub capturing: Option<Target>,
}

pub struct SoundView {
    pub id: String,
    pub name: String,
    pub hotkey: String,
    pub hotkey_rejected: bool,
    pub volume: u8,
    pub playing: bool,
}

pub trait Screen {
    fn show(&self, view: View);
    /// Sonidos que se oyen ahora mismo.
    fn playing(&self, ids: Vec<String>);
    fn notice(&self, message: String);
    fn mics(&self, names: Vec<String>);
    /// Cierra la ventana para volver a abrirla en la versión nueva.
    fn restart(&self);
}

pub struct App<S> {
    library: Library,
    screen: S,
    hotkeys: Hotkeys,
    /// Qué hace cada atajo registrado y si Windows lo rechazó.
    registered: Vec<(Target, bool)>,
    capturing: Option<Target>,
    engine: Option<Engine>,
    /// Cuándo termina cada sonido que está sonando.
    playing: HashMap<String, Instant>,
    /// Presente mientras se protege el volumen del micrófono.
    mic_level: Option<MicLevel>,
    problem: Option<StartError>,
    filter_state: filter::State,
    /// Mientras se cambia el filtro no se puede tocar el audio.
    busy: bool,
    unsaved: bool,
    events: Sender<Event>,
}

impl<S: Screen> App<S> {
    pub fn new(library: Library, screen: S, events: Sender<Event>) -> Self {
        let keys = events.clone();
        Self {
            library,
            screen,
            hotkeys: Hotkeys::new(move |id| {
                let _ = keys.send(Event::Pressed(id));
            }),
            registered: Vec::new(),
            capturing: None,
            engine: None,
            playing: HashMap::new(),
            mic_level: None,
            problem: None,
            filter_state: filter::State::Ready,
            busy: false,
            unsaved: false,
            events,
        }
    }

    pub fn run(mut self, incoming: Receiver<Event>) {
        self.register_hotkeys();
        self.connect();
        self.hold_mic_level();
        self.show();
        loop {
            // Con todo conectado y guardado, duerme hasta el próximo evento.
            let now = Instant::now();
            let wait = [
                self.unsaved.then_some(SAVE_DELAY),
                (self.engine.is_none() && !self.busy).then_some(RETRY),
                self.mic_level_pending().then_some(RETRY),
                self.playing.values().min().map(|end| *end - now),
            ];
            let event = match wait.into_iter().flatten().min() {
                Some(wait) => incoming.recv_timeout(wait),
                None => incoming.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            self.drop_finished();
            match event {
                Ok(Event::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(event) => {
                    if let Err(error) = self.handle(event) {
                        self.screen.notice(sentence(&error));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.unsaved {
                        self.save();
                    }
                    if self.engine.is_none() && !self.busy {
                        self.connect();
                        self.show();
                    }
                    if self.mic_level_pending() {
                        self.hold_mic_level();
                    }
                }
            }
        }
        if self.unsaved {
            self.save();
        }
    }

    fn handle(&mut self, event: Event) -> Result<(), String> {
        match event {
            Event::Play(id) => self.play(&id)?,
            Event::Stop => self.stop(),
            Event::Add(paths) => self.add(paths),
            Event::Remove(id) => {
                let result = self.index(&id).and_then(|i| self.library.remove(i));
                self.register_hotkeys();
                self.show();
                result?;
            }
            // Los volúmenes ya se ven en la ventana: no hace falta reenviarlos.
            Event::SoundVolume(id, volume) => {
                let index = self.index(&id)?;
                let volume = (volume as u8).min(MAX_SOUND_VOLUME);
                self.library.settings.sounds[index].volume = volume;
                if self.playing.contains_key(&id)
                    && let Some(engine) = &mut self.engine
                {
                    engine.set_gain(sound_key(&id), loudness(volume.into()));
                }
                self.unsaved = true;
            }
            Event::Volume(volume) => {
                self.library.settings.volume = (volume as u8).min(100);
                self.apply_volumes();
            }
            Event::MicVolume(volume) => {
                self.library.settings.mic_volume = (volume as u16).min(MAX_MIC_VOLUME);
                self.apply_volumes();
            }
            Event::MonitorVolume(volume) => {
                self.library.settings.monitor_volume = (volume as u8).min(100);
                self.apply_volumes();
            }
            Event::Monitor(on) => {
                self.library.settings.monitor = on;
                self.unsaved = true;
                self.refresh_monitor();
            }
            Event::ProtectMic(on) => {
                self.library.settings.protect_mic = on;
                self.unsaved = true;
                self.hold_mic_level();
            }
            Event::MicLevel(level) => {
                self.library.settings.mic_level = (level as u8).min(100);
                self.unsaved = true;
                self.hold_mic_level();
            }
            Event::MicLevelChanged => self.hold_mic_level(),
            Event::RefreshMics => self.screen.mics(engine::mic_names()),
            Event::Mic(name) => {
                self.library.settings.mic = Some(name);
                self.engine = None;
                self.set_playing(HashMap::new());
                self.connect();
                self.show();
                self.library.save()?;
            }
            Event::StartCapture(target) => {
                self.capturing = Some(target);
                // Si no, los atajos actuales no llegarían a la ventana.
                self.hotkeys.set(Vec::new());
                self.show();
            }
            Event::CancelCapture => self.end_capture(),
            Event::ClearHotkey(target) => {
                let result = self.assign(&target, None);
                self.end_capture();
                result?;
            }
            Event::Pressed(id) => match self.registered.get(id).cloned() {
                Some((Target::Sound(sound), _)) => self.play(&sound)?,
                Some((Target::Stop, _)) => self.stop(),
                None => {}
            },
            Event::Captured(hotkey) => {
                // Una tecla puede llegar justo después de cancelar.
                let Some(target) = self.capturing.clone() else {
                    return Ok(());
                };
                // Si no sirve, avisa y sigue esperando otra combinación.
                let hotkey = hotkey.checked()?;
                self.assign(&target, Some(hotkey))?;
                self.end_capture();
                if self.registered.contains(&(target, true)) {
                    return Err("ese atajo ya lo usa otro programa. Prueba con otro".into());
                }
            }
            Event::DeviceLost => {
                if self.engine.take().is_some() {
                    self.set_playing(HashMap::new());
                    self.connect();
                    self.show();
                }
            }
            Event::MonitorChanged => self.refresh_monitor(),
            Event::InstallFilter => self.change_filter(filter::install),
            Event::RemoveFilter => self.change_filter(filter::remove),
            Event::FilterChanged(result) => {
                self.busy = false;
                self.connect();
                self.hold_mic_level();
                self.show();
                self.screen.notice(result?);
            }
            Event::Update => {
                if self.busy {
                    return Err("espera a que termine el cambio en el micrófono".into());
                }
                if !self.playing.is_empty() {
                    return Err("espera a que termine el sonido, o detenlo, para actualizar".into());
                }
                self.screen.restart();
            }
            Event::Quit => {}
        }
        Ok(())
    }

    fn index(&self, id: &str) -> Result<usize, String> {
        self.library
            .position(id)
            .ok_or_else(|| "ese sonido ya no está en la lista".into())
    }

    /// Suelta el audio, hace el cambio en otro hilo y avisa al terminar.
    fn change_filter(&mut self, change: fn() -> Result<String, String>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.engine = None;
        self.mic_level = None;
        self.set_playing(HashMap::new());
        self.show();
        let events = self.events.clone();
        thread::spawn(move || {
            let _ = events.send(Event::FilterChanged(change()));
        });
    }

    fn connect(&mut self) {
        if self.busy {
            return;
        }
        match Engine::start(&self.library.settings, self.events.clone()) {
            Ok(engine) => {
                // Lo recuerda por si luego CABLE Output pasa a ser el predeterminado.
                if self.library.settings.mic.is_none() {
                    self.library.settings.mic = engine.mic_name.clone();
                    self.unsaved |= engine.mic_name.is_some();
                }
                self.engine = Some(engine);
                self.problem = None;
                self.filter_state = if self.uses_filter() {
                    filter::state()
                } else {
                    filter::State::Ready
                };
            }
            Err(error) => self.problem = Some(error),
        }
    }

    /// Falta conectar con el volumen del micrófono, por ejemplo tras reiniciarse
    /// el audio de Windows.
    fn mic_level_pending(&self) -> bool {
        self.library.settings.protect_mic && self.uses_filter() && self.mic_level.is_none()
    }

    /// Con VB-CABLE los programas no usan el micrófono real.
    fn uses_filter(&self) -> bool {
        self.engine.as_ref().is_some_and(|e| e.mic_name.is_none())
    }

    fn hold_mic_level(&mut self) {
        if !self.library.settings.protect_mic || !self.uses_filter() {
            self.mic_level = None;
            return;
        }
        if self.mic_level.is_none() {
            self.mic_level = MicLevel::watch(self.events.clone()).ok();
        }
        let percent = self.library.settings.mic_level;
        if self
            .mic_level
            .as_ref()
            .is_some_and(|l| l.set(percent).is_err())
        {
            self.mic_level = None;
        }
    }

    fn play(&mut self, id: &str) -> Result<(), String> {
        let index = self.index(id)?;
        let Some(engine) = &mut self.engine else {
            return Err("todavía no hay audio".into());
        };
        let (sound, gain) = self.library.sound(index)?;
        if engine.monitor_error.is_some() {
            engine.refresh_monitor(&self.library.settings);
        }
        let end = Instant::now() + sound.duration();
        engine.play(sound_key(id), sound, gain);
        let mut playing = self.playing.clone();
        playing.insert(id.to_owned(), end);
        self.set_playing(playing);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.stop_all();
        }
        self.set_playing(HashMap::new());
    }

    fn drop_finished(&mut self) {
        let now = Instant::now();
        if self.playing.values().any(|end| *end <= now) {
            let mut playing = self.playing.clone();
            playing.retain(|_, end| *end > now);
            self.set_playing(playing);
        }
    }

    fn set_playing(&mut self, playing: HashMap<String, Instant>) {
        self.playing = playing;
        self.screen.playing(self.playing.keys().cloned().collect());
    }

    fn add(&mut self, paths: Vec<PathBuf>) {
        let mut added = 0;
        let mut failure = None;
        for path in paths {
            match self.library.add(&path) {
                Ok(_) => added += 1,
                Err(error) => {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    failure = Some(format!(
                        "No pude añadir \"{}\": {error}.",
                        name.to_string_lossy()
                    ));
                }
            }
        }
        if added > 0 {
            self.register_hotkeys();
            self.show();
        }
        if let Some(failure) = failure {
            self.screen.notice(failure);
        }
    }

    fn apply_volumes(&mut self) {
        let settings = &self.library.settings;
        if let Some(engine) = &self.engine {
            engine.set_volume(settings.volume);
            engine.set_mic_volume(settings.mic_volume);
            engine.set_monitor_volume(settings.monitor_volume);
        }
        self.unsaved = true;
    }

    fn refresh_monitor(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.refresh_monitor(&self.library.settings);
        }
        self.show();
    }

    fn assign(&mut self, target: &Target, hotkey: Option<Hotkey>) -> Result<(), String> {
        match target {
            Target::Stop => self.library.set_stop_hotkey(hotkey),
            Target::Sound(id) => {
                let index = self.index(id)?;
                self.library.set_hotkey(index, hotkey)
            }
        }
    }

    fn end_capture(&mut self) {
        if self.capturing.take().is_some() {
            self.register_hotkeys();
            self.show();
        }
    }

    fn register_hotkeys(&mut self) {
        let settings = &self.library.settings;
        let sounds = settings.sounds.iter();
        let (targets, hotkeys): (Vec<_>, Vec<_>) = sounds
            .filter_map(|s| Some((Target::Sound(s.file.clone()), s.hotkey?)))
            .chain(settings.stop_hotkey.map(|hotkey| (Target::Stop, hotkey)))
            .unzip();
        self.capturing = None;
        let rejected = self.hotkeys.set(hotkeys);
        self.registered = targets
            .into_iter()
            .enumerate()
            .map(|(i, target)| (target, rejected.contains(&i)))
            .collect();
    }

    fn save(&mut self) {
        self.unsaved = false;
        if let Err(error) = self.library.save() {
            self.screen.notice(sentence(&error));
        }
    }

    fn show(&self) {
        let settings = &self.library.settings;
        let rejected = |target: Target| self.registered.contains(&(target, true));
        let text = |hotkey: Option<Hotkey>| hotkey.map(|h| h.to_string()).unwrap_or_default();
        let engine = self.engine.as_ref();
        self.screen.show(View {
            sounds: settings
                .sounds
                .iter()
                .map(|sound| SoundView {
                    id: sound.file.clone(),
                    name: sound.name.clone(),
                    hotkey: text(sound.hotkey),
                    hotkey_rejected: rejected(Target::Sound(sound.file.clone())),
                    volume: sound.volume,
                    playing: self.playing.contains_key(&sound.file),
                })
                .collect(),
            connected: engine.is_some(),
            problem: match (&self.problem, self.filter_state) {
                _ if self.busy => "Cambiando tu micrófono. Puede tardar un minuto, y el \
                                   sonido del PC se corta unos segundos."
                    .into(),
                (Some(StartError::Inactive), _) => {
                    "Actívalo en tu micrófono para que los demás oigan tus sonidos.".into()
                }
                (Some(StartError::Other(error)), _) => sentence(error),
                (None, filter::State::OtherMic) => {
                    "Cambiaste de micrófono. Actívalo también en el que usas ahora.".into()
                }
                (None, filter::State::Lost) => {
                    "Windows quitó el soundpad de tu micrófono. Vuelve a activarlo.".into()
                }
                (None, filter::State::Ready) => String::new(),
            },
            needs_filter: !self.busy
                && (matches!(self.problem, Some(StartError::Inactive))
                    || self.problem.is_none() && self.filter_state != filter::State::Ready),
            busy: self.busy,
            monitor_problem: engine
                .and_then(|e| e.monitor_error.as_deref())
                .map(sentence)
                .unwrap_or_default(),
            mic: engine.and_then(|e| e.mic_name.clone()).unwrap_or_default(),
            filter: self.uses_filter(),
            stop_hotkey: text(settings.stop_hotkey),
            stop_hotkey_rejected: rejected(Target::Stop),
            capturing: self.capturing.clone(),
        });
    }
}

/// Número que identifica un sonido en el hilo de audio.
fn sound_key(id: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

/// Primera letra en mayúscula y punto final.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let mut sentence: String = chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    sentence.push('.');
    sentence
}
