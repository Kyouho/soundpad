//! Lectura de archivos de audio.

use std::{fs::File, path::Path, sync::Arc, time::Duration};

use symphonia::core::{
    codecs::audio::AudioDecoderOptions,
    errors::Error,
    formats::{FormatOptions, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};

use crate::say;

pub const EXTENSIONS: [&str; 10] = [
    "mp3", "mpeg", "wav", "ogg", "flac", "m4a", "aac", "mp4", "mov", "webm",
];
pub(crate) const MAX_SECONDS: usize = 5 * 60;
const CUT_FADE_MS: usize = 5;

/// Sonido en memoria: mono de 16 bits, a su frecuencia original.
pub struct Clip {
    pub samples: Box<[i16]>,
    pub rate: u32,
}

pub type Sound = Arc<Clip>;

impl Clip {
    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(self.samples.len() as f64 / self.rate.max(1) as f64)
    }

    /// Hay videos con una pista de audio vacía.
    pub fn is_silent(&self) -> bool {
        self.samples.iter().all(|s| s.unsigned_abs() < 50)
    }

    pub fn millis(&self) -> u32 {
        self.duration().as_millis() as u32
    }

    /// Solo el trozo entre esos milisegundos. Donde corta, funde un instante para
    /// que no se oiga un chasquido.
    pub fn cut(&self, start: u32, end: Option<u32>) -> Clip {
        let total = self.samples.len();
        let at = |ms: u32| (ms as u64 * self.rate as u64 / 1000).min(total as u64) as usize;
        let end = end.map_or(total, at);
        let start = at(start);
        // Si no queda nada, por ejemplo porque cambió el archivo, suena entero.
        let (start, end) = if start < end {
            (start, end)
        } else {
            (0, total)
        };
        let mut samples: Box<[i16]> = self.samples[start..end].into();
        let fade = (self.rate as usize * CUT_FADE_MS / 1000).min(samples.len() / 2);
        let soften = |(i, sample): (usize, &mut i16)| {
            *sample = (*sample as f32 * i as f32 / fade as f32) as i16;
        };
        if start > 0 {
            samples.iter_mut().take(fade).enumerate().for_each(soften);
        }
        if end < total {
            samples
                .iter_mut()
                .rev()
                .take(fade)
                .enumerate()
                .for_each(soften);
        }
        Clip {
            samples,
            rate: self.rate,
        }
    }

    /// Altura de la onda en `count` partes iguales; 1 es la más alta.
    pub fn peaks(&self, count: usize) -> Vec<f32> {
        let total = self.samples.len();
        let peak = |i: usize| {
            let part = &self.samples[i * total / count..(i + 1) * total / count];
            part.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0) as f32
        };
        let peaks: Vec<f32> = (0..count).map(peak).collect();
        let highest = peaks.iter().fold(1.0, |a: f32, b| a.max(*b));
        peaks.into_iter().map(|p| p / highest).collect()
    }

    pub fn bytes(&self) -> usize {
        size_of_val(&*self.samples)
    }
}

pub(crate) fn too_long() -> String {
    let minutes = MAX_SECONDS / 60;
    say!(
        "dura más de {minutes} minutos",
        "it's longer than {minutes} minutes"
    )
}

#[cfg(not(windows))]
pub fn decode(path: &Path) -> Result<Clip, String> {
    decode_here(path)
}

/// Windows lee mejor los videos y su audio; para lo demás es la segunda opción.
#[cfg(windows)]
pub fn decode(path: &Path) -> Result<Clip, String> {
    let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
    let video = ["m4a", "aac", "mp4", "mov", "webm"]
        .iter()
        .any(|e| extension == *e);
    if video && let Ok(clip) = crate::media::decode(path) {
        return Ok(clip);
    }
    decode_here(path).or_else(|error| match video {
        true => Err(error),
        false => crate::media::decode(path).map_err(|_| error),
    })
}

