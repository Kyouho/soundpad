//! Dibuja la ventana con datos de ejemplo en un PNG, sin abrirla.
//! Uso: cargo run --example captura -- salida.png [estado] [escala]
//! Al estado se le puede sumar "+oscuro", "+ingles" o "+angosto".

use std::{fs::File, rc::Rc};

use slint::{
    ComponentHandle, ModelRc, PhysicalSize, PlatformError, SharedString, VecModel,
    platform::{
        Platform, WindowAdapter,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};

slint::include_modules!();

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut options = args.get(2).map_or("lista", String::as_str).split('+');
    let state = options.next().unwrap_or_default();
    let options: Vec<&str> = options.collect();
    let scale: f32 = args.get(3).map_or(1.0, |s| s.parse().unwrap());
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    let backend = ui.global::<Backend>();
    ui.global::<Theme>().set_dark(options.contains(&"oscuro"));
    ui.global::<Lang>().set_english(options.contains(&"ingles"));

    let names = [
        ("Aplausos", "Ctrl+Shift+1"),
        ("Bocina de fútbol", "Ctrl+Shift+2"),
        ("Grillos", "F8"),
        (
            "Un nombre larguísimo para comprobar que el texto se corta bien",
            "Ctrl+Alt+Shift+Num4",
        ),
        ("Redoble de tambores", ""),
        ("Risa malvada", "Ctrl+Shift+6"),
        ("Trombón triste", "Ctrl+Shift+7"),
        ("Violín", "Ctrl+Shift+8"),
        ("Zumbido", "Ctrl+Shift+9"),
    ];
    let rows: Vec<SoundRow> = names
        .iter()
        .enumerate()
        .map(|(i, (name, hotkey))| SoundRow {
            id: (*name).into(),
            name: (*name).into(),
            hotkey: (*hotkey).into(),
            hotkey_rejected: i == 2,
            volume: 100.0 - i as f32 * 5.0,
            playing: matches!(i, 1 | 3),
        })
        .collect();
    let empty = matches!(state, "vacio" | "error");
    if !empty {
        backend.set_total(rows.len() as i32);
        backend.set_sounds(ModelRc::new(VecModel::from(rows)));
    }
    backend.set_connected(state != "error");
    if state == "error" {
        backend
            .set_problem("Actívalo en tu micrófono para que los demás oigan tus sonidos.".into());
        backend.set_needs_filter(true);
    }
    backend.set_volume(80.0);
    backend.set_monitor_volume(50.0);
    backend.set_monitor(true);
    backend.set_protect_mic(true);
    backend.set_mic_level(82.0);
    backend.set_stop_hotkey("Ctrl+Shift+Retroceso".into());
    if state == "grabar" {
        backend.set_capturing("Bocina de fútbol".into());
        backend.set_notice(SharedString::from("Ese atajo ya lo usa \"Aplausos\"."));
    }
    backend.set_version(env!("CARGO_PKG_VERSION").into());
    if state == "filtro" {
        backend.set_new_version("0.4.8".into());
    }
    if state == "link" || state == "bajando" {
        backend.set_link_open(true);
        backend.set_link_busy(state == "bajando");
        backend.set_link_status("Bajando el sonido…".into());
        backend.set_link_error("Ese link es privado o ya no existe.".into());
    }
    if state == "editor" || state == "leyendo" {
        backend.set_edit_id("Trombón triste".into());
        backend.set_edit_name("Trombón triste".into());
        backend.set_edit_error("".into());
    }
    if state == "editor" {
        let wave = |i: i32| ((i as f32 * 0.7).sin() * (i as f32 * 0.09).cos()).abs();
        let peaks: Vec<f32> = (0..128).map(wave).collect();
        backend.set_edit_peaks(ModelRc::new(VecModel::from(peaks)));
        backend.set_edit_length(74_560);
        backend.set_edit_start(12_340);
        backend.set_edit_end(61_050);
    }
    backend.on_move_sound(|id, to| println!("{id} -> {to}"));
    ui.set_about_open(state == "acerca");
    ui.set_activate_open(state == "activar");

    let (width, height) = if options.contains(&"angosto") {
        ((940.0 * scale) as u32, (520.0 * scale) as u32)
    } else {
        ((960.0 * scale) as u32, (600.0 * scale) as u32)
    };
    window.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
        scale_factor: scale,
    });
    window.set_size(PhysicalSize::new(width, height));
    ui.show().unwrap();
    if state == "moviendo" {
        use slint::platform::{PointerEventButton, WindowEvent};
        let button = PointerEventButton::Left;
        let at = |y: f32| slint::LogicalPosition::new(283.0, y);
        window.dispatch_event(WindowEvent::PointerMoved {
            position: at(110.0),
        });
        window.dispatch_event(WindowEvent::PointerPressed {
            position: at(110.0),
            button,
        });
        for y in [120.0, 150.0, 200.0, 290.0] {
            window.dispatch_event(WindowEvent::PointerMoved { position: at(y) });
        }
        if options.contains(&"fuera") {
            window.dispatch_event(WindowEvent::PointerMoved {
                position: at(900.0),
            });
        }
        if options.contains(&"soltar") {
            window.dispatch_event(WindowEvent::PointerReleased {
                position: at(290.0),
                button,
            });
        }
    }
    let image = ui.window().take_snapshot().unwrap();
    let file = File::create(&args[1]).unwrap();
    let mut encoder = png::Encoder::new(file, image.width(), image.height());
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(image.as_bytes()).unwrap();
}
