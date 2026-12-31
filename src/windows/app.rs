//! Controla el audio, los atajos y los ajustes en su propio hilo. La ventana le
//! envía eventos y recibe copias del estado para mostrar.

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use soundpad_core::{
    hotkey::Hotkey,
    lang,
    library::{Library, MAX_SOUND_VOLUME},
    links::{Found, Links},
    mixer::loudness,
    say,
    sound::Sound,
};

use super::{
    engine::{Engine, Preview, StartError},
    filter,
    hotkeys::Hotkeys,
    job,
    mic_level::MicLevel,
};

const RETRY: Duration = Duration::from_secs(2);
/// Espera tras mover un volumen antes de guardarlo.
const SAVE_DELAY: Duration = Duration::from_millis(700);
/// Barras con las que el editor dibuja la onda.
const WAVE_BARS: usize = 128;

/// Los sonidos se identifican por el nombre de su archivo.
pub enum Event {
    Play(String),
    Stop,
    /// Pausar lo que suena; si ya todo está en pausa, seguir.
    Pause,
    Add(Vec<PathBuf>),
    /// Bajar el sonido de un link. Lo segundo es el nombre, que puede ir vacío.
    AddLink(String, String),
    CancelLink,
    LinkStatus(Arc<AtomicBool>, String),
    LinkDone(Arc<AtomicBool>, Result<Found, String>),
    Remove(String),
    /// Abrir el editor de un sonido.
    Edit(String),
    /// Oír en los auriculares el trozo entre esos milisegundos.
    Preview(u32, u32),
    StopPreview,
    /// Guardar el trozo elegido y cerrar el editor.
    SaveEdit(u32, u32),
    CloseEdit,
    SoundVolume(String, f32),
    Volume(f32),
    MonitorVolume(f32),
    Monitor(bool),
    Dark(bool),
    English(bool),
    ProtectMic(bool),
    MicLevel(f32),
    /// Otro programa cambió el volumen del micrófono en Windows.
    MicLevelChanged,
    StartCapture(Target),
    CancelCapture,
    ClearHotkey(Target),
    /// Combinación pulsada mientras se asigna un atajo.
    Captured(Hotkey),
    /// Posición del atajo global pulsado.
    Pressed(usize),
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
    Pause,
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
    pub stop_hotkey: String,
    pub stop_hotkey_rejected: bool,
    pub pause_hotkey: String,
    pub pause_hotkey_rejected: bool,
    pub capturing: Option<Target>,
}

pub struct SoundView {
    pub id: String,
    pub name: String,
    pub hotkey: String,
    pub hotkey_rejected: bool,
    pub volume: u8,
    pub playing: bool,
    pub paused: bool,
}

/// Hasta cuándo suena un sonido.
#[derive(Clone, Copy)]
enum Playing {
    Until(Instant),
    /// En pausa, con lo que le falta.
    Paused(Duration),
}

impl Playing {
    fn end(self) -> Option<Instant> {
        match self {
            Self::Until(end) => Some(end),
            Self::Paused(_) => None,
        }
    }
}

/// Cómo va la descarga de un link.
pub enum Link {
    Working(String),
    Failed(String),
    Added,
}

/// Cómo va el editor.
pub enum Edit {
    Ready {
        id: String,
        /// Altura de la onda, de 0 a 1.
        peaks: Vec<f32>,
        /// En milisegundos, como el principio y el final.
        length: u32,
        start: u32,
        end: u32,
    },
    Failed(String),
    Saved,
}

pub trait Screen {
    fn show(&self, view: View);
    /// Sonidos que están sonando, y si están en pausa.
    fn playing(&self, sounds: Vec<(String, bool)>);
    fn notice(&self, message: String);
    fn link(&self, state: Link);
    fn edit(&self, state: Edit);
    /// Cierra la ventana para volver a abrirla en la versión nueva.
    fn restart(&self);
}

/// El sonido abierto en el editor.
struct Editing {
    id: String,
    whole: Sound,
    preview: Option<Preview>,
}

