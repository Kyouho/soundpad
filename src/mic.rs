//! Puente entre el micrófono y la salida.
//!
//! Son dos dispositivos con relojes distintos, así que aunque ambos digan 48 kHz
//! uno va un poco más rápido. Sin corregirlo, el búfer se vacía o crece y se oyen
//! cortes. Aquí se ajusta la velocidad de lectura como mucho un 0,5 % para
//! mantener el búfer cerca del objetivo.

use std::sync::{
    Arc,
    atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
};

use rtrb::{Consumer, Producer, RingBuffer};

const TARGET_MS: u32 = 30;
const MAX_MS: u32 = 120;
const CAPACITY_MS: u32 = 500;

/// Contadores que lee la consola. Ninguno bloquea el hilo de audio.
#[derive(Default)]
pub struct Stats {
    /// Veces que la salida se quedó sin voz.
    pub underruns: AtomicU64,
    /// Veces que hubo que descartar voz atrasada.
    pub skips: AtomicU64,
    /// Voz en espera, en microsegundos.
    pub buffered_us: AtomicU32,
    peak_bits: AtomicU32,
}

impl Stats {
    fn record_peak(&self, peak: f32) {
        // En f32 positivos, comparar los bits equivale a comparar los valores.
        self.peak_bits.fetch_max(peak.to_bits(), Relaxed);
    }

    /// Pico del micrófono desde la última consulta.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak_bits.swap(0, Relaxed))
    }
}

pub struct MicWriter {
    tx: Producer<f32>,
    channels: usize,
    stats: Arc<Stats>,
}

impl MicWriter {
    /// Recibe audio intercalado y lo guarda en mono.
    pub fn write(&mut self, data: &[f32]) {
        let mut peak = 0.0f32;
        for frame in data.chunks_exact(self.channels) {
            let sample = frame.iter().sum::<f32>() / self.channels as f32;
            peak = peak.max(sample.abs());
            // Si está lleno, la salida se detuvo; MicReader se pondrá al día.
            let _ = self.tx.push(sample);
        }
        self.stats.record_peak(peak);
    }
}

pub struct MicReader {
    rx: Consumer<f32>,
    base_step: f64,
    in_rate: u32,
    target: f64,
    max: usize,
    fill: f64,
    phase: f64,
    current: f32,
    next: f32,
    running: bool,
    stats: Arc<Stats>,
}

impl MicReader {
    /// Llena `out` (mono) con la voz, a la frecuencia de la salida.
    pub fn read(&mut self, out: &mut [f32]) {
        let mut available = self.rx.slots();
        self.stats.buffered_us.store(
            (available as u64 * 1_000_000 / self.in_rate as u64) as u32,
            Relaxed,
        );

        if !self.running {
            if (available as f64) < self.target {
                out.fill(0.0);
                return;
            }
            self.running = true;
            self.fill = available as f64;
        }

        if available > self.max {
            let excess = available - self.target as usize;
            if let Ok(chunk) = self.rx.read_chunk(excess) {
                chunk.commit_all();
            }
            available -= excess;
            self.fill = available as f64;
            self.stats.skips.fetch_add(1, Relaxed);
        }

        self.fill += (available as f64 - self.fill) * 0.01;
        let error = (self.fill - self.target) / self.target;
        let step = self.base_step * (1.0 + (error * 0.01).clamp(-0.005, 0.005));

        for i in 0..out.len() {
            while self.phase >= 1.0 {
                match self.rx.pop() {
                    Ok(sample) => {
                        self.current = self.next;
                        self.next = sample;
                        self.phase -= 1.0;
                    }
                    Err(_) => {
                        out[i..].fill(0.0);
                        self.running = false;
                        self.current = 0.0;
                        self.next = 0.0;
                        self.phase = 0.0;
                        self.stats.underruns.fetch_add(1, Relaxed);
                        return;
                    }
                }
            }
            out[i] = self.current + (self.next - self.current) * self.phase as f32;
            self.phase += step;
        }
    }
}

