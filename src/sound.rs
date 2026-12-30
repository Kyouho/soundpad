//! Sonidos en memoria: mono, ya convertidos a la frecuencia de la salida.

use std::{f32::consts::TAU, path::Path, sync::Arc};

pub type Sound = Arc<[f32]>;

/// Tono corto de dos notas, para probar sin necesitar un archivo.
pub fn chime(rate: u32) -> Sound {
    let rate = rate as f32;
    let len = (rate * 0.7) as usize;
    (0..len)
        .map(|i| {
            let t = i as f32 / rate;
            let note = |start: f32, freq: f32| {
                let t = t - start;
                if t < 0.0 {
                    return 0.0;
                }
                let attack = (t / 0.005).min(1.0);
                (TAU * freq * t).sin() * attack * (-t * 7.0).exp()
            };
            let fade_out = ((len - i) as f32 / (rate * 0.02)).min(1.0);
            (note(0.0, 660.0) + note(0.15, 880.0)) * 0.35 * fade_out
        })
        .collect()
}

pub fn load_wav(path: &Path, rate: u32) -> Result<Sound, hound::Error> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|s| s as f32 * scale))
                .collect::<Result<_, _>>()?
        }
    };
    let mono: Vec<f32> = samples
        .chunks_exact(spec.channels as usize)
        .map(|f| f.iter().sum::<f32>() / f.len() as f32)
        .collect();
    Ok(resample(&mono, spec.sample_rate, rate).into())
}

/// Interpolación lineal: suficiente para la prueba.
fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let step = from as f64 / to as f64;
    let len = (input.len() as f64 / step) as usize;
    (0..len)
        .map(|i| {
            let pos = i as f64 * step;
            let index = pos as usize;
            let a = input[index.min(input.len() - 1)];
            let b = input[(index + 1).min(input.len() - 1)];
            a + (b - a) * (pos - index as f64) as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_keeps_duration_and_pitch() {
        let input: Vec<f32> = (0..44_100)
            .map(|i| (TAU * 440.0 * i as f32 / 44_100.0).sin())
            .collect();
        let out = resample(&input, 44_100, 48_000);
        assert!((out.len() as i64 - 48_000).abs() <= 1);
        for (i, s) in out.iter().enumerate().take(47_000) {
            let expected = (TAU * 440.0 * i as f32 / 48_000.0).sin();
            assert!((s - expected).abs() < 0.01, "muestra {i}");
        }
    }

    #[test]
    fn loads_stereo_wav_as_mono() {
        let path = std::env::temp_dir().join(format!("soundpad-{}.wav", std::process::id()));
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for _ in 0..100 {
            writer.write_sample(16_384i16).unwrap();
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
        let sound = load_wav(&path, 48_000).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(sound.len(), 100);
        assert!((sound[50] - 0.25).abs() < 1e-4);
    }

    #[test]
    fn chime_is_audible_and_does_not_clip() {
        let peak = chime(48_000).iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((0.2..1.0).contains(&peak), "pico {peak}");
    }
}
