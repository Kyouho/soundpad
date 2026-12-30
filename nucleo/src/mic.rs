//! Puente entre el micrófono y la salida.
//!
//! Son dos dispositivos con relojes distintos, así que aunque ambos digan 48 kHz
//! uno va un poco más rápido. Sin corregirlo, el búfer se vacía o crece y se oyen
//! cortes. Aquí se ajusta la velocidad de lectura como mucho un 0,5 % para
//! mantener el búfer cerca del objetivo.
//!
//! Algunos micrófonos entregan el audio a tirones. Tras cada corte el objetivo
//! sube un poco, así que el retraso solo crece en los equipos que lo necesitan.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::Instant,
};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::resample::{Kernel, TAPS};

const TARGET_MS: u32 = 30;
const TARGET_STEP_MS: u32 = 10;
const TARGET_LIMIT_MS: u32 = 100;
/// Voz acumulada por encima del objetivo a partir de la cual se descarta.
const EXCESS_MS: u32 = 90;
/// Fundido al volver la voz y al cortarse, para que no se oiga un chasquido.
const FADE_MS: u32 = 5;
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
    /// Voz en espera que se intenta mantener, en milisegundos.
    pub target_ms: AtomicU32,
    /// Audio reproducido desde el inicio, en milisegundos.
    pub played_ms: AtomicU64,
    /// Valor de `played_ms` en el último corte.
    pub last_underrun_ms: AtomicU64,
    /// Mayor espera entre dos entregas del micrófono, en microsegundos.
    pub max_gap_us: AtomicU32,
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
    picker: ChannelPicker,
    last_write: Option<Instant>,
    stats: Arc<Stats>,
}

impl MicWriter {
    /// Recibe audio intercalado y lo guarda en mono.
    pub fn write(&mut self, data: &[f32]) {
        let now = Instant::now();
        if let Some(last) = self.last_write.replace(now) {
            let gap = (now - last).as_micros().min(u32::MAX as u128) as u32;
            self.stats.max_gap_us.fetch_max(gap, Relaxed);
        }
        self.picker.update(data, self.channels);
        let mut peak = 0.0f32;
        for frame in data.chunks_exact(self.channels) {
            let sample = frame[self.picker.current];
            peak = peak.max(sample.abs());
            // Si está lleno, la salida se detuvo; MicReader se pondrá al día.
            let _ = self.tx.push(sample);
        }
        self.stats.record_peak(peak);
    }
}

/// Elige el canal con más señal. Promediarlos estropea la voz: muchos micrófonos
/// dejan un canal vacío, y en los de varias cápsulas se cancelan parte de los tonos.
struct ChannelPicker {
    current: usize,
    energy: [f32; Self::MAX],
}

impl ChannelPicker {
    const MAX: usize = 8;

    fn update(&mut self, data: &[f32], channels: usize) {
        for frame in data.chunks_exact(channels) {
            for (energy, sample) in self.energy.iter_mut().zip(frame) {
                *energy += (sample * sample - *energy) * 1e-4;
            }
        }
        let used = &self.energy[..channels.min(Self::MAX)];
        let loudest = (0..used.len())
            .max_by(|a, b| used[*a].total_cmp(&used[*b]))
            .unwrap_or(0);
        // Solo cambia con una diferencia clara, para no saltar de uno a otro.
        if used[loudest] > used[self.current] * 4.0 && used[loudest] > 1e-7 {
            self.current = loudest;
        }
    }
}

pub struct MicReader {
    rx: Consumer<f32>,
    base_step: f64,
    in_rate: u32,
    out_rate: u32,
    played: u64,
    target_ms: u32,
    gain: f32,
    tail: f32,
    fill: f64,
    phase: f64,
    kernel: Kernel,
    /// Últimas muestras del micrófono, de la más antigua a la más nueva.
    history: [f32; TAPS],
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

        self.played += out.len() as u64;
        let played_ms = self.played * 1000 / self.out_rate as u64;
        self.stats.played_ms.store(played_ms, Relaxed);

        let mut target = self.samples(self.target_ms);
        let fade_step = 1000.0 / (FADE_MS * self.out_rate) as f32;

        if !self.running {
            if available < target {
                self.fade_out(out, fade_step);
                return;
            }
            self.running = true;
            // Empieza con el filtro lleno, para no oír su borde.
            for slot in &mut self.history {
                *slot = self.rx.pop().unwrap_or(0.0);
            }
            available = self.rx.slots();
            self.fill = available as f64;
        }

        if available > target + self.samples(EXCESS_MS) {
            let excess = available - target;
            if let Ok(chunk) = self.rx.read_chunk(excess) {
                chunk.commit_all();
            }
            available = target;
            self.fill = available as f64;
            self.stats.skips.fetch_add(1, Relaxed);
        }

        self.fill += (available as f64 - self.fill) * 0.01;
        target = target.max(1);
        let error = (self.fill - target as f64) / target as f64;
        let step = self.base_step * (1.0 + (error * 0.01).clamp(-0.005, 0.005));

