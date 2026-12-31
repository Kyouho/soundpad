//! Conecta los dispositivos de audio con el mezclador.

use std::sync::mpsc::Sender;

use cpal::{
    Device, ErrorKind, Host, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use soundpad_core::{
    cable, mic,
    mixer::{Mixer, MixerHandle},
    settings::Settings,
    sound::Sound,
};

use super::{
    app::Event,
    feeder::{self, Feeder},
};

struct Output {
    handle: MixerHandle,
    _stream: Stream,
}

pub enum StartError {
    /// No está el filtro ni VB-CABLE.
    Inactive,
    Other(String),
}

impl From<String> for StartError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

/// Por dónde llegan los sonidos a los demás programas.
enum Route {
    /// El soundpad mezcla la voz y los sonidos, y los envía a VB-CABLE.
    Cable { output: Output, _mic: Stream },
    /// Windows suma los sonidos dentro del propio micrófono.
    Filter(Feeder),
}

/// Sonidos (y la voz, si hace falta) hacia los demás programas y, si se quiere, sonidos hacia los auriculares.
pub struct Engine {
    /// Micrófono que se mezcla; ninguno si lo hace el filtro.
    pub mic_name: Option<String>,
    /// Por qué no se oyen los sonidos en los auriculares, si se pidió.
    pub monitor_error: Option<String>,
    route: Route,
    monitor: Option<Output>,
    events: Sender<Event>,
}

impl Engine {
    pub fn start(settings: &Settings, events: Sender<Event>) -> Result<Self, StartError> {
        let (mic_name, route) = if feeder::installed() {
            (None, Route::Filter(Feeder::start(settings)?))
        } else {
            let (name, route) = Self::open_cable(settings, &events)?;
            (Some(name), route)
        };
        let mut engine = Self {
            mic_name,
            monitor_error: None,
            route,
            monitor: None,
            events,
        };
        engine.refresh_monitor(settings);
        Ok(engine)
    }

    fn open_cable(
        settings: &Settings,
        events: &Sender<Event>,
    ) -> Result<(String, Route), StartError> {
        let host = cpal::default_host();
        let mut outputs = named(host.output_devices());
        let names: Vec<&str> = outputs.iter().map(|(name, _)| name.as_str()).collect();
        let Some(index) = cable::find_input(&names) else {
            return Err(StartError::Inactive);
        };
        let cable_device = outputs.swap_remove(index).1;
        let (mic_name, mic_device) = pick_mic(&host, settings.mic.as_deref())?;

        let mic_config: StreamConfig = mic_device.default_input_config().map_err(mic_error)?.into();
        let cable_config = output_config(&cable_device)?;
        let (mut writer, reader, _) = mic::bridge(
            mic_config.sample_rate,
            mic_config.channels,
            cable_config.sample_rate,
        );
        let lost = events.clone();
        let mic_stream = mic_device
            .build_input_stream(
                mic_config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| writer.write(data),
                move |error: cpal::Error| {
                    if is_fatal(&error) {
                        let _ = lost.send(Event::DeviceLost);
                    }
                },
                None,
            )
            .map_err(mic_error)?;

        let lost = events.clone();
        let cable = open_output(
            &cable_device,
            cable_config,
            Some(reader),
            settings.volume.into(),
            move |error| {
                if is_fatal(&error) {
                    let _ = lost.send(Event::DeviceLost);
                }
            },
        )?;
        mic_stream.play().map_err(mic_error)?;

        cable.handle.set_mic_volume(settings.mic_volume);

        let route = Route::Cable {
            output: cable,
            _mic: mic_stream,
        };
        Ok((mic_name, route))
    }

    pub fn play(&mut self, id: u64, sound: Sound, gain: f32) {
        if let Some(monitor) = &mut self.monitor {
            monitor.handle.play(id, sound.clone(), gain);
        }
        match &mut self.route {
            Route::Cable { output, .. } => output.handle.play(id, sound, gain),
            Route::Filter(feeder) => feeder.play(id, sound, gain),
        }
    }

    /// Cambia el volumen de un sonido, también si ya está sonando.
    pub fn set_gain(&mut self, id: u64, gain: f32) {
        if let Some(monitor) = &mut self.monitor {
            monitor.handle.set_gain(id, gain);
        }
        match &mut self.route {
            Route::Cable { output, .. } => output.handle.set_gain(id, gain),
            Route::Filter(feeder) => feeder.set_gain(id, gain),
        }
    }

    pub fn stop_all(&mut self) {
        match &mut self.route {
            Route::Cable { output, .. } => output.handle.stop_all(),
            Route::Filter(feeder) => feeder.stop_all(),
        }
        if let Some(monitor) = &mut self.monitor {
            monitor.handle.stop_all();
        }
    }

    pub fn set_volume(&self, percent: u8) {
        match &self.route {
            Route::Cable { output, .. } => output.handle.set_volume(percent.into()),
            Route::Filter(feeder) => feeder.set_volume(percent.into()),
        }
    }

    pub fn set_mic_volume(&self, percent: u16) {
        match &self.route {
            Route::Cable { output, .. } => output.handle.set_mic_volume(percent),
            // La voz no pasa por el soundpad.
            Route::Filter(_) => {}
        }
    }

    pub fn set_monitor_volume(&self, percent: u8) {
        if let Some(monitor) = &self.monitor {
            monitor.handle.set_volume(percent.into());
        }
    }

    /// Abre o cierra la salida a los auriculares según los ajustes.
    pub fn refresh_monitor(&mut self, settings: &Settings) {
        self.monitor = None;
        self.monitor_error = None;
        if settings.monitor {
            match self.open_monitor(settings) {
                Ok(output) => self.monitor = Some(output),
                Err(error) => self.monitor_error = Some(error),
            }
        }
    }

    fn open_monitor(&self, settings: &Settings) -> Result<Output, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("no hay altavoces ni auriculares")?;
        if is_cable(&name(&device)) {
            return Err(
                "la salida predeterminada de Windows es VB-CABLE; elige tus \
                 auriculares en la configuración de sonido"
                    .into(),
            );
        }
        let config = output_config(&device)?;
        let changed = self.events.clone();
        open_output(
            &device,
            config,
            None,
            settings.monitor_volume.into(),
            move |error| {
                // Al cambiar la salida predeterminada hay que volver a comprobar que
                // no sea el cable.
                if is_fatal(&error) || error.kind() == ErrorKind::DeviceChanged {
                    let _ = changed.send(Event::MonitorChanged);
                }
            },
        )
    }
}

