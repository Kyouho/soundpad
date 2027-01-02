//! La ventana. Todo lo que tarda o usa audio ocurre en el hilo de `App`.

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Sender, channel},
    },
    thread,
    time::Duration,
};

use slint::{
    CloseRequestResponse, ComponentHandle, LogicalSize, Model, ModelRc, SharedString, VecModel,
    Weak,
    winit_030::{
        EventResult, WinitWindowAccessor,
        winit::{
            dpi::PhysicalPosition, event::WindowEvent, keyboard::ModifiersState,
            window::Theme as Frame,
        },
    },
};
use soundpad_core::{lang, library::Library, say, settings::WindowSize, sound, update::Version};

use super::{
    app::{App, Edit, Event, Link, Screen, Target, View},
    filter,
    keys::{self, Capture},
    shortcut, system,
    updater::{self, AutoUpdate},
};

slint::include_modules!();

/// Identifica en la ventana el atajo de detener todo. No puede ser un archivo.
const STOP_ID: &str = "*";
/// Al arrastrar varios archivos llega un aviso por cada uno: se juntan.
const DROP_DELAY: Duration = Duration::from_millis(50);

/// La persona pidió volver a abrir en la versión nueva.
static RESTART: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Lista completa; la ventana muestra solo lo que coincide con la búsqueda.
    static ROWS: RefCell<Vec<SoundRow>> = const { RefCell::new(Vec::new()) };
}

/// Lo primero es la actualización: así funciona aunque falle todo lo demás.
pub fn run() -> Result<(), String> {
    if let Some(code) = filter::run_if_asked() {
        std::process::exit(code);
    }
    let data = std::env::var_os("APPDATA").ok_or("No encuentro la carpeta APPDATA.")?;
    let data = PathBuf::from(data).join("Soundpad");
    if updater::install_if_asked(&data) {
        return Ok(());
    }
    // Tras una actualización fallida, la app anterior puede seguir cerrándose.
    let patience = Duration::from_secs(if updater::skips_install() { 10 } else { 0 });
    if !system::claim_instance(patience) {
        // Si la abrió Windows al iniciar sesión, no hay nada que mostrar.
        if !updater::starts_hidden() {
            system::show_other_instance();
        }
        return Ok(());
    }
    let _ = std::fs::create_dir_all(&data);
    system::repair_run_at_login(updater::HIDDEN_ARG);
    let updates = AutoUpdate::new(&data);
    if updates.install_on_open() {
        return Ok(());
    }
    show(data, &updates)?;
    let reopen = RESTART.load(Ordering::Relaxed);
    // La pidió desde la ventana: vuelve con ella aunque la abriera Windows.
    if !updates.install(reopen.then_some(updater::OPEN_ARG)) && reopen {
        updater::reopen_as_is();
    }
    Ok(())
}

