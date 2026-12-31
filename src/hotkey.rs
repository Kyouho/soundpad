//! Combinaciones de teclas, escritas como "Ctrl+Shift+1".

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{lang, say};

// Mismos valores que MOD_ALT, MOD_CONTROL, MOD_SHIFT y MOD_WIN de Windows.
const ALT: u32 = 1;
const CTRL: u32 = 2;
const SHIFT: u32 = 4;
const WIN: u32 = 8;

const MODIFIERS: [(u32, &str); 4] = [(CTRL, "Ctrl"), (ALT, "Alt"), (SHIFT, "Shift"), (WIN, "Win")];

/// Teclas con nombre y su código virtual de Windows.
const NAMED: [(u32, &str); 21] = [
    (0x08, "Retroceso"),
    (0x13, "Pausa"),
    (0x20, "Espacio"),
    (0x21, "RePag"),
    (0x22, "AvPag"),
    (0x23, "Fin"),
    (0x24, "Inicio"),
    (0x25, "Izquierda"),
    (0x26, "Arriba"),
    (0x27, "Derecha"),
    (0x28, "Abajo"),
    (0x2D, "Insert"),
    (0x2E, "Supr"),
    (0x6A, "Num*"),
    (0x6B, "NumMas"),
    (0x6D, "Num-"),
    (0x6E, "Num."),
    (0x6F, "Num/"),
    (0x09, "Tab"),
    (0x0D, "Enter"),
    (0x91, "BloqDespl"),
];

/// Las que cambian en inglés. Solo para mostrar: en los ajustes van en español.
const ENGLISH: [(&str, &str); 13] = [
    ("Retroceso", "Backspace"),
    ("Pausa", "Pause"),
    ("Espacio", "Space"),
    ("RePag", "PgUp"),
    ("AvPag", "PgDn"),
    ("Fin", "End"),
    ("Inicio", "Home"),
    ("Izquierda", "Left"),
    ("Arriba", "Up"),
    ("Derecha", "Right"),
    ("Abajo", "Down"),
    ("Supr", "Del"),
    ("BloqDespl", "ScrollLock"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Hotkey {
    pub modifiers: u32,
    pub key: u32,
}

impl Hotkey {
    /// Atajo inicial del sonido en la posición `index`: Ctrl+Shift+1 a 9.
    pub fn default_for(index: usize) -> Option<Self> {
        (index < 9).then(|| Self {
            modifiers: CTRL | SHIFT,
            key: b'1' as u32 + index as u32,
        })
    }

    /// Como se le muestra a la persona, en su idioma.
    pub fn label(self) -> String {
        let text = self.to_string();
        if !lang::english() {
            return text;
        }
        let (modifiers, key) = text.rsplit_once('+').unwrap_or(("", &text));
        let Some((_, key)) = ENGLISH.iter().find(|(spanish, _)| *spanish == key) else {
            return text.replace("NumMas", "Num+");
        };
        match modifiers {
            "" => (*key).into(),
            modifiers => format!("{modifiers}+{key}"),
        }
    }

    /// Rechaza las combinaciones que no se pueden escribir o que le quitarían
    /// una tecla normal a todos los programas.
    pub fn checked(self) -> Result<Self, String> {
        let known = parse_key(
            &Self {
                modifiers: 0,
                ..self
            }
            .to_string(),
        ) == Some(self.key);
        if !known {
            return Err(say!(
                "esa tecla no se puede usar como atajo",
                "that key can't be used as a shortcut"
            ));
        }
        let safe_alone = matches!(self.key, 0x70..=0x87 | 0x60..=0x6F | 0x13 | 0x2D | 0x91);
        if self.modifiers & !SHIFT == 0 && !safe_alone {
            return Err(say!(
                "combina esa tecla con Ctrl, Alt o Win, o usa una de F1 a F24",
                "combine that key with Ctrl, Alt or Win, or use F1 to F24"
            ));
        }
        Ok(self)
    }

    pub fn default_stop() -> Self {
        Self {
            modifiers: CTRL | SHIFT,
            key: 0x08,
        }
    }
}

impl FromStr for Hotkey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let mut modifiers = 0;
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            let modifier = MODIFIERS
                .iter()
                .find(|(_, name)| name.eq_ignore_ascii_case(part));
            if let Some((bit, _)) = modifier {
                modifiers |= bit;
            } else if key.is_some() {
                return Err("usa una sola tecla además de Ctrl, Alt, Shift o Win".into());
            } else {
                key =
                    Some(parse_key(part).ok_or_else(|| format!("no conozco la tecla \"{part}\""))?);
            }
        }
        let key = key.ok_or("falta la tecla")?;
        Self { modifiers, key }.checked()
    }
}