fn decode_here(path: &Path) -> Result<Clip, String> {
    let file = File::open(path).map_err(|e| {
        say!(
            "no pude abrir el archivo: {e}",
            "couldn't open the file: {e}"
        )
    })?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(extension);
    }
    let unsupported = || say!("no reconozco el formato de audio", "unknown audio format");
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|_| unsupported())?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(unsupported)?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(unsupported)?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|_| unsupported())?;

    let mut mono: Vec<i16> = Vec::new();
    let mut packet_samples: Vec<f32> = Vec::new();
    let mut rate = 0;
    // Un archivo truncado o dañado al final se usa hasta donde se pueda leer.
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != track_id {
            continue;
        }
        let buffer = match decoder.decode(&packet) {
            Ok(buffer) => buffer,
            Err(Error::DecodeError(_) | Error::IoError(_)) => continue,
            Err(_) => break,
        };
        rate = buffer.spec().rate();
        let channels = buffer.spec().channels().count().max(1);
        packet_samples.resize(buffer.samples_interleaved(), 0.0);
        buffer.copy_to_slice_interleaved(&mut packet_samples);
        mono.extend(packet_samples.chunks_exact(channels).map(|frame| {
            let sample = frame.iter().sum::<f32>() / channels as f32;
            (sample * 32_768.0) as i16
        }));
        if mono.len() > MAX_SECONDS * rate as usize {
            return Err(too_long());
        }
    }
    if mono.is_empty() || rate == 0 {
        return Err(say!("no contiene audio", "it has no audio"));
    }
    Ok(Clip {
        samples: mono.into(),
        rate,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::f32::consts::TAU;

    /// WAV estéreo con un tono de 440 Hz solo en el canal izquierdo.
    pub fn write_tone(path: &Path, seconds: f32) {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..(44_100.0 * seconds) as usize {
            let sample = (TAU * 440.0 * i as f32 / 44_100.0).sin() * 16_000.0;
            writer.write_sample(sample as i16).unwrap();
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
    }

    fn zero_crossings(clip: &Clip) -> usize {
        clip.samples
            .windows(2)
            .filter(|w| (w[0] < 0) != (w[1] < 0))
            .count()
    }

    #[test]
    fn decodes_wav_to_mono() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tono.wav");
        write_tone(&path, 1.0);
        let clip = decode(&path).unwrap();
        assert_eq!((clip.rate, clip.samples.len()), (44_100, 44_100));
        assert!((clip.samples.iter().max().unwrap() - 8_000).abs() < 10);
        assert!((zero_crossings(&clip) as i32 - 880).abs() <= 2);
    }

    #[test]
    fn cuts_without_clicks() {
        let clip = Clip {
            samples: vec![10_000; 1_000].into(),
            rate: 1_000,
        };
        let cut = clip.cut(200, Some(700));
        assert_eq!(cut.samples.len(), 500);
        assert_eq!((cut.samples[0], cut.samples[499]), (0, 0));
        assert_eq!((cut.samples[5], cut.samples[494]), (10_000, 10_000));
        // Donde no se cortó, queda igual.
        let whole = clip.cut(0, None);
        assert_eq!((whole.samples[0], whole.samples[999]), (10_000, 10_000));
        // Fuera del audio, suena entero.
        assert_eq!(clip.cut(5_000, None).samples.len(), 1_000);
        assert_eq!(clip.cut(500, Some(400)).samples.len(), 1_000);
        assert_eq!(clip.cut(900, Some(9_000)).samples.len(), 100);
    }

    #[test]
    fn peaks_follow_the_sound() {
        let mut samples = vec![0; 100];
        samples[60] = -8_000;
        samples[90] = 4_000;
        let clip = Clip {
            samples: samples.into(),
            rate: 100,
        };
        assert_eq!(clip.peaks(4), [0.0, 0.0, 1.0, 0.5]);
        assert_eq!(clip.peaks(300).len(), 300);
    }

    /// Necesita ffmpeg; sin él se omite.
    #[test]
    fn decodes_compressed_formats() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("tono.wav");
        write_tone(&wav, 1.0);
        for name in ["t.mp3", "t.ogg", "t.flac", "t.m4a", "t.aac"] {
            let path = dir.path().join(name);
            let mut ffmpeg = std::process::Command::new("ffmpeg");
            ffmpeg.args(["-v", "error", "-i"]).arg(&wav);
            if name == "t.ogg" {
                ffmpeg.args(["-c:a", "vorbis", "-strict", "-2"]);
            }
            match ffmpeg.arg(&path).status() {
                Ok(status) => assert!(status.success(), "{name}"),
                Err(_) => {
                    eprintln!("sin ffmpeg: se omite");
                    return;
                }
            }
            let clip = decode(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            let crossings = zero_crossings(&clip);
            assert!((840..=960).contains(&crossings), "{name}: {crossings}");
        }
    }

    #[test]
    fn rejects_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nota.mp3");
        std::fs::write(&path, "esto no es audio").unwrap();
        assert!(decode(&path).is_err());
        assert!(decode(&dir.path().join("no-existe.wav")).is_err());
    }
}
