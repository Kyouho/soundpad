//! Memoria compartida por la que el soundpad entrega los sonidos al filtro.
//!
//! El soundpad escribe en un anillo y el filtro solo lee, así que puede haber
//! varios filtros a la vez (uno por cada programa que use el micrófono). El
//! filtro corre dentro del servicio de audio de Windows: nunca se fía de lo que
//! lee, porque cualquier programa podría escribir en el archivo.

use std::sync::atomic::{
    AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

/// Todo viaja en mono a esta frecuencia.
pub const RATE: u32 = 48_000;
/// Algo más de un segundo de audio.
const FRAMES: usize = 1 << 16;
const MAGIC: u32 = u32::from_le_bytes(*b"SPAD");

#[repr(C, align(64))]
pub struct Link {
    magic: AtomicU32,
    /// Distinto de cero mientras llegan sonidos.
    active: AtomicU32,
    /// Muestras escritas desde siempre.
    written: AtomicU64,
    ring: [AtomicU32; FRAMES],
}

pub const LINK_BYTES: usize = size_of::<Link>();

impl Link {
    /// # Safety
    /// `memory` debe apuntar a `LINK_BYTES` bytes legibles, alineados a 64 y
    /// válidos durante `'a`. Para escribir también deben ser modificables.
    pub unsafe fn at<'a>(memory: *const u8) -> &'a Self {
        unsafe { &*memory.cast::<Self>() }
    }

    /// Solo puede haber un soundpad escribiendo.
    pub fn open(&self) {
        self.active.store(0, Relaxed);
        self.magic.store(MAGIC, Release);
    }

    pub fn write(&self, samples: &[f32]) {
        let start = self.written.load(Relaxed);
        for (i, sample) in samples.iter().enumerate() {
            self.ring[(start as usize).wrapping_add(i) % FRAMES].store(sample.to_bits(), Relaxed);
        }
        self.written
            .store(start.wrapping_add(samples.len() as u64), Release);
    }

    pub fn set_active(&self, active: bool) {
        self.active.store(active.into(), Release);
    }
}

/// Lado del filtro. No reserva memoria ni bloquea.
pub struct LinkReader<'a> {
    link: &'a Link,
    position: u64,
}

impl<'a> LinkReader<'a> {
    pub fn new(link: &'a Link) -> Self {
        Self {
            link,
            position: link.written.load(Acquire),
        }
    }

    pub fn is_active(&self) -> bool {
        self.link.magic.load(Acquire) == MAGIC && self.link.active.load(Acquire) != 0
    }

    /// Entrega a `sink` lo escrito desde la última vez, como mucho `max` muestras
    /// y siempre las más nuevas.
    pub fn poll(&mut self, max: usize, mut sink: impl FnMut(&[f32])) {
        let written = self.link.written.load(Acquire);
        let pending = written.wrapping_sub(self.position);
        self.position = written;
        // Un salto enorme es basura o el soundpad volvió a empezar.
        if pending > FRAMES as u64 {
            return;
        }
        let count = (pending as usize).min(max);
        let start = (written as usize).wrapping_sub(count);
        let mut block = [0.0f32; 128];
        let mut done = 0;
        while done < count {
            let len = block.len().min(count - done);
            for (i, slot) in block[..len].iter_mut().enumerate() {
                let bits = self.link.ring[start.wrapping_add(done + i) % FRAMES].load(Relaxed);
                *slot = finite(f32::from_bits(bits)).clamp(-1.0, 1.0);
            }
            sink(&block[..len]);
            done += len;
        }
    }
}

fn finite(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn link() -> Box<Link> {
        // Todo ceros es un estado válido, igual que un archivo recién creado.
        unsafe { Box::<Link>::new_zeroed().assume_init() }
    }

    fn read(reader: &mut LinkReader, max: usize) -> Vec<f32> {
        let mut out = Vec::new();
        reader.poll(max, |block| out.extend_from_slice(block));
        out
    }

    #[test]
    fn delivers_everything_across_the_wrap() {
        let link = link();
        let mut reader = LinkReader::new(&link);
        let mut next = 0u32;
        for _ in 0..300 {
            let data: Vec<f32> = (0..480)
                .map(|i| ((next + i) % 1000) as f32 / 1000.0)
                .collect();
            next += 480;
            link.write(&data);
            assert_eq!(read(&mut reader, 10_000), data);
        }
        assert!(read(&mut reader, 10_000).is_empty());
    }

    #[test]
    fn keeps_the_newest_when_there_is_too_much() {
        let link = link();
        let mut reader = LinkReader::new(&link);
        link.write(&[0.1; 1_000]);
        link.write(&[0.2; 100]);
        assert_eq!(read(&mut reader, 100), [0.2; 100]);
    }

    #[test]
    fn survives_garbage() {
        let link = link();
        let mut reader = LinkReader::new(&link);
        link.write(&[f32::NAN, f32::INFINITY, 9.0, -9.0]);
        assert_eq!(read(&mut reader, 100), [0.0, 0.0, 1.0, -1.0]);
        link.written.store(u64::MAX - 3, Relaxed);
        assert!(read(&mut reader, 100).is_empty());
        link.write(&[0.5; 10]);
        assert_eq!(read(&mut reader, 100), [0.5; 10]);
    }
}
