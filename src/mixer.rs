//! Mezcla la voz con los sonidos activos. Corre en el hilo de audio: no reserva
//! memoria ni bloquea.

use rtrb::{Consumer, Producer, RingBuffer};

use crate::{mic::MicReader, sound::Sound};

const MAX_VOICES: usize = 32;
const BLOCK: usize = 256;

pub enum Command {
    Play(Sound),
    StopAll,
}

struct Voice {
    sound: Sound,
    pos: usize,
}

pub struct Mixer {
    mic: MicReader,
    commands: Consumer<Command>,
    voices: Vec<Voice>,
    channels: usize,
    block: [f32; BLOCK],
}

impl Mixer {
    /// Quien envía `Command::Play` debe conservar su copia del sonido mientras
    /// suena, para que la memoria nunca se libere en el hilo de audio.
    pub fn new(mic: MicReader, out_channels: u16) -> (Self, Producer<Command>) {
        let (tx, commands) = RingBuffer::new(64);
        let mixer = Self {
            mic,
            commands,
            voices: Vec::with_capacity(MAX_VOICES),
            channels: out_channels.max(1) as usize,
            block: [0.0; BLOCK],
        };
        (mixer, tx)
    }

    /// Llena un búfer intercalado con la mezcla.
    pub fn render(&mut self, out: &mut [f32]) {
        while let Ok(command) = self.commands.pop() {
            match command {
                Command::Play(sound) => {
                    if self.voices.len() < MAX_VOICES {
                        self.voices.push(Voice { sound, pos: 0 });
                    }
                }
                Command::StopAll => self.voices.clear(),
            }
        }

        for out in out.chunks_mut(BLOCK * self.channels) {
            let block = &mut self.block[..out.len() / self.channels];
            self.mic.read(block);
            self.voices.retain_mut(|voice| {
                let rest = &voice.sound[voice.pos..];
                for (mix, sample) in block.iter_mut().zip(rest) {
                    *mix += sample;
                }
                voice.pos += block.len().min(rest.len());
                voice.pos < voice.sound.len()
            });
            for (frame, mix) in out.chunks_exact_mut(self.channels).zip(block.iter()) {
                frame.fill(0.0);
                let sample = soft_limit(*mix);
                frame.iter_mut().take(2).for_each(|s| *s = sample);
            }
        }
    }
}

/// Deja intacto lo que esté bajo 0,8 y comprime el resto sin pasar de 1.
fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let level = x.abs();
    if level <= KNEE {
        return x;
    }
    (KNEE + (1.0 - KNEE) * ((level - KNEE) / (1.0 - KNEE)).tanh()).copysign(x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mic::bridge;

    #[test]
    fn mixes_voice_and_sound() {
        let (mut writer, reader, _) = bridge(48_000, 1, 48_000);
        let (mut mixer, mut tx) = Mixer::new(reader, 2);
        writer.write(&[0.25; 4_800]);
        let sound: Sound = vec![0.5; 700].into();
        assert!(tx.push(Command::Play(sound.clone())).is_ok());
        let mut out = vec![0.0; 2_000];
        mixer.render(&mut out);
        assert!((out[1_000] - 0.75).abs() < 1e-3);
        assert_eq!(out[1_000], out[1_001]);
        // El sonido acabó; queda solo la voz.
        assert!((out[1_998] - 0.25).abs() < 1e-3);
        assert!(mixer.voices.is_empty());
    }

    #[test]
    fn overlaps_and_stops_sounds() {
        let (_writer, reader, _) = bridge(48_000, 1, 48_000);
        let (mut mixer, mut tx) = Mixer::new(reader, 1);
        let sound: Sound = vec![0.2; 48_000].into();
        for _ in 0..2 {
            assert!(tx.push(Command::Play(sound.clone())).is_ok());
        }
        let mut out = vec![0.0; 100];
        mixer.render(&mut out);
        assert!((out[50] - 0.4).abs() < 1e-6);
        assert!(tx.push(Command::StopAll).is_ok());
        mixer.render(&mut out);
        assert_eq!(out[50], 0.0);
    }

    #[test]
    fn never_exceeds_full_scale() {
        for x in [-50.0, -1.0, -0.9, 0.9, 1.0, 50.0] {
            assert!(soft_limit(x).abs() <= 1.0);
        }
        assert_eq!(soft_limit(0.5), 0.5);
    }
}