fn show(data: PathBuf, updates: &AutoUpdate) -> Result<(), String> {
    let (found, versions) = channel();
    let watch = updates.watch(move |version| {
        let _ = found.send(version);
    });
    let (library, damaged) = Library::open(data)?;
    lang::set_english(library.settings.english);

    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()
        .map_err(|e| {
            say!(
                "No pude abrir la ventana: {e}",
                "Couldn't open the window: {e}"
            )
        })?;
    let window = MainWindow::new().map_err(|e| {
        say!(
            "No pude abrir la ventana: {e}",
            "Couldn't open the window: {e}"
        )
    })?;

    let backend = window.global::<Backend>();
    let settings = &library.settings;
    backend.set_volume(settings.volume.into());
    backend.set_monitor_volume(settings.monitor_volume.into());
    backend.set_monitor(settings.monitor);
    backend.set_protect_mic(settings.protect_mic);
    backend.set_mic_level(settings.mic_level.into());
    backend.set_keep_open(settings.keep_open);
    backend.set_autostart(system::runs_at_login());
    window.global::<Lang>().set_english(settings.english);
    window.global::<Theme>().set_dark(settings.dark);
    set_frame(&window, settings.dark);
    backend.set_version(Version::current().to_string().into());
    if damaged {
        backend.set_notice(
            say!(
                "Los ajustes estaban dañados. Empiezo de cero y guardé una copia.",
                "The settings were damaged. Starting over, and a copy was kept."
            )
            .into(),
        );
    }

    if let Some(size) = settings.window {
        restore_size(&window, size);
    }
    let hidden = updater::starts_hidden();
    let tray = Tray::new().map_err(|e| {
        say!(
            "No pude abrir la ventana: {e}",
            "Couldn't open the window: {e}"
        )
    })?;
    tray.set_english(settings.english);
    // Escondida, el icono es la única forma de llegar a ella.
    let _ = if hidden || settings.keep_open {
        tray.show()
    } else {
        tray.hide()
    };
    let tray = Rc::new(tray);

    let (events, incoming) = channel();
    connect_tray(&window, &tray, &events);
    connect_callbacks(&window, &events);
    handle_window_events(&window, &events);

    let (sender, first) = (events.clone(), !settings.shortcuts);
    thread::spawn(move || {
        if shortcut::prepare(first) && first {
            let _ = sender.send(Event::Shortcuts);
        }
    });

    let app = App::new(library, WindowScreen(window.as_weak()), events.clone());
    let worker = thread::spawn(move || app.run(incoming));
    let weak = window.as_weak();
    thread::spawn(move || {
        for version in versions {
            let _ = weak.upgrade_in_event_loop(move |window| {
                let backend = window.global::<Backend>();
                backend.set_new_version(version.to_string().into());
            });
        }
    });
    let weak = window.as_weak();
    system::on_second_opening(move || {
        let _ = weak.upgrade_in_event_loop(|window| open(&window));
    });
    let shown = if hidden { Ok(()) } else { window.show() };
    let result = shown.and_then(|()| slint::run_event_loop_until_quit());
    // Espera a que se guarden los ajustes.
    let _ = events.send(Event::Quit);
    let _ = worker.join();
    if result.is_ok() {
        watch.closed_well();
    }
    result.map_err(|e| say!("Falló la ventana: {e}", "The window failed: {e}"))
}

/// Deja la ventana como la última vez.
fn restore_size(window: &MainWindow, size: WindowSize) {
    if size.width > 0 && size.height > 0 {
        let size = LogicalSize::new(size.width as f32, size.height as f32);
        window.window().set_size(size);
    }
    window.window().set_maximized(size.maximized);
    let weak = window.as_weak();
    let _ = slint::spawn_local(async move {
        let Some(window) = weak.upgrade() else { return };
        if let Ok(frame) = window.window().winit_window().await
            && let Some(screen) = frame.current_monitor()
            && !frame.is_maximized()
        {
            let (size, area, corner) = (frame.outer_size(), screen.size(), screen.position());
            if size.width > area.width || size.height > area.height {
                // La pantalla de ahora es más pequeña.
                window.window().set_maximized(true);
            } else {
                // Windows la pondría sin mirar si cabe desde ahí.
                frame.set_outer_position(PhysicalPosition::new(
                    corner.x + (area.width - size.width) as i32 / 2,
                    corner.y + (area.height - size.height) as i32 / 2,
                ));
            }
        }
    });
}

/// Muestra la ventana y la trae al frente.
fn open(window: &MainWindow) {
    let _ = window.show();
    let weak = window.as_weak();
    let _ = slint::spawn_local(async move {
        let Some(window) = weak.upgrade() else { return };
        if let Ok(frame) = window.window().winit_window().await {
            frame.set_minimized(false);
            frame.focus_window();
        }
    });
}

