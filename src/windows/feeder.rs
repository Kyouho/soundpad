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
    link::{Link, RATE},
    mixer::{Mixer, MixerHandle},
    say,
    settings::Settings,
    sound::Sound,
};

const BLOCK: usize = RATE as usize / 100;
/// Lo que se escribe por adelantado, para que un despiste de Windows no corte.
const LEAD: usize = BLOCK * 4;
/// Silencio al terminar: cubre lo que el filtro pueda tener en espera.
const TAIL: usize = BLOCK * 15;

/// Existe si el instalador puso el filtro.
pub fn installed() -> bool {
    soundpad_filtro::shared::path().exists()
}

pub struct Feeder {
    mixer: MixerHandle,
    closing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Feeder {
    pub fn start(settings: &Settings) -> Result<Self, String> {
        let link = soundpad_filtro::shared::for_soundpad().map_err(|e| {
            say!(
                "no pude conectar con el filtro del micrófono: {e}",
                "couldn't connect to the microphone filter: {e}"
            )
        })?;
        let (mixer, handle) = Mixer::new(RATE, 1, settings.volume.into());
        let closing = Arc::new(AtomicBool::new(false));
        let thread = {
            let closing = closing.clone();
            thread::spawn(move || feed(mixer, &link, &closing))
        };
        Ok(Self {
            mixer: handle,
            closing,
            thread: Some(thread),
        })
    }

    pub fn play(&mut self, id: u64, sound: Sound, gain: f32) {
        self.mixer.play(id, sound, gain);
        self.wake();
    }

    pub fn set_gain(&mut self, id: u64, gain: f32) {
        self.mixer.set_gain(id, gain);
        self.wake();
    }

    pub fn stop_all(&mut self) {
        self.mixer.stop_all();
        self.wake();
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.mixer.set_paused(paused);
        self.wake();
    }

    pub fn set_volume(&self, percent: u16) {
        self.mixer.set_volume(percent);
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
    }
}

fn feed(mut mixer: Mixer, link: &Link, closing: &AtomicBool) {
    let mut block = [0.0f32; BLOCK];
    while !closing.load(Relaxed) {
        if mixer.is_idle() {
            thread::park();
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
            thread::sleep(Duration::from_millis(10));
        }
        link.set_active(false);
    }
}