        for i in 0..out.len() {
            while self.phase >= 1.0 {
                match self.rx.pop() {
                    Ok(sample) => {
                        self.history.copy_within(1.., 0);
                        self.history[TAPS - 1] = sample;
                        self.phase -= 1.0;
                    }
                    Err(_) => {
                        self.underrun(played_ms);
                        self.fade_out(&mut out[i..], fade_step);
                        return;
                    }
                }
            }
            self.gain = (self.gain + fade_step).min(1.0);
            self.tail = self.kernel.apply(&self.history, self.phase);
            out[i] = self.tail * self.gain;
            self.phase += step;
        }
    }

    /// Hay suficiente para `frames` muestras de salida sin quedarse a medias.
    pub fn can_fill(&self, frames: usize) -> bool {
        self.rx.slots() as f64 > frames as f64 * self.base_step * 1.01 + 2.0
    }

    /// Vacía lo pendiente y vuelve a empezar. A diferencia de un corte, no
    /// aumenta el retraso: es que ya no hay nada que oír.
    pub fn reset(&mut self) {
        let pending = self.rx.slots();
        if let Ok(chunk) = self.rx.read_chunk(pending) {
            chunk.commit_all();
        }
        self.running = false;
        self.history = [0.0; TAPS];
        self.phase = 0.0;
        self.gain = 0.0;
        self.tail = 0.0;
    }

    fn underrun(&mut self, played_ms: u64) {
        self.running = false;
        self.history = [0.0; TAPS];
        self.phase = 0.0;
        self.target_ms = (self.target_ms + TARGET_STEP_MS).min(TARGET_LIMIT_MS);
        self.stats.target_ms.store(self.target_ms, Relaxed);
        self.stats.last_underrun_ms.store(played_ms, Relaxed);
        self.stats.underruns.fetch_add(1, Relaxed);
    }

    /// Baja a silencio desde la última muestra oída.
    fn fade_out(&mut self, out: &mut [f32], fade_step: f32) {
        for sample in out {
            self.gain = (self.gain - fade_step).max(0.0);
            *sample = self.tail * self.gain;
        }
    }

    fn samples(&self, ms: u32) -> usize {
        (self.in_rate as u64 * ms as u64 / 1000) as usize
    }
}

pub fn bridge(in_rate: u32, in_channels: u16, out_rate: u32) -> (MicWriter, MicReader, Arc<Stats>) {
    let (tx, rx) = RingBuffer::new((in_rate as u64 * CAPACITY_MS as u64 / 1000) as usize);
    let stats = Arc::new(Stats::default());
    stats.target_ms.store(TARGET_MS, Relaxed);
    let writer = MicWriter {
        tx,
        channels: in_channels.max(1) as usize,
        picker: ChannelPicker {
            current: 0,
            energy: [0.0; ChannelPicker::MAX],
        },
        last_write: None,
        stats: stats.clone(),
    };
    let reader = MicReader {
        rx,
        base_step: in_rate as f64 / out_rate as f64,
        in_rate,
        out_rate,
        played: 0,
        target_ms: TARGET_MS,
        gain: 0.0,
        tail: 0.0,
        fill: 0.0,
        phase: 0.0,
        kernel: Kernel::new(in_rate, out_rate),
        history: [0.0; TAPS],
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
    fn keeps_high_frequencies_while_clocks_drift() {
        let level = |frequency: f64| {
            let (mut writer, mut reader, _) = bridge(48_000, 1, 48_000);
            let (mut written, mut peak) = (0, 0.0f32);
            let mut out = [0.0f32; 480];
            for block in 0..2_000 {
                while written as f64 <= block as f64 * 480.0 * 1.0003 {
                    let data: Vec<f32> = (written..written + 480)
                        .map(|i| (TAU * frequency * i as f64 / 48_000.0).sin() as f32 * 0.5)
                        .collect();
                    writer.write(&data);
                    written += 480;
                }
                reader.read(&mut out);
                if block > 1_000 {
                    // Energía del bloque: cae si algún momento pierde agudos.
                    let energy = out.iter().map(|s| s * s).sum::<f32>() / 480.0;
                    peak = peak.max((energy.sqrt() - 0.353_55).abs());
                }
            }
            peak
        };
        for frequency in [1_000.0, 8_000.0, 14_000.0] {
            let deviation = level(frequency);
            assert!(deviation < 0.01, "{frequency} Hz: {deviation}");
        }
    }

    #[test]
    fn uses_the_channel_with_signal() {
        for (left, right) in [(0.0, 0.5), (0.5, 0.0), (0.5, -0.5)] {
            let (mut writer, mut reader, _) = bridge(48_000, 2, 48_000);
            let mut out = [0.0f32; 480];
            for _ in 0..50 {
                writer.write(&[left, right].repeat(480));
                reader.read(&mut out);
            }
            assert!((out[479].abs() - 0.5).abs() < 1e-3, "{left} {right}");
        }
    }

    #[test]
    fn adapts_to_a_bursty_mic() {
        // El micrófono entrega 60 ms de golpe cada 60 ms: con 30 ms fijos se
        // cortaría en cada entrega.
        let (mut writer, mut reader, stats) = bridge(48_000, 1, 48_000);
        let mut out = [0.0f32; 480];
        let mut after_warmup = 0;
        for block in 0..6_000 {
            if block % 6 == 5 {
                writer.write(&[0.5; 2_880]);
            }
            reader.read(&mut out);
            if block == 200 {
                after_warmup = stats.underruns.load(Relaxed);
            }
        }
        assert!(after_warmup <= 7, "{after_warmup} cortes al adaptarse");
        assert_eq!(stats.underruns.load(Relaxed), after_warmup);
        assert_eq!(stats.skips.load(Relaxed), 0);
    }

    #[test]
    fn dropouts_do_not_click() {
        let (mut writer, mut reader, _) = bridge(48_000, 1, 48_000);
        let mut out = vec![0.0f32; 4_800];
        writer.write(&[0.5; 1_920]);
        reader.read(&mut out[..2_400]);
        writer.write(&[0.5; 2_400]);
        reader.read(&mut out[2_400..]);
        let jump = out
            .windows(2)
            .fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(out.contains(&0.5) && out[2_390] == 0.0);
        assert!(jump < 0.01, "salto {jump}");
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