pub fn bridge(in_rate: u32, in_channels: u16, out_rate: u32) -> (MicWriter, MicReader, Arc<Stats>) {
    let samples = |ms: u32| (in_rate as u64 * ms as u64 / 1000) as usize;
    let (tx, rx) = RingBuffer::new(samples(CAPACITY_MS));
    let stats = Arc::new(Stats::default());
    let writer = MicWriter {
        tx,
        channels: in_channels.max(1) as usize,
        stats: stats.clone(),
    };
    let reader = MicReader {
        rx,
        base_step: in_rate as f64 / out_rate as f64,
        in_rate,
        target: samples(TARGET_MS) as f64,
        max: samples(MAX_MS),
        fill: 0.0,
        phase: 0.0,
        current: 0.0,
        next: 0.0,
        running: false,
        stats: stats.clone(),
    };
    (writer, reader, stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    /// Simula dos relojes durante `secs`. `drift` es cuánto más rápido va el micrófono.
    /// Devuelve la salida y los contadores.
    fn simulate(in_rate: u32, out_rate: u32, drift: f64, secs: f64) -> (Vec<f32>, Arc<Stats>) {
        let (mut writer, mut reader, stats) = bridge(in_rate, 2, out_rate);
        let real_in = in_rate as f64 * (1.0 + drift);
        let in_block = in_rate as usize / 100;
        let mut block = vec![0.0f32; out_rate as usize / 100];
        let mut out = Vec::new();
        let mut written = 0usize;
        while out.len() < (secs * out_rate as f64) as usize {
            let now = out.len() as f64 / out_rate as f64;
            while ((written + in_block) as f64) <= now * real_in {
                let data: Vec<f32> = (written..written + in_block)
                    .flat_map(|i| {
                        let s = (TAU * 440.0 * i as f64 / in_rate as f64).sin() as f32 * 0.5;
                        [s, s]
                    })
                    .collect();
                writer.write(&data);
                written += in_block;
            }
            reader.read(&mut block);
            out.extend_from_slice(&block);
        }
        (out, stats)
    }

    fn assert_clean(in_rate: u32, out_rate: u32, drift: f64) {
        let (out, stats) = simulate(in_rate, out_rate, drift, 300.0);
        assert_eq!(stats.underruns.load(Relaxed), 0, "cortes");
        assert_eq!(stats.skips.load(Relaxed), 0, "saltos");
        let buffered = stats.buffered_us.load(Relaxed);
        assert!((10_000..60_000).contains(&buffered), "búfer {buffered} us");
        // Un corte se vería como un salto mayor que la pendiente máxima del tono.
        let max_slope = (0.5 * TAU * 440.0 / out_rate as f64 * 1.05) as f32;
        let start = out_rate as usize;
        let jump = out[start..]
            .windows(2)
            .fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(jump <= max_slope, "salto {jump} > {max_slope}");
    }

    #[test]
    fn same_clock_is_clean() {
        assert_clean(48_000, 48_000, 0.0);
    }

    #[test]
    fn fast_mic_is_clean() {
        assert_clean(48_000, 48_000, 0.0005);
    }

    #[test]
    fn slow_mic_is_clean() {
        assert_clean(48_000, 48_000, -0.0005);
    }

    #[test]
    fn different_rates_are_clean() {
        assert_clean(44_100, 48_000, 0.0002);
        assert_clean(16_000, 48_000, -0.0002);
        assert_clean(48_000, 44_100, 0.0002);
    }

    #[test]
    fn recovers_after_mic_stops() {
        let (mut writer, mut reader, stats) = bridge(48_000, 1, 48_000);
        let mut out = [0.0f32; 480];
        writer.write(&[0.5; 1_440]);
        for _ in 0..10 {
            reader.read(&mut out);
        }
        assert_eq!(
            stats.underruns.load(Relaxed),
            1,
            "un solo corte, no uno por bloque"
        );
        assert_eq!(out, [0.0; 480]);
        writer.write(&[0.5; 1_920]);
        reader.read(&mut out);
        assert_eq!(out[479], 0.5);
    }

    #[test]
    fn drops_stale_audio_when_output_stalls() {
        let (mut writer, mut reader, stats) = bridge(48_000, 1, 48_000);
        writer.write(&vec![0.1; 1_440]);
        let mut out = [0.0f32; 480];
        reader.read(&mut out);
        writer.write(&vec![0.1; 14_400]);
        reader.read(&mut out);
        reader.read(&mut out);
        assert_eq!(stats.skips.load(Relaxed), 1);
        assert!(stats.buffered_us.load(Relaxed) <= TARGET_MS * 1000);
    }
}