/// El icono junto al reloj, y lo que pasa al cerrar la ventana.
fn connect_tray(window: &MainWindow, tray: &Rc<Tray>, events: &Sender<Event>) {
    let weak = window.as_weak();
    let show = move || {
        if let Some(window) = weak.upgrade() {
            open(&window);
        }
    };
    tray.on_open(show);
    let sender = events.clone();
    tray.on_stop(move || {
        let _ = sender.send(Event::Stop);
    });
    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    let weak = window.as_weak();
    window.window().on_close_requested(move || {
        let stays = weak
            .upgrade()
            .is_some_and(|w| w.global::<Backend>().get_keep_open());
        if !stays {
            let _ = slint::quit_event_loop();
        }
        CloseRequestResponse::HideWindow
    });

    let backend = window.global::<Backend>();
    let (sender, icon) = (events.clone(), tray.clone());
    backend.on_set_keep_open(move |on| {
        let _ = if on { icon.show() } else { icon.hide() };
        let _ = sender.send(Event::KeepOpen(on));
    });
    let (sender, icon) = (events.clone(), tray.clone());
    backend.on_set_english(move |on| {
        icon.set_english(on);
        let _ = sender.send(Event::English(on));
    });
    let weak = window.as_weak();
    backend.on_set_autostart(move |on| {
        let Err(error) = system::set_run_at_login(on, updater::HIDDEN_ARG) else {
            return;
        };
        if let Some(window) = weak.upgrade() {
            let backend = window.global::<Backend>();
            backend.set_autostart(false);
            backend.set_notice(
                say!(
                    "No pude hacer que inicie con Windows: {error}.",
                    "Couldn't make it start with Windows: {error}."
                )
                .into(),
            );
        }
    });
}

struct WindowScreen(Weak<MainWindow>);

impl Screen for WindowScreen {
    fn show(&self, view: View) {
        let _ = self.0.upgrade_in_event_loop(move |window| {
            let backend = window.global::<Backend>();
            backend.set_total(view.sounds.len() as i32);
            ROWS.set(
                view.sounds
                    .into_iter()
                    .map(|sound| SoundRow {
                        id: sound.id.into(),
                        name: sound.name.into(),
                        hotkey: sound.hotkey.into(),
                        hotkey_rejected: sound.hotkey_rejected,
                        volume: sound.volume.into(),
                        playing: sound.playing,
                    })
                    .collect(),
            );
            filter(&backend);
            backend.set_connected(view.connected);
            backend.set_problem(view.problem.into());
            backend.set_needs_filter(view.needs_filter);
            backend.set_busy(view.busy);
            backend.set_monitor_problem(view.monitor_problem.into());
            backend.set_stop_hotkey(view.stop_hotkey.into());
            backend.set_stop_hotkey_rejected(view.stop_hotkey_rejected);
            backend.set_capturing(match view.capturing {
                None => SharedString::default(),
                Some(Target::Stop) => STOP_ID.into(),
                Some(Target::Sound(id)) => id.into(),
            });
        });
    }

    fn playing(&self, ids: Vec<String>) {
        let _ = self.0.upgrade_in_event_loop(move |window| {
            let is_playing = |row: &SoundRow| ids.iter().any(|id| *id == row.id.as_str());
            ROWS.with_borrow_mut(|rows| {
                for row in rows {
                    row.playing = is_playing(row);
                }
            });
            // Cambia solo esas filas, para no interrumpir lo que se esté tocando.
            let shown = window.global::<Backend>().get_sounds();
            for (i, mut row) in shown.iter().enumerate() {
                let playing = is_playing(&row);
                if row.playing != playing {
                    row.playing = playing;
                    shown.set_row_data(i, row);
                }
            }
        });
    }

    fn notice(&self, message: String) {
        let _ = self.0.upgrade_in_event_loop(move |window| {
            window.global::<Backend>().set_notice(message.into());
        });
    }

    fn link(&self, state: Link) {
        let _ = self.0.upgrade_in_event_loop(move |window| {
            let backend = window.global::<Backend>();
            backend.set_link_busy(matches!(state, Link::Working(_)));
            match state {
                Link::Working(status) => backend.set_link_status(status.into()),
                Link::Failed(error) => backend.set_link_error(error.into()),
                Link::Added => backend.set_link_open(false),
            }
        });
    }

