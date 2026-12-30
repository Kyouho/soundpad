//! Entrega los sonidos al filtro instalado en el micrófono.
//!
//! La voz ni pasa por aquí: Windows la lleva del micrófono al filtro. El hilo
//! duerme mientras no suene nada.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use soundpad_core::{
    link::{Link, MAX_VOICE_GAIN, RATE},
    mixer::{Mixer, MixerHandle},
    settings::Settings,
    sound::Sound,
};

const BLOCK: usize = RATE as usize / 100;
/// Lo que se escribe por adelantado, para que un despiste de Windows no corte.
const LEAD: usize = BLOCK * 4;
/// Silencio al terminar: cubre lo que el filtro pueda tener en espera.
const TAIL: usize = BLOCK * 15;
/// El filtro da por cerrado al soundpad tras 2 s sin latidos.
const BEAT: Duration = Duration::from_millis(500);

/// Existe si el instalador puso el filtro.
pub fn installed() -> bool {
    soundpad_filtro::shared::path().exists()
}

pub struct Feeder {
    mixer: MixerHandle,
    link: &'static Link,
    closing: Arc<AtomicBool>,
    normal_voice: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Feeder {
    pub fn start(settings: &Settings) -> Result<Self, String> {
        let link = soundpad_filtro::shared::for_soundpad()
            .map_err(|e| format!("no pude conectar con el filtro del micrófono: {e}"))?;
        let (mixer, handle) = Mixer::new(None, RATE, 1, settings.volume.into());
        let closing = Arc::new(AtomicBool::new(false));
        let normal_voice = Arc::new(AtomicBool::new(true));
        let thread = {
            let (closing, normal_voice) = (closing.clone(), normal_voice.clone());
            thread::spawn(move || feed(mixer, link, &closing, &normal_voice))
        };
        let feeder = Self {
            mixer: handle,
            link,
            closing,
            normal_voice,
            thread: Some(thread),
        };
        feeder.set_voice_volume(settings.mic_volume);
        Ok(feeder)
    }

    pub fn play(&mut self, sound: Sound, gain: f32) {
        self.mixer.play(sound, gain);
        self.wake();
    }

    pub fn stop_all(&mut self) {
        self.mixer.stop_all();
        self.wake();
    }

    pub fn set_volume(&self, percent: u16) {
        self.mixer.set_volume(percent);
    }

    pub fn set_voice_volume(&self, percent: u16) {
        self.link
            .set_voice_gain((percent as f32 / 100.0).min(MAX_VOICE_GAIN));
        self.normal_voice.store(percent == 100, Relaxed);
        self.wake();
    }

    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}

impl Drop for Feeder {
    fn drop(&mut self) {
        self.closing.store(true, Relaxed);
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.link.set_active(false);
        self.link.set_voice_gain(1.0);
        self.link.beat();
    }
}

fn feed(mut mixer: Mixer, link: &Link, closing: &AtomicBool, normal_voice: &AtomicBool) {
    let mut block = [0.0f32; BLOCK];
    while !closing.load(Relaxed) {
        link.beat();
        if mixer.is_idle() {
            // Con la voz a volumen normal no hace falta ni dar latidos.
            if normal_voice.load(Relaxed) {
                thread::park();
            } else {
                thread::park_timeout(BEAT);
            }
            continue;
        }

        let start = Instant::now();
        let (mut written, mut quiet) = (0, 0);
        link.set_active(true);
        while quiet < TAIL && !closing.load(Relaxed) {
            let due = (start.elapsed().as_secs_f64() * RATE as f64) as usize + LEAD;
            // Tras una suspensión no intenta recuperar lo perdido de golpe.
            if due > written + RATE as usize / 2 {
                written = due - LEAD;
            }
            while written + BLOCK <= due {
                quiet = if mixer.is_idle() { quiet + BLOCK } else { 0 };
                mixer.render(&mut block);
                link.write(&block);
                written += BLOCK;
            }
            link.beat();
            thread::sleep(Duration::from_millis(10));
        }
        link.set_active(false);
    }
}