pub struct App<S> {
    library: Library,
    screen: S,
    hotkeys: Hotkeys,
    /// Qué hace cada atajo registrado y si Windows lo rechazó.
    registered: Vec<(Target, bool)>,
    capturing: Option<Target>,
    engine: Option<Engine>,
    playing: HashMap<String, Playing>,
    /// Presente mientras se protege el volumen del micrófono.
    mic_level: Option<MicLevel>,
    problem: Option<StartError>,
    filter_state: filter::State,
    /// Mientras se cambia el filtro no se puede tocar el audio.
    busy: bool,
    unsaved: bool,
    links: Arc<Links>,
    /// Señal para cancelar la descarga en curso, y el nombre que tendrá.
    link: Option<(Arc<AtomicBool>, String)>,
    editing: Option<Editing>,
    events: Sender<Event>,
}

impl<S: Screen> App<S> {
    pub fn new(library: Library, screen: S, events: Sender<Event>) -> Self {
        let keys = events.clone();
        let links = Links::new(library.dir(), job::run);
        links.clean();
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
            links: Arc::new(links),
            link: None,
            editing: None,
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
                self.playing
                    .values()
                    .filter_map(|p| p.end())
                    .min()
                    .map(|end| end.saturating_duration_since(now)),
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
        self.cancel_link();
        if self.unsaved {
            self.save();
        }
    }

