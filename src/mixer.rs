//! Mezcla la voz con los sonidos activos. Corre en el hilo de audio: no reserva
//! memoria ni bloquea.

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering::Relaxed},
};

use nucleo::soft_limit;
use rtrb::{Consumer, Producer, RingBuffer};

use crate::{
    mic::MicReader,
    resample::{Kernel, TAPS},
    sound::Sound,
};

const MAX_VOICES: usize = 32;
const BLOCK: usize = 256;
/// Fundido al detener un sonido, para que no se oiga un chasquido.
const STOP_FADE_MS: f32 = 10.0;

/// Amplitud para un volumen en porcentaje. El oído no es lineal: al 50 % con la
/// mitad de amplitud casi no se nota la diferencia; con el cuadrado, sí.
pub fn loudness(percent: u16) -> f32 {
    let level = percent as f32 / 100.0;
    if level < 1.0 { level * level } else { level }
}

enum Command {
    /// El filtro solo hace falta si la frecuencia es distinta.
    Play(u64, Sound, f32, Option<Arc<Kernel>>),
    /// Volumen nuevo de un sonido que ya suena.
    Gain(u64, f32),
    StopAll,
}

struct Voice {
    /// Qué sonido es, para no tener dos veces el mismo.
    id: u64,
    sound: Sound,
    kernel: Option<Arc<Kernel>>,
    pos: f64,
    step: f64,
    gain: f32,
    /// Volumen al que se acerca poco a poco.
    target: f32,
    /// 1 mientras suena; baja a 0 al detenerlo.
    fade: f32,
    stopping: bool,
}

impl Voice {
    fn sample(&self) -> Option<f32> {
        let samples = &self.sound.samples;
        let index = self.pos as usize;
        if index >= samples.len() {
            return None;
        }
        let at = |i: usize| samples.get(i).map_or(0.0, |s| *s as f32 / 32_768.0);
        let Some(kernel) = &self.kernel else {
            return Some(at(index));
        };
        // Antes del principio `wrapping_sub` da un índice enorme, que es silencio.
        let first = index.wrapping_sub(TAPS / 2 - 1);
        let around = std::array::from_fn(|i| at(first.wrapping_add(i)));
        Some(kernel.apply(&around, self.pos - index as f64))
    }
}

/// Controla un `Mixer` desde fuera del hilo de audio.
pub struct MixerHandle {
    commands: Producer<Command>,
    volume: Arc<AtomicU32>,
    mic_volume: Arc<AtomicU32>,
    /// Copias de los sonidos enviados, para que la memoria nunca se libere en
    /// el hilo de audio.
    in_use: Vec<Sound>,
    rate: u32,
    /// Un filtro por cada frecuencia vista. Se conservan siempre.
    kernels: Vec<(u32, Arc<Kernel>)>,
}

impl MixerHandle {
    /// Si el sonido `id` ya suena, vuelve a empezar.
    pub fn play(&mut self, id: u64, sound: Sound, gain: f32) {
        self.in_use.retain(|s| Arc::strong_count(s) > 1);
        self.in_use.push(sound.clone());
        // Si la cola está llena, la salida está detenida: el sonido se omite.
        let kernel = self.kernel(sound.rate);
        let _ = self.commands.push(Command::Play(id, sound, gain, kernel));
    }

    fn kernel(&mut self, rate: u32) -> Option<Arc<Kernel>> {
        if rate == self.rate {
            return None;
        }
        if let Some((_, kernel)) = self.kernels.iter().find(|(r, _)| *r == rate) {
            return Some(kernel.clone());
        }
        let kernel = Arc::new(Kernel::new(rate, self.rate));
        self.kernels.push((rate, kernel.clone()));
        Some(kernel)
    }

    pub fn set_gain(&mut self, id: u64, gain: f32) {
        let _ = self.commands.push(Command::Gain(id, gain));
    }

    pub fn stop_all(&mut self) {
        let _ = self.commands.push(Command::StopAll);
    }