    fn edit(&self, state: Edit) {
        let _ = self.0.upgrade_in_event_loop(move |window| {
            let backend = window.global::<Backend>();
            match state {
                Edit::Ready {
                    id,
                    peaks,
                    length,
                    start,
                    end,
                } => {
                    // Quizá ya lo cerraron o abrieron otro.
                    if backend.get_edit_id() == id.as_str() {
                        backend.set_edit_peaks(ModelRc::new(VecModel::from(peaks)));
                        backend.set_edit_start(start as i32);
                        backend.set_edit_end(end as i32);
                        backend.set_edit_length(length as i32);
                    }
                }
                Edit::Failed(error) => {
                    backend.set_edit_playing(false);
                    backend.set_edit_error(error.into());
                }
                Edit::Saved => backend.set_edit_id(SharedString::default()),
            }
        });
    }

    fn restart(&self) {
        RESTART.store(true, Ordering::Relaxed);
        let _ = slint::quit_event_loop();
    }
}

/// La barra de título la dibuja Windows, y solo existe con la ventana ya abierta.
fn set_frame(window: &MainWindow, dark: bool) {
    let weak = window.as_weak();
    let _ = slint::spawn_local(async move {
        let Some(window) = weak.upgrade() else { return };
        if let Ok(frame) = window.window().winit_window().await {
            frame.set_theme(Some(if dark { Frame::Dark } else { Frame::Light }));
        }
    });
}

fn filter(backend: &Backend) {
    let query = backend.get_query().trim().to_lowercase();
    let rows: Vec<SoundRow> = ROWS.with_borrow(|rows| {
        rows.iter()
            .filter(|row| row.name.to_lowercase().contains(&query))
            .cloned()
            .collect()
    });
    // Las filas cambian: lo que se estuviera arrastrando ya no es lo mismo.
    backend.set_drag_from(-1);
    backend.set_sounds(ModelRc::new(VecModel::from(rows)));
}

fn target(id: SharedString) -> Target {
    match id.as_str() {
        STOP_ID => Target::Stop,
        _ => Target::Sound(id.into()),
    }
}