fn parse_key(text: &str) -> Option<u32> {
    let upper = text.to_ascii_uppercase();
    if let &[c] = upper.as_bytes()
        && c.is_ascii_alphanumeric()
    {
        return Some(c as u32);
    }
    let number = |prefix: &str| upper.strip_prefix(prefix)?.parse::<u32>().ok();
    if let Some(n @ 1..=24) = number("F") {
        return Some(0x6F + n);
    }
    if let Some(n @ 0..=9) = number("NUM") {
        return Some(0x60 + n);
    }
    NAMED
        .iter()
        .find(|(_, name)| name.eq_ignore_ascii_case(text))
        .map(|(key, _)| *key)
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (bit, name) in MODIFIERS {
            if self.modifiers & bit != 0 {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            0x30..=0x39 | 0x41..=0x5A => write!(f, "{}", self.key as u8 as char),
            0x60..=0x69 => write!(f, "Num{}", self.key - 0x60),
            0x70..=0x87 => write!(f, "F{}", self.key - 0x6F),
            key => {
                let name = NAMED.iter().find(|(k, _)| *k == key);
                write!(f, "{}", name.map_or("?", |(_, name)| name))
            }
        }
    }
}

impl TryFrom<String> for Hotkey {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<Hotkey> for String {
    fn from(hotkey: Hotkey) -> Self {
        hotkey.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for text in [
            "Ctrl+Shift+1",
            "F5",
            "Num0",
            "Alt+NumMas",
            "Ctrl+Alt+Shift+Win+Z",
            "Pausa",
        ] {
            assert_eq!(text.parse::<Hotkey>().unwrap().to_string(), text);
        }
        for (key, _) in NAMED {
            let hotkey = Hotkey {
                modifiers: CTRL,
                key,
            };
            assert_eq!(hotkey.to_string().parse(), Ok(hotkey));
        }
    }

    #[test]
    fn accepts_loose_spelling() {
        let expected = Hotkey {
            modifiers: CTRL | ALT,
            key: 'P' as u32,
        };
        assert_eq!(" ctrl + ALT+p ".parse(), Ok(expected));
    }

    #[test]
    fn rejects_keys_that_would_break_typing() {
        for text in [
            "a", "Shift+a", "1", "Espacio", "Enter", "", "Ctrl", "Ctrl+", "Ctrl+A+B", "F25",
            "Ctrl+ñ",
        ] {
            assert!(text.parse::<Hotkey>().is_err(), "{text}");
        }
    }

    #[test]
    fn rejects_unknown_key_codes() {
        for key in [0x00, 0x1B, 0xC0, 0xFF, 0x88] {
            assert!(
                Hotkey {
                    modifiers: CTRL,
                    key
                }
                .checked()
                .is_err(),
                "{key:#x}"
            );
        }
    }

    #[test]
    fn defaults_are_valid() {
        for i in 0..9 {
            let hotkey = Hotkey::default_for(i).unwrap();
            assert_eq!(hotkey.to_string(), format!("Ctrl+Shift+{}", i + 1));
        }
        assert_eq!(Hotkey::default_for(9), None);
        assert_eq!(Hotkey::default_stop().to_string(), "Ctrl+Shift+Retroceso");
    }
}