    pub fn set_volume(&self, percent: u16) {
        self.volume.store(loudness(percent).to_bits(), Relaxed);
    }

    pub fn set_mic_volume(&self, percent: u16) {
        self.mic_volume
            .store((percent as f32 / 100.0).to_bits(), Relaxed);
    }
}

pub struct Mixer {
    mic: Option<MicReader>,
    commands: Consumer<Command>,
    voices: Vec<Voice>,
    volume: Arc<AtomicU32>,
    current_volume: f32,
    mic_volume: Arc<AtomicU32>,
    current_mic_volume: f32,
    rate: u32,
    channels: usize,
    block: [f32; BLOCK],
}

impl Mixer {
    /// `mic` es la voz que se mezcla; sin ella solo se oyen los sonidos.
    pub fn new(
        mic: Option<MicReader>,
        rate: u32,
        channels: u16,
        volume: u16,
    ) -> (Self, MixerHandle) {
        let (tx, commands) = RingBuffer::new(64);
        let handle = MixerHandle {
            commands: tx,
            volume: Arc::default(),
            mic_volume: Arc::default(),
            in_use: Vec::new(),
            rate,
            kernels: Vec::new(),
        };
        handle.set_volume(volume);
        handle.set_mic_volume(100);
        let mixer = Self {
            mic,
            commands,
            voices: Vec::with_capacity(MAX_VOICES),
            volume: handle.volume.clone(),
            current_volume: f32::from_bits(handle.volume.load(Relaxed)),
            mic_volume: handle.mic_volume.clone(),
            current_mic_volume: 1.0,
            rate,
            channels: channels.max(1) as usize,
            block: [0.0; BLOCK],
        };
        (mixer, handle)
    }

    /// No suena nada ni hay órdenes pendientes.
    pub fn is_idle(&self) -> bool {
        self.voices.is_empty() && self.commands.is_empty()
    }