    fn handle(&mut self, event: Event) -> Result<(), String> {
        match event {
            Event::Play(id) => self.play(&id)?,
            Event::Stop => self.stop(),
            Event::Pause => self.pause(),
            Event::Add(paths) => self.add(paths),
            Event::AddLink(url, name) => self.start_link(url, name),
            Event::CancelLink => self.cancel_link(),
            Event::LinkStatus(link, status) => {
                if self.is_current(&link) {
                    self.screen.link(Link::Working(status));
                }
            }
            Event::LinkDone(link, result) => {
                if self.is_current(&link) {
                    self.finish_link(result);
                }
            }
            Event::Remove(id) => {
                let result = self.index(&id).and_then(|i| self.library.remove(i));
                self.register_hotkeys();
                self.show();
                result?;
            }
            Event::Edit(id) => {
                if let Err(error) = self.edit(id) {
                    self.screen.edit(Edit::Failed(sentence(&error)));
                }
            }
            Event::Preview(start, end) => {
                if let Err(error) = self.preview(start, end) {
                    self.screen.edit(Edit::Failed(sentence(&error)));
                }
            }
            Event::StopPreview => {
                if let Some(preview) = self.editing.as_mut().and_then(|e| e.preview.as_mut()) {
                    preview.stop();
                }
            }
            Event::SaveEdit(start, end) => match self.save_edit(start, end) {
                Ok(()) => {
                    self.editing = None;
                    self.screen.edit(Edit::Saved);
                }
                Err(error) => self.screen.edit(Edit::Failed(sentence(&error))),
            },
            Event::CloseEdit => self.editing = None,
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
            Event::MonitorVolume(volume) => {
                self.library.settings.monitor_volume = (volume as u8).min(100);
                self.apply_volumes();
            }
            Event::Monitor(on) => {
                self.library.settings.monitor = on;
                self.unsaved = true;
                self.refresh_monitor();
            }
            Event::Dark(on) => {
                self.library.settings.dark = on;
                self.unsaved = true;
            }
            Event::English(on) => {
                self.library.settings.english = on;
                self.unsaved = true;
                lang::set_english(on);
                self.show();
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
                Some((Target::Pause, _)) => self.pause(),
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
                    return Err(say!(
                        "ese atajo ya lo usa otro programa. Prueba con otro",
                        "another program already uses that shortcut. Try a different one"
                    ));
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
                    return Err(say!(
                        "espera a que termine el cambio en el micrófono",
                        "wait for the microphone change to finish"
                    ));
                }
                if self.link.is_some() {
                    return Err(say!(
                        "espera a que termine de bajar el sonido",
                        "wait for the sound to finish downloading"
                    ));
                }
                if !self.playing.is_empty() {
                    return Err(say!(
                        "espera a que termine el sonido, o detenlo, para actualizar",
                        "wait for the sound to finish, or stop it, to update"
                    ));
                }
                self.screen.restart();
            }
            Event::Quit => {}
        }
        Ok(())
    }

    fn index(&self, id: &str) -> Result<usize, String> {
        self.library.position(id).ok_or_else(|| {
            say!(
                "ese sonido ya no está en la lista",
                "that sound is no longer in the list"
            )
        })
    }

    /// Suelta el audio, hace el cambio en otro hilo y avisa al terminar.
    fn change_filter(&mut self, change: fn() -> Result<String, String>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.engine = None;
        self.editing = None;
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
                self.engine = Some(engine);
                self.problem = None;
                self.filter_state = filter::state();
            }
            Err(error) => self.problem = Some(error),
        }
    }

    /// Falta conectar con el volumen del micrófono, por ejemplo tras reiniciarse
    /// el audio de Windows.
    fn mic_level_pending(&self) -> bool {
        self.library.settings.protect_mic && self.engine.is_some() && self.mic_level.is_none()
    }

    fn hold_mic_level(&mut self) {
        if !self.library.settings.protect_mic || self.engine.is_none() {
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
            return Err(say!("todavía no hay audio", "there's no audio yet"));
        };
        let (sound, gain) = self.library.sound(index)?;
        if engine.monitor_error.is_some() {
            engine.refresh_monitor(&self.library.settings);
        }
        let end = Instant::now() + sound.duration();
        engine.play(sound_key(id), sound, gain);
        let mut playing = self.playing.clone();
        playing.insert(id.to_owned(), Playing::Until(end));
        self.set_playing(playing);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.stop_all();
        }
        self.set_playing(HashMap::new());
    }

    fn pause(&mut self) {
        let Some(engine) = &mut self.engine else {
            return;
        };
        let now = Instant::now();
        let pausing = self.playing.values().any(|p| p.end().is_some());
        engine.set_paused(pausing);
        let mut playing = self.playing.clone();
        for sound in playing.values_mut() {
            *sound = match *sound {
                Playing::Until(end) if pausing => {
                    Playing::Paused(end.saturating_duration_since(now))
                }
                Playing::Paused(left) if !pausing => Playing::Until(now + left),
                same => same,
            };
        }
        self.set_playing(playing);
    }

    fn drop_finished(&mut self) {
        let now = Instant::now();
        let finished = |p: &Playing| p.end().is_some_and(|end| end <= now);
        if self.playing.values().any(finished) {
            let mut playing = self.playing.clone();
            playing.retain(|_, p| !finished(p));
            self.set_playing(playing);
        }
    }

    fn set_playing(&mut self, playing: HashMap<String, Playing>) {
        self.playing = playing;
        let sounds = self.playing.iter();
        self.screen.playing(
            sounds
                .map(|(id, p)| (id.clone(), p.end().is_none()))
                .collect(),
        );
    }

    fn add(&mut self, paths: Vec<PathBuf>) {
        let mut added = 0;
        let mut failure = None;
        for path in paths {
            match self.library.add(&path) {
                Ok(_) => added += 1,
                Err(error) => {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    let name = name.to_string_lossy();
                    failure = Some(say!(
                        "No pude añadir \"{name}\": {error}.",
                        "Couldn't add \"{name}\": {error}."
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

    fn edit(&mut self, id: String) -> Result<(), String> {
        let index = self.index(&id)?;
        let whole: Sound = Arc::new(self.library.whole(index)?);
        let entry = self.library.entry(index)?;
        let length = whole.millis();
        let end = entry.end.unwrap_or(length).min(length);
        let start = if entry.start < end { entry.start } else { 0 };
        self.screen.edit(Edit::Ready {
            id: id.clone(),
            peaks: whole.peaks(WAVE_BARS),
            length,
            start,
            end,
        });
        self.editing = Some(Editing {
            id,
            whole,
            preview: None,
        });
        Ok(())
    }

    fn preview(&mut self, start: u32, end: u32) -> Result<(), String> {
        let Some(editing) = &mut self.editing else {
            return Ok(());
        };
        let index = self.library.position(&editing.id);
        let volume = index.map_or(100, |i| self.library.settings.sounds[i].volume);
        // Se abre cada vez, por si cambiaron de auriculares.
        let mut preview = Preview::open(&self.library.settings, self.events.clone())?;
        let part = Arc::new(editing.whole.cut(start, Some(end)));
        preview.play(part, loudness(volume.into()));
        editing.preview = Some(preview);
        Ok(())
    }

    fn save_edit(&mut self, start: u32, end: u32) -> Result<(), String> {
        let Some(editing) = &self.editing else {
            return Ok(());
        };
        let index = self.index(&editing.id)?;
        let end = (end < editing.whole.millis()).then_some(end);
        self.library.set_cut(index, start, end)
    }

    fn start_link(&mut self, url: String, name: String) {
        self.cancel_link();
        let cancel = Arc::new(AtomicBool::new(false));
        self.link = Some((cancel.clone(), name.trim().to_owned()));
        let (links, events) = (self.links.clone(), self.events.clone());
        thread::spawn(move || {
            let result = links.download(&url, &cancel, |status| {
                let _ = events.send(Event::LinkStatus(cancel.clone(), status));
            });
            let _ = events.send(Event::LinkDone(cancel, result));
        });
    }

    fn cancel_link(&mut self) {
        if let Some((cancel, _)) = self.link.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// `false` si es de una descarga que ya se canceló.
    fn is_current(&self, link: &Arc<AtomicBool>) -> bool {
        self.link
            .as_ref()
            .is_some_and(|(l, _)| Arc::ptr_eq(l, link))
    }

    fn finish_link(&mut self, result: Result<Found, String>) {
        let name = self.link.take().map(|(_, name)| name).unwrap_or_default();
        let added = result.and_then(|found| {
            let name = [name, found.title.clone()]
                .into_iter()
                .find(|name| !name.is_empty())
                .unwrap_or_else(|| say!("Sonido", "Sound"));
            let index = self.library.add_as(&found.file, name)?;
            if self.library.sound(index)?.0.is_silent() {
                self.library.remove(index)?;
                return Err(say!("ese link no tiene sonido", "that link has no sound"));
            }
            Ok(index)
        });
        match added {
            Ok(index) => {
                self.register_hotkeys();
                self.show();
                self.screen.link(Link::Added);
                let name = &self.library.settings.sounds[index].name;
                self.screen
                    .notice(say!("Añadí \"{name}\".", "Added \"{name}\"."));
            }
            Err(error) => self.screen.link(Link::Failed(sentence(&error))),
        }
    }

    fn apply_volumes(&mut self) {
        let settings = &self.library.settings;
        if let Some(engine) = &self.engine {
            engine.set_volume(settings.volume);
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
            Target::Pause => self.library.set_pause_hotkey(hotkey),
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
            .chain(settings.pause_hotkey.map(|hotkey| (Target::Pause, hotkey)))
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
        let text = |hotkey: Option<Hotkey>| hotkey.map(Hotkey::label).unwrap_or_default();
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
                    paused: matches!(self.playing.get(&sound.file), Some(Playing::Paused(_))),
                })
                .collect(),
            connected: engine.is_some(),
            problem: match (&self.problem, self.filter_state) {
                _ if self.busy => say!(
                    "Cambiando tu micrófono. Puede tardar un minuto, y el sonido del PC se corta unos segundos.",
                    "Changing your microphone. It can take a minute, and the PC's sound cuts out for a few seconds."
                ),
                (Some(StartError::Inactive), _) => {
                    say!("Actívalo en tu micrófono para que los demás oigan tus sonidos.", "Turn it on for your microphone so others can hear your sounds.")
                }
                (Some(StartError::Other(error)), _) => sentence(error),
                (None, filter::State::OtherMic) => {
                    say!("Cambiaste de micrófono. Actívalo también en el que usas ahora.", "You switched microphones. Turn it on for the one you use now too.")
                }
                (None, filter::State::Lost) => {
                    say!("Windows quitó el soundpad de tu micrófono. Vuelve a activarlo.", "Windows removed the soundpad from your microphone. Turn it on again.")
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
            stop_hotkey: text(settings.stop_hotkey),
            stop_hotkey_rejected: rejected(Target::Stop),
            pause_hotkey: text(settings.pause_hotkey),
            pause_hotkey_rejected: rejected(Target::Pause),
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
