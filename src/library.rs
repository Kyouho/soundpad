//! Lista de sonidos: copia los archivos a la carpeta del soundpad y los lee
//! cuando hacen falta.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    hotkey::Hotkey,
    level::gain_for,
    say,
    settings::{Entry, Settings},
    sound::{self, Clip, Sound},
};

/// Audio decodificado que se conserva para no volver a leerlo.
const CACHE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_SOUND_VOLUME: u8 = 200;

pub struct Library {
    dir: PathBuf,
    pub settings: Settings,
    /// Del usado hace más tiempo al más reciente.
    cache: Vec<(String, Sound)>,
    cache_limit: usize,
}

impl Library {
    /// El segundo valor indica que los ajustes estaban dañados.
    pub fn open(dir: PathBuf) -> Result<(Self, bool), String> {
        let (settings, damaged) = Settings::load(&dir).map_err(|e| {
            say!(
                "no pude leer los ajustes: {e}",
                "couldn't read the settings: {e}"
            )
        })?;
        let library = Self {
            dir,
            settings,
            cache: Vec::new(),
            cache_limit: CACHE_BYTES,
        };
        Ok((library, damaged))
    }

    pub fn save(&self) -> Result<(), String> {
        self.settings.save(&self.dir).map_err(|e| {
            say!(
                "no pude guardar los ajustes: {e}",
                "couldn't save the settings: {e}"
            )
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn sounds_dir(&self) -> PathBuf {
        self.dir.join("sonidos")
    }

    /// Copia el archivo y lo añade al final. Devuelve su posición.
    pub fn add(&mut self, source: &Path) -> Result<usize, String> {
        let name = source
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .ok_or_else(|| say!("la ruta no es un archivo", "the path is not a file"))?;
        self.add_as(source, name)
    }

    /// Como [`Library::add`], con el nombre que eligió la persona.
    pub fn add_as(&mut self, source: &Path, name: String) -> Result<usize, String> {
        let sound: Sound = Arc::new(sound::decode(source)?);
        let base = file_name(&name);
        let extension = source
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();

        let folder = self.sounds_dir();
        let copy_error = |e| {
            say!(
                "no pude copiar el archivo: {e}",
                "couldn't copy the file: {e}"
            )
        };
        fs::create_dir_all(&folder).map_err(copy_error)?;
        let mut file = format!("{base}{extension}");
        let mut number = 2;
        while folder.join(&file).exists() {
            file = format!("{base} ({number}){extension}");
            number += 1;
        }
        fs::copy(source, folder.join(&file)).map_err(copy_error)?;

        let hotkey = (0..9)
            .filter_map(Hotkey::default_for)
            .find(|h| self.hotkey_owner(*h).is_none());
        self.settings.sounds.push(Entry {
            name,
            file: file.clone(),
            hotkey,
            level: Some(gain_for(&sound)),
            ..Entry::default()
        });
        if let Err(error) = self.save() {
            self.settings.sounds.pop();
            let _ = fs::remove_file(folder.join(&file));
            return Err(error);
        }
        self.remember(file, sound);
        Ok(self.settings.sounds.len() - 1)
    }

    /// Quita el sonido y borra la copia; el archivo original no se toca.
    pub fn remove(&mut self, index: usize) -> Result<Entry, String> {
        self.entry(index)?;
        let entry = self.settings.sounds.remove(index);
        if let Err(error) = self.save() {
            self.settings.sounds.insert(index, entry);
            return Err(error);
        }
        self.cache.retain(|(file, _)| *file != entry.file);
        let _ = fs::remove_file(self.sounds_dir().join(&entry.file));
        Ok(entry)
    }

    pub fn entry(&self, index: usize) -> Result<&Entry, String> {
        self.settings.sounds.get(index).ok_or_else(|| {
            say!(
                "no hay un sonido con ese número",
                "there's no sound with that number"
            )
        })
    }

    /// Posición del sonido guardado en `file`, que lo identifica.
    pub fn position(&self, file: &str) -> Option<usize> {
        self.settings.sounds.iter().position(|s| s.file == file)
    }

    /// Audio del sonido, ya recortado, y su volumen propio.
    pub fn sound(&mut self, index: usize) -> Result<(Sound, f32), String> {
        let entry = self.entry(index)?;
        let gain = entry.gain();
        let file = entry.file.clone();
        if let Some(position) = self.cache.iter().position(|(f, _)| *f == file) {
            let hit = self.cache.remove(position);
            let sound = hit.1.clone();
            self.cache.push(hit);
            return Ok((sound, gain));
        }
        let (start, end) = (entry.start, entry.end);
        let mut clip = self.whole(index)?;
        if start > 0 || end.is_some() {
            clip = clip.cut(start, end);
        }
        let sound: Sound = Arc::new(clip);
        self.remember(file, sound.clone());
        Ok((sound, gain))
    }

    /// El audio completo, sin recortar.
    pub fn whole(&self, index: usize) -> Result<Clip, String> {
        sound::decode(&self.sounds_dir().join(&self.entry(index)?.file))
    }

    /// Cambia el nombre y el trozo que suena de `whole`, el audio completo. El
    /// archivo no cambia, así que se puede deshacer. Un nombre vacío no vale.
    pub fn edit(
        &mut self,
        index: usize,
        name: &str,
        whole: &Clip,
        start: u32,
        end: Option<u32>,
    ) -> Result<(), String> {
        let before = self.entry(index)?.clone();
        let name = name.trim();
        if name.is_empty() {
            return Err(say!("escribe un nombre", "type a name"));
        }
        let entry = &mut self.settings.sounds[index];
        entry.name = name.into();
        if (entry.start, entry.end) != (start, end) {
            (entry.start, entry.end) = (start, end);
            // Los de antes de la 0.9.0 siguen sin ajustar.
            if entry.level.is_some() {
                entry.level = Some(gain_for(&whole.cut(start, end)));
            }
        }
        if let Err(error) = self.save() {
            self.settings.sounds[index] = before;
            return Err(error);
        }
        let file = &self.settings.sounds[index].file;
        self.cache.retain(|(f, _)| f != file);
        Ok(())
    }

    /// Lleva un sonido a otra posición de la lista.
    pub fn move_to(&mut self, index: usize, to: usize) -> Result<(), String> {
        self.entry(index)?;
        let to = to.min(self.settings.sounds.len() - 1);
        let entry = self.settings.sounds.remove(index);
        self.settings.sounds.insert(to, entry);
        if let Err(error) = self.save() {
            let entry = self.settings.sounds.remove(to);
            self.settings.sounds.insert(index, entry);
            return Err(error);
        }
        Ok(())
    }

    pub fn set_hotkey(&mut self, index: usize, hotkey: Option<Hotkey>) -> Result<(), String> {
        self.entry(index)?;
        if let Some(owner) = hotkey.and_then(|h| self.hotkey_owner(h))
            && owner != Some(index)
        {
            return Err(match owner {
                Some(i) => used_by(&self.settings.sounds[i].name),
                None => say!(
                    "ese atajo ya lo usa detener todo",
                    "that shortcut is already used by stop all"
                ),
            });
        }
        self.settings.sounds[index].hotkey = hotkey;
        self.save()
    }

    pub fn set_stop_hotkey(&mut self, hotkey: Option<Hotkey>) -> Result<(), String> {
        if let Some(Some(owner)) = hotkey.and_then(|h| self.hotkey_owner(h)) {
            return Err(used_by(&self.settings.sounds[owner].name));
        }
        self.settings.stop_hotkey = hotkey;
        self.save()
    }

    /// `Some(Some(i))` si es del sonido `i`; `Some(None)` si es el de detener.
    fn hotkey_owner(&self, hotkey: Hotkey) -> Option<Option<usize>> {
        if self.settings.stop_hotkey == Some(hotkey) {
            return Some(None);
        }
        let position = self
            .settings
            .sounds
            .iter()
            .position(|s| s.hotkey == Some(hotkey));
        position.map(Some)
    }

    fn remember(&mut self, file: String, sound: Sound) {
        self.cache.push((file, sound));
        let mut total: usize = self.cache.iter().map(|(_, s)| s.bytes()).sum();
        while total > self.cache_limit && self.cache.len() > 1 {
            total -= self.cache.remove(0).1.bytes();
        }
    }
}

fn used_by(name: &str) -> String {
    say!(
        "ese atajo ya lo usa \"{name}\"",
        "that shortcut is already used by \"{name}\""
    )
}

/// El nombre, sin lo que Windows no admite en un archivo.
fn file_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .take(100)
        .collect();
    match clean.trim().trim_end_matches('.') {
        "" => "sonido".into(),
        clean => clean.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::tests::write_tone;

    fn library() -> (tempfile::TempDir, Library, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("Mi sonido.wav");
        write_tone(&source, 0.1);
        let (library, _) = Library::open(dir.path().join("datos")).unwrap();
        (dir, library, source)
    }

    #[test]
    fn adds_reopens_and_removes() {
        let (dir, mut library, source) = library();
        assert_eq!(library.add(&source), Ok(0));
        assert_eq!(library.add(&source), Ok(1));
        std::fs::remove_file(&source).unwrap();

        let (mut library, _) = Library::open(dir.path().join("datos")).unwrap();
        let sounds = &library.settings.sounds;
        assert_eq!(sounds[0].file, "Mi sonido.wav");
        assert_eq!(sounds[1].file, "Mi sonido (2).wav");
        assert_eq!(sounds[1].hotkey, Hotkey::default_for(1));
        assert_eq!(library.sound(1).unwrap().0.samples.len(), 4_410);

        library.remove(0).unwrap();
        assert!(!library.sounds_dir().join("Mi sonido.wav").exists());
        assert!(library.sound(0).is_ok());
        assert!(library.sound(1).is_err());
    }

    #[test]
    fn keeps_the_chosen_name() {
        let (_dir, mut library, source) = library();
        let index = library.add_as(&source, "¿Qué? a/b".into()).unwrap();
        let entry = library.entry(index).unwrap();
        assert_eq!((&*entry.name, &*entry.file), ("¿Qué? a/b", "¿Qué_ a_b.wav"));
        assert!(library.sound(index).is_ok());
        assert_eq!(file_name(" .. "), "sonido");
    }

    #[test]
    fn plays_the_chosen_part() {
        let (dir, mut library, source) = library();
        library.add(&source).unwrap();
        let whole = library.whole(0).unwrap();
        library.edit(0, " Otro ", &whole, 20, Some(70)).unwrap();
        assert_eq!(library.entry(0).unwrap().name, "Otro");
        assert!(library.edit(0, " ", &whole, 0, None).is_err());
        assert_eq!(library.sound(0).unwrap().0.samples.len(), 2_205);

        let (mut library, _) = Library::open(dir.path().join("datos")).unwrap();
        assert_eq!(library.sound(0).unwrap().0.samples.len(), 2_205);
        assert_eq!(library.whole(0).unwrap().samples.len(), 4_410);
        library.edit(0, "Otro", &whole, 0, None).unwrap();
        assert_eq!(library.sound(0).unwrap().0.samples.len(), 4_410);
    }

    #[test]
    fn levels_only_new_sounds() {
        let (_dir, mut library, source) = library();
        library.add(&source).unwrap();
        let level = library.entry(0).unwrap().level.unwrap();
        assert!(level != 1.0);
        assert_eq!(library.entry(0).unwrap().volume, 100);
        assert_eq!(library.sound(0).unwrap().1, level);

        library.settings.sounds[0].level = None;
        let whole = library.whole(0).unwrap();
        library.edit(0, "x", &whole, 20, None).unwrap();
        assert_eq!(library.entry(0).unwrap().level, None);
        assert_eq!(library.sound(0).unwrap().1, 1.0);
    }

    #[test]
    fn moves_keeping_hotkeys() {
        let (dir, mut library, source) = library();
        for _ in 0..3 {
            library.add(&source).unwrap();
        }
        let before = library.settings.sounds.clone();
        library.move_to(0, 2).unwrap();
        let (mut library, _) = Library::open(dir.path().join("datos")).unwrap();
        let order = [&before[1], &before[2], &before[0]].map(Clone::clone);
        assert_eq!(library.settings.sounds, order);
        library.move_to(2, 0).unwrap();
        assert_eq!(library.settings.sounds, before);
        library.move_to(0, 99).unwrap();
        assert_eq!(library.settings.sounds, order);
        assert!(library.move_to(9, 0).is_err());
    }

    #[test]
    fn reuses_freed_hotkey() {
        let (_dir, mut library, source) = library();
        for _ in 0..3 {
            library.add(&source).unwrap();
        }
        library.remove(1).unwrap();
        let index = library.add(&source).unwrap();
        assert_eq!(library.entry(index).unwrap().hotkey, Hotkey::default_for(1));
    }

    #[test]
    fn rejects_duplicate_hotkeys() {
        let (_dir, mut library, source) = library();
        library.add(&source).unwrap();
        library.add(&source).unwrap();
        assert!(library.set_hotkey(1, Hotkey::default_for(0)).is_err());
        assert!(library.set_hotkey(1, Some(Hotkey::default_stop())).is_err());
        assert!(library.set_hotkey(0, Hotkey::default_for(0)).is_ok());
        assert!(library.set_stop_hotkey(Hotkey::default_for(0)).is_err());
        assert!(library.set_stop_hotkey("F6".parse().ok()).is_ok());
        assert!(library.set_hotkey(1, "F5".parse().ok()).is_ok());
    }

    #[test]
    fn cache_stays_within_limit() {
        let (_dir, mut library, source) = library();
        library.cache_limit = 20_000;
        for _ in 0..5 {
            library.add(&source).unwrap();
        }
        assert_eq!(library.cache.len(), 2);
        assert!(library.sound(0).is_ok());
        assert_eq!(library.cache.last().unwrap().0, "Mi sonido.wav");
    }

    #[test]
    fn bad_file_changes_nothing() {
        let (dir, mut library, _) = library();
        let bad = dir.path().join("malo.mp3");
        std::fs::write(&bad, "nada").unwrap();
        assert!(library.add(&bad).is_err());
        assert!(library.settings.sounds.is_empty());
        assert!(!library.sounds_dir().exists());
    }
}
