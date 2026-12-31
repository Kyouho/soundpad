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
