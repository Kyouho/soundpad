//! Ajustes guardados en `config.json`.

use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};

use crate::{hotkey::Hotkey, mixer::loudness};

const FILE: &str = "config.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Mantener el micrófono de Windows en `mic_level`, aunque otro programa lo
    /// cambie.
    pub protect_mic: bool,
    pub mic_level: u8,
    /// Volúmenes en porcentaje.
    pub volume: u8,
    pub monitor: bool,
    pub monitor_volume: u8,
    pub dark: bool,
    pub english: bool,
    /// Al cerrar la ventana, seguir junto al reloj.
    pub keep_open: bool,
    pub window: Option<WindowSize>,
    /// Ya se crearon los accesos directos.
    pub shortcuts: bool,
    pub stop_hotkey: Option<Hotkey>,
    pub sounds: Vec<Entry>,
}

/// Cómo dejó la persona la ventana. Las medidas no dependen de la escala de la
/// pantalla y son las que tiene sin maximizar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

impl WindowSize {
    /// Maximizada conserva las medidas de antes, para volver a ellas.
    pub fn resized(before: Option<Self>, width: u32, height: u32, maximized: bool) -> Self {
        match before {
            Some(before) if maximized => Self {
                maximized,
                ..before
            },
            // Todavía no se sabe qué medidas tenía.
            None if maximized => Self {
                maximized,
                ..Self::default()
            },
            _ => Self {
                width,
                height,
                maximized,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub name: String,
    /// Nombre del archivo dentro de la carpeta de sonidos.
    pub file: String,
    pub volume: u8,
    pub hotkey: Option<Hotkey>,
    /// Desde dónde y hasta dónde suena, en milisegundos. Sin final, hasta que acabe.
    pub start: u32,
    pub end: Option<u32>,
    /// Ajuste para que suene tan fuerte como los demás. No lo tienen los que se
    /// añadieron antes de la 0.9.0, que suenan como siempre.
    pub level: Option<f32>,
}

impl Entry {
    /// Lo que se le aplica al sonido: el volumen de su barra y el ajuste.
    pub fn gain(&self) -> f32 {
        loudness(self.volume.into()) * self.level.unwrap_or(1.0).clamp(0.0, 10.0)
    }
}

/// Lo que falte en ajustes de otra versión, para no darlos por dañados.
impl Default for Entry {
    fn default() -> Self {
        Self {
            name: String::new(),
            file: String::new(),
            volume: 100,
            hotkey: None,
            start: 0,
            end: None,
            level: None,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            protect_mic: false,
            mic_level: 80,
            volume: 80,
            monitor: true,
            monitor_volume: 50,
            dark: false,
            english: false,
            keep_open: false,
            window: None,
            shortcuts: false,
            stop_hotkey: Some(Hotkey::default_stop()),
            sounds: Vec::new(),
        }
    }
}

impl Settings {
    /// Un archivo dañado se aparta como `config.json.bak` en vez de perderlo.
    /// El segundo valor indica si eso ocurrió.
    pub fn load(dir: &Path) -> io::Result<(Self, bool)> {
        let path = dir.join(FILE);
        let text = match fs::read(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((Self::default(), false)),
            Err(e) => return Err(e),
        };
        match serde_json::from_slice(&text) {
            Ok(settings) => Ok((settings, false)),
            Err(_) => {
                fs::rename(&path, dir.join("config.json.bak"))?;
                Ok((Self::default(), true))
            }
        }
    }

    /// Escribe aparte y renombra, para no dejar el archivo a medias.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let temporary = dir.join("config.json.tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        fs::rename(temporary, dir.join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Settings::load(dir.path()).unwrap(),
            (Settings::default(), false)
        );
        let settings = Settings {
            volume: 35,
            window: Some(WindowSize {
                width: 1_000,
                height: 700,
                maximized: true,
            }),
            sounds: vec![Entry {
                name: "Risa".into(),
                file: "Risa.mp3".into(),
                volume: 120,
                hotkey: Hotkey::default_for(0),
                start: 1_500,
                end: Some(4_000),
                level: Some(0.5),
            }],
            ..Settings::default()
        };
        settings.save(dir.path()).unwrap();
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap(), (settings, false));
    }

    #[test]
    fn remembers_the_size_from_before_maximizing() {
        let normal = WindowSize::resized(None, 1_000, 700, false);
        let big = WindowSize::resized(Some(normal), 1_920, 1_000, true);
        assert_eq!((big.width, big.height, big.maximized), (1_000, 700, true));
        assert_eq!(WindowSize::resized(Some(big), 1_000, 700, false), normal);
    }

    #[test]
    fn keeps_a_copy_of_damaged_settings() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE), "{ roto").unwrap();
        assert_eq!(
            Settings::load(dir.path()).unwrap(),
            (Settings::default(), true)
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("config.json.bak")).unwrap(),
            "{ roto"
        );
    }

    #[test]
    fn fills_in_missing_fields() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE), r#"{"volume": 10}"#).unwrap();
        let (settings, damaged) = Settings::load(dir.path()).unwrap();
        assert!(!damaged && settings.volume == 10 && settings.monitor);
    }

    #[test]
    fn fills_in_missing_sound_fields() {
        let dir = tempfile::tempdir().unwrap();
        let text = r#"{"sounds": [{"name": "Risa", "file": "Risa.mp3"}]}"#;
        fs::write(dir.path().join(FILE), text).unwrap();
        let (settings, damaged) = Settings::load(dir.path()).unwrap();
        assert!(!damaged);
        assert_eq!(settings.sounds[0].file, "Risa.mp3");
        assert_eq!(settings.sounds[0].volume, 100);
        assert_eq!(settings.sounds[0].gain(), 1.0);
        assert_eq!(
            (settings.sounds[0].start, settings.sounds[0].end),
            (0, None)
        );
    }
}
