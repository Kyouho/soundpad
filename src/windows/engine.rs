//! Envía los sonidos al filtro del micrófono y a los auriculares.

use std::sync::mpsc::Sender;

use cpal::{
    Device, ErrorKind, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use soundpad_core::{
    mixer::{Mixer, MixerHandle},
    say,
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
    /// Falta poner el filtro en el micrófono.
    Inactive,
    Other(String),
}

pub struct Engine {
    /// Por qué no se oyen los sonidos en los auriculares, si se pidió.
    pub monitor_error: Option<String>,
    feeder: Feeder,
    monitor: Option<Output>,
    events: Sender<Event>,
}

impl Engine {
    pub fn start(settings: &Settings, events: Sender<Event>) -> Result<Self, StartError> {
        if !feeder::installed() {
            return Err(StartError::Inactive);
        }
        let mut engine = Self {
            monitor_error: None,
            feeder: Feeder::start(settings).map_err(StartError::Other)?,
            monitor: None,
            events,
        };
        engine.refresh_monitor(settings);
        Ok(engine)
    }

    pub fn play(&mut self, id: u64, sound: Sound, gain: f32) {
        if let Some(monitor) = &mut self.monitor {
            monitor.handle.play(id, sound.clone(), gain);
        }
        self.feeder.play(id, sound, gain);
    }

    /// Cambia el volumen de un sonido, también si ya está sonando.
    pub fn set_gain(&mut self, id: u64, gain: f32) {
        if let Some(monitor) = &mut self.monitor {
            monitor.handle.set_gain(id, gain);
        }
        self.feeder.set_gain(id, gain);
    }

    pub fn stop_all(&mut self) {
        self.feeder.stop_all();
        if let Some(monitor) = &mut self.monitor {
            monitor.handle.stop_all();
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.feeder.set_paused(paused);
        if let Some(monitor) = &mut self.monitor {
            monitor.handle.set_paused(paused);
        }
    }

    pub fn set_volume(&self, percent: u8) {
        self.feeder.set_volume(percent.into());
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
            match open_monitor(settings, self.events.clone()) {
                Ok(output) => self.monitor = Some(output),
                Err(error) => self.monitor_error = Some(error),
            }
        }
    }
}

/// Para oír algo sin que salga por el micrófono. Sirve aunque el filtro no esté.
pub struct Preview(Output);

impl Preview {
    pub fn open(settings: &Settings, events: Sender<Event>) -> Result<Self, String> {
        open_monitor(settings, events).map(Self)
    }

    /// Si ya sonaba algo, lo reemplaza.
    pub fn play(&mut self, sound: Sound, gain: f32) {
        self.0.handle.play(0, sound, gain);
    }

    pub fn stop(&mut self) {
        self.0.handle.stop_all();
    }
}

fn open_monitor(settings: &Settings, changed: Sender<Event>) -> Result<Output, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| {
            say!(
                "no hay altavoces ni auriculares",
                "there are no speakers or headphones"
            )
        })?;
    let config = output_config(&device)?;
    let volume = settings.monitor_volume.into();
    let (mut mixer, handle) = Mixer::new(config.sample_rate, config.channels, volume);
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| mixer.render(data),
            move |error| {
                if is_fatal(&error) {
                    let _ = changed.send(Event::MonitorChanged);
                }
            },
            None,
        )
        .map_err(output_error)?;
    stream.play().map_err(output_error)?;
    Ok(Output {
        handle,
        _stream: stream,
    })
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
    say!(
        "falló la salida de audio: {error}",
        "audio output failed: {error}"
    )
}