    /// Llena un búfer intercalado con la mezcla.
    pub fn render(&mut self, out: &mut [f32]) {
        // En silencio no hay nada que suavizar: el próximo sonido empieza ya con
        // el volumen actual, no con el que había la última vez.
        if self.voices.is_empty() {
            self.current_volume = f32::from_bits(self.volume.load(Relaxed));
        }
        while let Ok(command) = self.commands.pop() {
            match command {
                Command::Play(id, sound, gain, kernel) => {
                    for voice in self.voices.iter_mut().filter(|v| v.id == id) {
                        voice.stopping = true;
                    }
                    // La lista tiene el sitio reservado: aquí no se puede ampliar.
                    if self.voices.len() == MAX_VOICES {
                        continue;
                    }
                    self.voices.push(Voice {
                        id,
                        step: sound.rate as f64 / self.rate as f64,
                        sound,
                        kernel,
                        pos: 0.0,
                        gain,
                        target: gain,
                        fade: 1.0,
                        stopping: false,
                    });
                }
                Command::Gain(id, gain) => {
                    for voice in self.voices.iter_mut().filter(|v| v.id == id) {
                        voice.target = gain;
                    }
                }
                Command::StopAll => self.voices.iter_mut().for_each(|v| v.stopping = true),
            }
        }

        let fade_step = 1000.0 / (STOP_FADE_MS * self.rate as f32);
        let volume = f32::from_bits(self.volume.load(Relaxed));
        let mic_volume = f32::from_bits(self.mic_volume.load(Relaxed));

        for out in out.chunks_mut(BLOCK * self.channels) {
            let block = &mut self.block[..out.len() / self.channels];
            match &mut self.mic {
                Some(mic) => {
                    mic.read(block);
                    let start = self.current_mic_volume;
                    let slope = (mic_volume - start) / block.len().max(1) as f32;
                    self.current_mic_volume = mic_volume;
                    for (i, sample) in block.iter_mut().enumerate() {
                        *sample *= start + slope * i as f32;
                    }
                }
                None => block.fill(0.0),
            }

            // El volumen cambia poco a poco dentro del bloque.
            let start = self.current_volume;
            let slope = (volume - start) / block.len().max(1) as f32;
            self.current_volume = volume;
            self.voices.retain_mut(|voice| {
                let change = (voice.target - voice.gain) / block.len().max(1) as f32;
                for (i, mix) in block.iter_mut().enumerate() {
                    let Some(sample) = voice.sample() else {
                        return false;
                    };
                    *mix += sample * voice.gain * voice.fade * (start + slope * i as f32);
                    voice.gain += change;
                    voice.pos += voice.step;
                    if voice.stopping {
                        voice.fade -= fade_step;
                        if voice.fade <= 0.0 {
                            return false;
                        }
                    }
                }
                voice.gain = voice.target;
                true
            });

            for (frame, mix) in out.chunks_exact_mut(self.channels).zip(block.iter()) {
                frame.fill(0.0);
                let sample = soft_limit(*mix);
                frame.iter_mut().take(2).for_each(|s| *s = sample);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mic::bridge, sound::Clip};

    fn constant(level: f32, len: usize) -> Sound {
        Arc::new(Clip {
            samples: vec![(level * 32_768.0) as i16; len].into(),
            rate: 48_000,
        })
    }

    fn max_jump(out: &[f32]) -> f32 {
        out.windows(2)
            .fold(0.0, |m, w| f32::max(m, (w[1] - w[0]).abs()))
    }

    #[test]
    fn mixes_voice_and_sound() {
        let (mut writer, reader, _) = bridge(48_000, 1, 48_000);
        let (mut mixer, mut handle) = Mixer::new(Some(reader), 48_000, 2, 100);
        writer.write(&[0.25; 4_800]);
        handle.play(1, constant(0.5, 700), 0.5);
        let mut out = vec![0.0; 2_000];
        mixer.render(&mut out);
        assert!((out[1_000] - 0.5).abs() < 1e-3);
        assert_eq!(out[1_000], out[1_001]);
        // El sonido acabó; queda solo la voz.
        assert!((out[1_998] - 0.25).abs() < 1e-3);
        assert!(mixer.voices.is_empty());
    }

    #[test]
    fn volume_affects_sounds_but_not_voice() {
        let (mut writer, reader, _) = bridge(48_000, 1, 48_000);
        let (mut mixer, mut handle) = Mixer::new(Some(reader), 48_000, 1, 100);
        writer.write(&[0.25; 5_000]);
        handle.play(1, constant(0.4, 48_000), 1.0);
        let mut out = vec![0.0; 1_000];
        mixer.render(&mut out);
        assert!((out[999] - 0.65).abs() < 1e-3);
        handle.set_volume(0);
        mixer.render(&mut out);
        assert!((out[999] - 0.25).abs() < 5e-3);
        assert!(max_jump(&out) < 0.01);
        handle.set_mic_volume(200);
        mixer.render(&mut out);
        assert!((out[999] - 0.5).abs() < 5e-3);
        assert!(max_jump(&out) < 0.01);
    }

    #[test]
    fn every_volume_step_is_heard() {
        let level = |volume: u16, gain: u16| {
            let (mut mixer, mut handle) = Mixer::new(None, 48_000, 1, volume);
            handle.play(1, constant(0.4, 48_000), loudness(gain));
            let mut out = vec![0.0; 1_000];
            mixer.render(&mut out);
            out[999]
        };
        assert!((level(100, 100) - 0.4).abs() < 1e-3);
        assert!((level(50, 100) - 0.1).abs() < 1e-3);
        assert!((level(100, 50) - 0.1).abs() < 1e-3);
        assert!((level(100, 200) - 0.8).abs() < 1e-3);
        assert_eq!(level(0, 100), 0.0);
        assert_eq!(level(100, 0), 0.0);
    }

    #[test]
    fn volume_changed_in_silence_applies_from_the_start() {
        let (mut mixer, mut handle) = Mixer::new(None, 48_000, 1, 100);
        let mut out = vec![0.0; 1_000];
        mixer.render(&mut out);
        handle.set_volume(0);
        handle.play(1, constant(0.5, 48_000), 1.0);
        mixer.render(&mut out);
        assert!(out.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn changes_a_sound_while_it_plays() {
        let (mut mixer, mut handle) = Mixer::new(None, 48_000, 1, 100);
        handle.play(1, constant(0.2, 48_000), 1.0);
        handle.play(2, constant(0.2, 48_000), 1.0);
        let mut out = vec![0.0; 1_000];
        mixer.render(&mut out);
        handle.set_gain(1, 0.25);
        mixer.render(&mut out);
        assert!((out[999] - 0.25).abs() < 1e-3);
        assert!(max_jump(&out) < 0.01);
    }

    #[test]
    fn overlaps_and_stops_without_click() {
        let (mut mixer, mut handle) = Mixer::new(None, 48_000, 1, 100);
        for id in 0..2 {
            handle.play(id, constant(0.2, 48_000), 1.0);
        }
        let mut out = vec![0.0; 1_000];
        mixer.render(&mut out);
        assert!((out[50] - 0.4).abs() < 1e-3);
        handle.stop_all();
        mixer.render(&mut out);
        assert!(max_jump(&out) < 0.01);
        assert_eq!(out[999], 0.0);
        assert!(mixer.voices.is_empty());
    }

    #[test]
    fn playing_again_restarts_instead_of_doubling() {
        let (mut mixer, mut handle) = Mixer::new(None, 48_000, 1, 100);
        let ramp = Arc::new(Clip {
            samples: (0..4_800).map(|i| (i * 4) as i16).collect(),
            rate: 48_000,
        });
        handle.play(7, ramp.clone(), 1.0);
        let mut out = vec![0.0; 2_400];
        mixer.render(&mut out);
        handle.play(7, ramp, 1.0);
        mixer.render(&mut out);
        // Pasado el fundido solo queda el nuevo, desde el principio.
        assert_eq!(mixer.voices.len(), 1);
        assert!((out[2_399] - 2_399.0 * 4.0 / 32_768.0).abs() < 1e-3);
        assert!(max_jump(&out) < 0.01);
    }

    #[test]
    fn converts_rate_keeping_pitch_and_duration() {
        let tone = |i: f64, rate: f64| (std::f64::consts::TAU * 9_000.0 * i / rate).sin() * 0.5;
        let sound = Arc::new(Clip {
            samples: (0..44_100)
                .map(|i| (tone(i as f64, 44_100.0) * 32_768.0) as i16)
                .collect(),
            rate: 44_100,
        });
        let (mut mixer, mut handle) = Mixer::new(None, 48_000, 1, 100);
        handle.play(1, sound, 1.0);
        let mut out = vec![0.0; 48_100];
        mixer.render(&mut out);
        for (i, sample) in out.iter().enumerate().take(47_900).skip(30) {
            let expected = tone(i as f64, 48_000.0) as f32;
            assert!((sample - expected).abs() < 2e-3, "muestra {i}");
        }
        assert!(out[48_010..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn never_frees_sounds_on_the_audio_side() {
        let (mut mixer, mut handle) = Mixer::new(None, 48_000, 1, 100);
        let sound = constant(0.1, 100);
        let weak = Arc::downgrade(&sound);
        handle.play(1, sound, 1.0);
        mixer.render(&mut [0.0; 512]);
        assert!(mixer.voices.is_empty());
        assert_eq!(weak.strong_count(), 1);
        handle.play(1, constant(0.1, 100), 1.0);
        assert_eq!(weak.strong_count(), 0);
    }

    #[test]
    fn never_exceeds_full_scale() {
        for x in [-50.0, -1.0, -0.9, 0.9, 1.0, 50.0] {
            assert!(soft_limit(x).abs() <= 1.0);
        }
        assert_eq!(soft_limit(0.5), 0.5);
    }
}
