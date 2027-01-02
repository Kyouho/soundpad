//! Iguala lo fuerte que se oyen los sonidos. Mide como ITU-R BS.1770: imita al
//! oído, que nota más los agudos, y no cuenta los silencios.

use std::f64::consts::PI;

use crate::sound::Clip;

/// Parecido a como suena un video de TikTok o YouTube en un solo canal.
const TARGET: f64 = -18.0;
/// Subir más sacaría el ruido de fondo de los audios casi mudos.
const MAX_GAIN: f64 = 4.0;
const MIN_GAIN: f64 = 0.05;

/// Por cuánto multiplicar el sonido para que se oiga tan fuerte como los demás.
pub fn gain_for(clip: &Clip) -> f32 {
    if clip.is_silent() {
        return 1.0;
    }
    let Some(loudness) = measure(clip) else {
        return 1.0;
    };
    let wanted = 10f64.powf((TARGET - loudness) / 20.0);
    let highest = clip.samples.iter().map(|s| s.unsigned_abs()).max();
    // Sin pasar del máximo, para no deformarlo.
    let room = 32_768.0 / highest.unwrap_or(1).max(1) as f64;
    wanted.min(room.max(1.0)).clamp(MIN_GAIN, MAX_GAIN) as f32
}

/// Sonoridad en LUFS.
fn measure(clip: &Clip) -> Option<f64> {
    let rate = clip.rate.max(1) as f64;
    let (mut shelf, mut high_pass) = (Filter::shelf(rate), Filter::high_pass(rate));
    // Trozos de 100 ms; cada bloque son cuatro seguidos.
    let parts: Vec<f64> = clip
        .samples
        .chunks((clip.rate as usize / 10).max(1))
        .map(|part| {
            let sum: f64 = part
                .iter()
                .map(|s| high_pass.next(shelf.next(*s as f64 / 32_768.0)).powi(2))
                .sum();
            sum / part.len() as f64
        })
        .collect();
    let mut blocks: Vec<f64> = parts
        .windows(4.min(parts.len()).max(1))
        .map(mean)
        .filter(|power| to_lufs(*power) > -70.0)
        .collect();
    if blocks.is_empty() {
        return None;
    }
    // Fuera también lo que está muy por debajo del resto.
    let gate = mean(&blocks) / 10.0;
    blocks.retain(|power| *power > gate);
    Some(to_lufs(mean(&blocks)))
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

fn to_lufs(power: f64) -> f64 {
    10.0 * power.log10() - 0.691
}

/// Filtro de segundo orden.
struct Filter {
    b: [f64; 3],
    a: [f64; 2],
    state: [f64; 2],
}

impl Filter {
    /// Realza los agudos, como la cabeza.
    fn shelf(rate: f64) -> Self {
        let (k, q) = (slope(1_681.974450955533, rate), 0.7071752369554196);
        let high = 10f64.powf(3.999843853973347 / 20.0);
        let band = high.powf(0.4996667741545416);
        let a0 = 1.0 + k / q + k * k;
        Self {
            b: [
                (high + band * k / q + k * k) / a0,
                2.0 * (k * k - high) / a0,
                (high - band * k / q + k * k) / a0,
            ],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            state: [0.0; 2],
        }
    }

    /// Quita los graves que casi no se oyen.
    fn high_pass(rate: f64) -> Self {
        let (k, q) = (slope(38.13547087602444, rate), 0.5003270373238773);
        let a0 = 1.0 + k / q + k * k;
        Self {
            b: [1.0, -2.0, 1.0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            state: [0.0; 2],
        }
    }

    fn next(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.state[0];
        self.state[0] = self.b[1] * x - self.a[0] * y + self.state[1];
        self.state[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

fn slope(frequency: f64, rate: f64) -> f64 {
    (PI * frequency.min(rate * 0.45) / rate).tan()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frequency: f64, level: f64, seconds: f64, rate: u32) -> Vec<i16> {
        (0..(seconds * rate as f64) as usize)
            .map(|i| {
                let phase = 2.0 * PI * frequency * i as f64 / rate as f64;
                (phase.sin() * level * 32_767.0) as i16
            })
            .collect()
    }

    fn clip(samples: Vec<i16>, rate: u32) -> Clip {
        Clip {
            samples: samples.into(),
            rate,
        }
    }

    #[test]
    fn measures_like_the_standard() {
        // La norma da -3,01 para este tono.
        for rate in [22_050, 44_100, 48_000] {
            let level = measure(&clip(tone(997.0, 1.0, 2.0, rate), rate)).unwrap();
            assert!((level + 3.01).abs() < 0.1, "{rate}: {level}");
        }
    }

    #[test]
    fn loud_and_quiet_end_up_alike() {
        let after = |level| {
            let clip = clip(tone(997.0, level, 2.0, 48_000), 48_000);
            measure(&clip).unwrap() + 20.0 * (gain_for(&clip) as f64).log10()
        };
        for level in [1.0, 0.3, 0.06] {
            assert!((after(level) - TARGET).abs() < 0.1, "{level}");
        }
    }

    #[test]
    fn silence_does_not_count() {
        let mut samples = tone(997.0, 0.5, 1.0, 48_000);
        let alone = gain_for(&clip(samples.clone(), 48_000));
        samples.extend(vec![0; 480_000]);
        let padded = gain_for(&clip(samples, 48_000));
        assert!((alone / padded - 1.0).abs() < 0.1, "{alone} {padded}");
    }

    #[test]
    fn never_boosts_too_much() {
        assert_eq!(gain_for(&clip(vec![0; 48_000], 48_000)), 1.0);
        let faint = clip(tone(997.0, 0.003, 1.0, 48_000), 48_000);
        assert_eq!(gain_for(&faint), MAX_GAIN as f32);
        // Un golpe fuerte entre sonido bajo: no cabe subirlo.
        let mut samples = tone(997.0, 0.05, 2.0, 48_000);
        samples[50_000] = i16::MAX;
        assert!(gain_for(&clip(samples, 48_000)) < 1.01);
        // Muy cortos, o casi sin muestras.
        for length in [1, 10, 2_000] {
            let gain = gain_for(&clip(vec![9_000; length], 48_000));
            assert!((MIN_GAIN as f32..=MAX_GAIN as f32).contains(&gain));
        }
    }
}
