//! Ajustes guardados en `config.json`.

use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};

use crate::{default_mic::Previous, hotkey::Hotkey};

const FILE: &str = "config.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Nombre del micrófono elegido; sin valor se usa el predeterminado.
    pub mic: Option<String>,
    /// Poner CABLE Output como micrófono de Windows mientras está abierto.
    pub auto_mic: bool,
    /// Qué micrófonos hay que devolver al cerrar. Se guarda antes de cambiarlos,
    /// por si el programa o el PC se cierran de golpe.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_mics: Option<Previous>,
    /// Volúmenes en porcentaje.
    pub volume: u8,
    pub mic_volume: u16,
    pub monitor: bool,
    pub monitor_volume: u8,
    pub stop_hotkey: Option<Hotkey>,
    pub sounds: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    /// Nombre del archivo dentro de la carpeta de sonidos.
    pub file: String,
    pub volume: u8,
    pub hotkey: Option<Hotkey>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mic: None,
            auto_mic: true,
            previous_mics: None,
            volume: 80,
            mic_volume: 100,
            monitor: true,
            monitor_volume: 50,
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
            mic: Some("Micrófono (Realtek)".into()),
            volume: 35,
            sounds: vec![Entry {
                name: "Risa".into(),
                file: "Risa.mp3".into(),
                volume: 120,
                hotkey: Hotkey::default_for(0),
            }],
            ..Settings::default()
        };
        settings.save(dir.path()).unwrap();
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap(), (settings, false));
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
}
