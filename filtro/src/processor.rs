//! Suma los sonidos a la voz. Corre en el hilo de audio de Windows: no reserva
//! memoria, no bloquea y no puede fallar.

use nucleo::{
    link::{self, Link, LinkReader},
    mic::{self, MicReader, MicWriter},
    soft_limit,
};

const BLOCK: usize = 256;
/// Lo máximo que se acepta de golpe, en muestras del enlace: 100 ms.
const MAX_PENDING: usize = link::RATE as usize / 10;

pub struct Processor<'a> {
    link: LinkReader<'a>,
    writer: MicWriter,
    reader: MicReader,
    rate: u32,
    channels: usize,
    gain: f32,
    block: [f32; BLOCK],
}

impl<'a> Processor<'a> {
    pub fn new(link: &'a Link, rate: u32, channels: usize) -> Self {
        let (writer, reader, _) = mic::bridge(link::RATE, 1, rate);
        Self {
            link: LinkReader::new(link),
            writer,
            reader,
            rate,
            channels: channels.max(1),
            gain: 1.0,
            block: [0.0; BLOCK],
        }
    }

    /// Procesa `frames` tramas intercaladas. Devuelve si la salida tiene señal
    /// que oír; si no, `output` queda sin tocar o en silencio.
    ///
    /// # Safety
    /// `input` y `output` deben tener `frames * channels` muestras. Pueden ser la
    /// misma memoria. Si `silent`, `input` no se lee.
    pub unsafe fn process(
        &mut self,
        input: *const f32,
        output: *mut f32,
        frames: usize,
        silent: bool,
    ) -> bool {
        let writer = &mut self.writer;
        self.link.poll(MAX_PENDING, |samples| writer.write(samples));
        let target = self.link.voice_gain(frames as u32, self.rate);

        let playing = self.link.is_active() || self.reader.can_fill(frames);
        if !playing {
            self.reader.reset();
            if silent {
                return false;
            }
            if target == 1.0 && self.gain == 1.0 {
                if !std::ptr::eq(input, output) {
                    unsafe { std::ptr::copy(input, output, frames * self.channels) };
                }
                return true;
            }
        }

        let slope = (target - self.gain) / frames.max(1) as f32;
        let mut done = 0;
        while done < frames {
            let len = BLOCK.min(frames - done);
            let sounds = &mut self.block[..len];
            if playing {
                self.reader.read(sounds);
            } else {
                sounds.fill(0.0);
            }
            for (i, sound) in sounds.iter().enumerate() {
                let gain = self.gain + slope * (done + i + 1) as f32;
                for channel in 0..self.channels {
                    let at = (done + i) * self.channels + channel;
                    let voice = if silent {
                        0.0
                    } else {
                        unsafe { *input.add(at) }
                    };
                    unsafe { *output.add(at) = soft_limit(voice * gain + sound) };
                }
            }
            done += len;
        }
        self.gain = target;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn link() -> Box<Link> {
        let link = unsafe { Box::<Link>::new_zeroed().assume_init() };
        link.open();
        link
    }

    fn run(processor: &mut Processor, buffer: &mut [f32], channels: usize, silent: bool) -> bool {
        let data = buffer.as_mut_ptr();
        unsafe { processor.process(data, data, buffer.len() / channels, silent) }
    }

    #[test]
    fn voice_is_untouched_when_idle() {
        let link = link();
        let mut processor = Processor::new(&link, 48_000, 2);
        let input: Vec<f32> = (0..960).map(|i| (i as f32 * 0.1).sin() * 1.3).collect();
        let mut buffer = input.clone();
        assert!(run(&mut processor, &mut buffer, 2, false));
        assert_eq!(buffer, input);
        let mut output = vec![0.0; 960];
        unsafe { processor.process(input.as_ptr(), output.as_mut_ptr(), 480, false) };
        assert_eq!(output, input);
        assert!(!run(&mut processor, &mut buffer, 2, true));
    }

    /// Un sonido de 1 s con la voz callada o constante, a distintas frecuencias.
    #[test]
    fn plays_whole_sound_without_clicks() {
        for (rate, channels, voice) in [
            (48_000, 1, 0.0),
            (48_000, 2, 0.2),
            (44_100, 2, 0.2),
            (16_000, 1, 0.0),
        ] {
            let link = link();
            let mut processor = Processor::new(&link, rate, channels);
            let block = rate as usize / 100;
            let mut heard = Vec::new();
            for step in 0..200usize {
                link.beat();
                if step == 20 {
                    link.set_active(true);
                }
                if (20..120).contains(&step) {
                    let start = (step - 20) * 480;
                    let tone: Vec<f32> = (start..start + 480)
                        .map(|i| {
                            let edge = (i.min(48_000 - i) as f32 / 480.0).min(1.0);
                            (TAU * 440.0 * i as f32 / 48_000.0).sin() * 0.5 * edge
                        })
                        .collect();
                    link.write(&tone);
                } else if (120..132).contains(&step) {
                    link.write(&[0.0; 480]);
                } else if step == 132 {
                    link.set_active(false);
                }
                let mut buffer = vec![voice; block * channels];
                run(&mut processor, &mut buffer, channels, false);
                assert!(
                    buffer
                        .chunks(channels)
                        .all(|f| f.iter().all(|s| *s == f[0]))
                );
                heard.extend(buffer.iter().step_by(channels).map(|s| s - voice));
            }
            let energy: f32 = heard.iter().map(|s| s * s).sum::<f32>() / rate as f32;
            assert!((energy - 0.125).abs() < 0.005, "{rate}: {energy}");
            let jump = heard
                .windows(2)
                .fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
            assert!(
                jump < 0.5 * TAU * 440.0 / rate as f32 * 1.1,
                "{rate}: salto {jump}"
            );
            assert!(heard[heard.len() - block * 40..].iter().all(|s| *s == 0.0));
            // El fin normal de un sonido no debe aumentar el retraso.
            let first = heard.iter().position(|s| s.abs() > 0.01).unwrap() / block;
            assert!(first <= 25, "{rate}: empezó en {first}");
        }
    }

    #[test]
    fn sound_is_heard_over_a_silent_mic() {
        let link = link();
        let mut processor = Processor::new(&link, 48_000, 1);
        link.set_active(true);
        link.write(&[0.5; 4_800]);
        let mut buffer = [f32::NAN; 960];
        assert!(run(&mut processor, &mut buffer, 1, true));
        assert!((buffer[959] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn every_program_hears_the_sound() {
        let link = link();
        let mut processors: Vec<_> = (0..3).map(|_| Processor::new(&link, 48_000, 1)).collect();
        link.set_active(true);
        link.write(&[0.5; 4_800]);
        for processor in &mut processors {
            let mut buffer = [0.0; 960];
            run(processor, &mut buffer, 1, false);
            assert!((buffer[959] - 0.5).abs() < 1e-3);
        }
    }

    #[test]
    fn voice_volume_changes_smoothly() {
        let link = link();
        let mut processor = Processor::new(&link, 48_000, 1);
        link.beat();
        link.set_voice_gain(2.0);
        let mut buffer = [0.2; 480];
        run(&mut processor, &mut buffer, 1, false);
        assert!(buffer.windows(2).all(|w| (w[1] - w[0]).abs() < 0.001));
        assert!((buffer[479] - 0.4).abs() < 1e-3);
    }
}