fn open_output(
    device: &Device,
    config: StreamConfig,
    mic: Option<mic::MicReader>,
    volume: u16,
    on_error: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<Output, String> {
    let (mut mixer, handle) = Mixer::new(mic, config.sample_rate, config.channels, volume);
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| mixer.render(data),
            on_error,
            None,
        )
        .map_err(output_error)?;
    stream.play().map_err(output_error)?;
    Ok(Output {
        handle,
        _stream: stream,
    })
}

/// Micrófonos disponibles, sin el propio cable: se realimentaría.
pub fn mic_names() -> Vec<String> {
    mics(&cpal::default_host())
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

fn mics(host: &Host) -> Vec<(String, Device)> {
    let mut mics = named(host.input_devices());
    mics.retain(|(name, _)| !is_cable(name));
    mics
}

fn pick_mic(host: &Host, wanted: Option<&str>) -> Result<(String, Device), String> {
    let mut mics = mics(host);
    if mics.is_empty() {
        return Err("no encuentro ningún micrófono".into());
    }
    let default_id = host.default_input_device().and_then(|d| d.id().ok());
    let index = mics
        .iter()
        .position(|(name, _)| Some(name.as_str()) == wanted)
        .or_else(|| {
            mics.iter()
                .position(|(_, d)| default_id.is_some() && d.id().ok() == default_id)
        })
        .unwrap_or(0);
    Ok(mics.swap_remove(index))
}

fn named(devices: Result<impl Iterator<Item = Device>, cpal::Error>) -> Vec<(String, Device)> {
    devices
        .map(|devices| devices.map(|d| (name(&d), d)).collect())
        .unwrap_or_default()
}

fn name(device: &Device) -> String {
    device
        .description()
        .map(|d| d.name().to_owned())
        .unwrap_or_default()
}

fn is_cable(name: &str) -> bool {
    name.to_lowercase().contains("vb-audio")
}

fn output_config(device: &Device) -> Result<StreamConfig, String> {
    Ok(device.default_output_config().map_err(output_error)?.into())
}

fn is_fatal(error: &cpal::Error) -> bool {
    !matches!(
        error.kind(),
        ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
    )
}

fn output_error(error: cpal::Error) -> String {
    format!("falló la salida de audio: {error}")
}

fn mic_error(error: cpal::Error) -> String {
    if error.kind() == ErrorKind::PermissionDenied {
        "Windows bloqueó el micrófono. Actívalo en Configuración > Privacidad y seguridad > \
         Micrófono, incluida la opción para aplicaciones de escritorio"
            .into()
    } else {
        format!("falló el micrófono: {error}")
    }
}
