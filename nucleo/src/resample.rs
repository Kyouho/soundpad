//! Conversión de frecuencia con un filtro sinc. La interpolación sencilla
//! apaga los agudos y añade ruido; esta no se distingue del original.

use std::f64::consts::PI;

pub const TAPS: usize = 32;
const PHASES: usize = 256;
/// Forma de la ventana de Kaiser: unos 80 dB de rechazo.
const BETA: f64 = 8.0;

pub struct Kernel {
    /// Una fila de coeficientes por fase, y una más para interpolar la última.
    table: Vec<[f32; TAPS]>,
}

impl Kernel {
    pub fn new(from: u32, to: u32) -> Self {
        // Al bajar de frecuencia hay que quitar lo que ya no cabe.
        let cutoff = (to as f64 / from as f64).min(1.0);
        let half = TAPS as f64 / 2.0;
        let table = (0..=PHASES)
            .map(|phase| {
                let offset = phase as f64 / PHASES as f64;
                let weights: [f64; TAPS] = std::array::from_fn(|i| {
                    let x = i as f64 - (half - 1.0) - offset;
                    let edge = 1.0 - (x / half).powi(2);
                    if edge <= 0.0 {
                        return 0.0;
                    }
                    let angle = PI * x * cutoff;
                    let sinc = if angle == 0.0 {
                        1.0
                    } else {
                        angle.sin() / angle
                    };
                    sinc * bessel_i0(BETA * edge.sqrt())
                });
                let sum: f64 = weights.iter().sum();
                weights.map(|w| (w / sum) as f32)
            })
            .collect();
        Self { table }
    }

    /// Valor entre `input[TAPS / 2 - 1]` (fase 0) y la muestra siguiente (fase 1).
    pub fn apply(&self, input: &[f32; TAPS], phase: f64) -> f32 {
        let position = phase.clamp(0.0, 1.0) * PHASES as f64;
        let row = (position as usize).min(PHASES - 1);
        let blend = (position - row as f64) as f32;
        let mut sum = 0.0;
        for ((sample, a), b) in input.iter().zip(&self.table[row]).zip(&self.table[row + 1]) {
            sum += sample * (a + (b - a) * blend);
        }
        sum
    }
}

fn bessel_i0(x: f64) -> f64 {
    let mut term = 1.0;
    let mut sum = 1.0;
    for k in 1..32 {
        term *= (x / 2.0 / k as f64).powi(2);
        sum += term;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_high_frequencies_accurately() {
        let kernel = Kernel::new(44_100, 48_000);
        for frequency in [100.0, 1_000.0, 8_000.0, 12_000.0, 16_000.0] {
            let tone = |t: f64| (2.0 * PI * frequency * t / 44_100.0).sin();
            for step in 0..500 {
                let phase = step as f64 / 500.0;
                let input = std::array::from_fn(|i| tone(100.0 + i as f64) as f32);
                let expected = tone(100.0 + (TAPS / 2 - 1) as f64 + phase) as f32;
                let error = (kernel.apply(&input, phase) - expected).abs();
                assert!(error < 2e-3, "{frequency} Hz, fase {phase}: {error}");
            }
        }
    }
}