fn connect_callbacks(window: &MainWindow, events: &Sender<Event>) {
    let backend = window.global::<Backend>();

    /// Conecta un aviso de la ventana con el evento que le corresponde.
    macro_rules! forward {
        ($callback:ident, ($($arg:ident),*) => $event:expr) => {{
            let events = events.clone();
            backend.$callback(move |$($arg),*| {
                let _ = events.send($event);
            });
        }};
    }
    forward!(on_add_link, (url, name) => Event::AddLink(url.into(), name.into()));
    forward!(on_cancel_link, () => Event::CancelLink);
    forward!(on_load_edit, (id) => Event::Edit(id.into()));
    forward!(on_preview, (start, end) => Event::Preview(start as u32, end as u32));
    forward!(on_stop_preview, () => Event::StopPreview);
    forward!(on_save_edit, (name, start, end) => Event::SaveEdit(name.into(), start as u32, end as u32));
    forward!(on_close_edit, () => Event::CloseEdit);
    forward!(on_play, (id) => Event::Play(id.into()));
    forward!(on_install_filter, () => Event::InstallFilter);
    forward!(on_remove_filter, () => Event::RemoveFilter);
    forward!(on_update, () => Event::Update);
    forward!(on_stop, () => Event::Stop);
    forward!(on_remove, (id) => Event::Remove(id.into()));
    forward!(on_set_volume, (volume) => Event::Volume(volume));
    forward!(on_set_monitor_volume, (volume) => Event::MonitorVolume(volume));
    forward!(on_set_monitor, (on) => Event::Monitor(on));
    forward!(on_set_protect_mic, (on) => Event::ProtectMic(on));
    forward!(on_set_mic_level, (level) => Event::MicLevel(level));
    forward!(on_start_capture, (id) => Event::StartCapture(target(id)));
    forward!(on_cancel_capture, () => Event::CancelCapture);
    forward!(on_clear_hotkey, (id) => Event::ClearHotkey(target(id)));

    let sender = events.clone();
    let weak = window.as_weak();
    backend.on_set_dark(move |dark| {
        if let Some(window) = weak.upgrade() {
            set_frame(&window, dark);
        }
        let _ = sender.send(Event::Dark(dark));
    });

    let sender = events.clone();
    backend.on_set_sound_volume(move |id, volume| {
        ROWS.with_borrow_mut(|rows| {
            if let Some(row) = rows.iter_mut().find(|row| row.id == id) {
                row.volume = volume;
            }
        });
        let _ = sender.send(Event::SoundVolume(id.into(), volume));
    });

    let sender = events.clone();
    let weak = window.as_weak();
    backend.on_move_sound(move |id, to| {
        let Some(window) = weak.upgrade() else { return };
        let to = ROWS.with_borrow_mut(|rows| {
            let from = rows.iter().position(|row| row.id == id)?;
            let to = (to.max(0) as usize).min(rows.len() - 1);
            let row = rows.remove(from);
            rows.insert(to, row);
            Some(to)
        });
        filter(&window.global::<Backend>());
        if let Some(to) = to {
            let _ = sender.send(Event::Move(id.into(), to));
        }
    });

    let weak = window.as_weak();
    backend.on_search(move |_| {
        if let Some(window) = weak.upgrade() {
            filter(&window.global::<Backend>());
        }
    });

    let sender = events.clone();
    let weak = window.as_weak();
    backend.on_add(move || {
        let Some(window) = weak.upgrade() else { return };
        let dialog = rfd::AsyncFileDialog::new()
            .set_title(say!("Añadir sonidos", "Add sounds"))
            .add_filter(say!("Audio y video", "Audio and video"), &sound::EXTENSIONS)
            .set_parent(&window.window().window_handle())
            .pick_files();
        let sender = sender.clone();
        let _ = slint::spawn_local(async move {
            if let Some(files) = dialog.await {
                let paths = files.iter().map(|f| f.path().to_owned()).collect();
                let _ = sender.send(Event::Add(paths));
            }
        });
    });
}

/// Archivos arrastrados y teclas para un atajo nuevo.
fn handle_window_events(window: &MainWindow, events: &Sender<Event>) {
    let events = events.clone();
    let dropped: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    let weak = window.as_weak();
    let mut modifiers = ModifiersState::empty();
    window.window().on_winit_window_event(move |window, event| {
        match event {
            // Minimizada mide cero.
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                window.with_winit_window(|frame| {
                    let size = size.to_logical::<u32>(frame.scale_factor());
                    let maximized = frame.is_maximized();
                    let _ = events.send(Event::Resized(size.width, size.height, maximized));
                });
            }
            WindowEvent::DroppedFile(path) => {
                let first = dropped.borrow().is_empty();
                dropped.borrow_mut().push(path.clone());
                if first {
                    let (dropped, events) = (dropped.clone(), events.clone());
                    slint::Timer::single_shot(DROP_DELAY, move || {
                        let _ = events.send(Event::Add(dropped.take()));
                    });
                }
            }
            WindowEvent::ModifiersChanged(changed) => modifiers = changed.state(),
            WindowEvent::KeyboardInput { event, .. } => {
                let capturing = weak
                    .upgrade()
                    .is_some_and(|w| !w.global::<Backend>().get_capturing().is_empty());
                if capturing {
                    let _ = match keys::read(event, modifiers) {
                        Some(Capture::Hotkey(hotkey)) => events.send(Event::Captured(hotkey)),
                        Some(Capture::Cancel) => events.send(Event::CancelCapture),
                        None => Ok(()),
                    };
                    return EventResult::PreventDefault;
                }
            }
            WindowEvent::Focused(false) => {
                let _ = events.send(Event::CancelCapture);
            }
            _ => {}
        }
        EventResult::Propagate
    });
}
