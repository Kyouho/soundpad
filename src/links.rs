//! Baja el sonido de un link de una red social.
//!
//! Casi todo lo hace yt-dlp, que se descarga de su página oficial la primera vez y
//! se renueva cuando un link falla, porque las redes cambian seguido. X y los
//! TikTok de fotos van aparte: yt-dlp no puede con ellos.

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    thread,
    time::{Duration, SystemTime},
};

use serde_json::Value;
use sha2::{Digest, Sha256};
use ureq::ResponseExt;

use crate::{
    say,
    sound::MAX_SECONDS,
    update::{agent, copy, get},
};

const TOOL_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
const SUMS_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/SHA2-256SUMS";
const MAX_TOOL: u64 = 100 * 1024 * 1024;
const MAX_MEDIA: u64 = 100 * 1024 * 1024;
const MAX_PAGE: u64 = 10 * 1024 * 1024;
/// Se renueva sola al pasar este tiempo.
const TOOL_OLD: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Si un link falla, se renueva y se reintenta, salvo que sea así de reciente.
const TOOL_FRESH: Duration = Duration::from_secs(60 * 60);
const PHOTO_ATTEMPTS: u32 = 8;
/// TikTok no da sus páginas a programas desconocidos.
const BROWSER: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36";

/// Ejecuta un programa hasta que termine, falle o se active la señal de cancelar.
/// Devuelve si terminó bien; lo que escriba como error queda en el archivo.
pub type Run = fn(&mut Command, &Path, &AtomicBool) -> Result<bool, String>;

/// Lo bajado. Al soltarlo se borra: hay que copiarlo antes.
#[derive(Debug)]
pub struct Found {
    pub file: PathBuf,
    pub title: String,
    _work: Work,
}

/// Carpeta de una descarga.
#[derive(Debug)]
struct Work(PathBuf);

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Links {
    dir: PathBuf,
    run: Run,
}

impl Links {
    pub fn new(data: &Path, run: Run) -> Self {
        Self {
            dir: data.join("links"),
            run,
        }
    }

    /// Borra lo que quedó de descargas interrumpidas.
    pub fn clean(&self) {
        let _ = fs::remove_dir_all(self.downloads());
    }

    fn downloads(&self) -> PathBuf {
        self.dir.join("bajando")
    }

    pub fn download(
        &self,
        text: &str,
        cancel: &AtomicBool,
        status: impl Fn(String),
    ) -> Result<Found, String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let url = clean_url(text)
            .ok_or_else(|| say!("eso no parece un link", "that doesn't look like a link"))?;
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let work = Work(self.downloads().join(number.to_string()));
        fs::create_dir_all(&work.0).map_err(|e| disk(&e))?;

        status(say!("Bajando el sonido…", "Downloading the sound…"));
        let url = follow_short(url);
        let (file, title) = if let Some(id) = photo_id(&url) {
            tiktok_photo(&id, &work.0, cancel)?
        } else {
            // Si X falla por aquí, yt-dlp todavía puede servir.
            match tweet(&url, &work.0, cancel) {
                Ok(found) => found,
                Err(_) => self.with_tool(&url, &work.0, cancel, &status)?,
            }
        };
        check(cancel)?;
        Ok(Found {
            file,
            title: clean_title(&title),
            _work: work,
        })
    }

    fn with_tool(
        &self,
        url: &str,
        work: &Path,
        cancel: &AtomicBool,
        status: &impl Fn(String),
    ) -> Result<(PathBuf, String), String> {
        let tool = self.dir.join("yt-dlp.exe");
        let age = || {
            let modified = fs::metadata(&tool).and_then(|m| m.modified()).ok()?;
            Some(
                SystemTime::now()
                    .duration_since(modified)
                    .unwrap_or_default(),
            )
        };
        let old = age();
        if old.is_none_or(|age| age > TOOL_OLD) {
            status(say!(
                "Preparando las descargas. Solo pasa de vez en cuando…",
                "Getting downloads ready. This only happens once in a while…"
            ));
            let fetched = self.fetch_tool(&tool, cancel);
            check(cancel)?;
            // La vieja aún puede servir.
            if old.is_none() {
                fetched?;
            }
            status(say!("Bajando el sonido…", "Downloading the sound…"));
        }
        let error = match self.run_tool(&tool, url, work, cancel) {
            Ok(found) => return Ok(found),
            Err(error) => error,
        };
        check(cancel)?;
        if !error.retry || age().is_some_and(|age| age < TOOL_FRESH) {
            return Err(error.message);
        }
        status(say!(
            "Actualizando las descargas para reintentar…",
            "Updating downloads to try again…"
        ));
        if self.fetch_tool(&tool, cancel).is_err() {
            check(cancel)?;
            return Err(error.message);
        }
        status(say!("Bajando el sonido…", "Downloading the sound…"));
        self.run_tool(&tool, url, work, cancel)
            .map_err(|e| e.message)
    }

    fn fetch_tool(&self, tool: &Path, cancel: &AtomicBool) -> Result<(), String> {
        let failed = |e: String| {
            say!(
                "no pude preparar las descargas: {e}",
                "couldn't get downloads ready: {e}"
            )
        };
        let partial = self.dir.join("yt-dlp.tmp");
        let agent = agent(true);
        save(&agent, TOOL_URL, &partial, MAX_TOOL, cancel).map_err(failed)?;
        let sums = page(&agent, SUMS_URL).map_err(failed)?;
        let content = fs::read(&partial).map_err(|e| failed(e.to_string()))?;
        if !matches_sum(&content, &String::from_utf8_lossy(&sums), "yt-dlp.exe") {
            let _ = fs::remove_file(&partial);
            return Err(failed(say!(
                "el archivo no coincide con el oficial",
                "the file doesn't match the official one"
            )));
        }
        fs::rename(&partial, tool).map_err(|e| failed(e.to_string()))
    }

    fn run_tool(
        &self,
        tool: &Path,
        url: &str,
        work: &Path,
        cancel: &AtomicBool,
    ) -> Result<(PathBuf, String), ToolError> {
        let errors = work.join("errores.txt");
        let output = work.join("salida");
        let _ = fs::remove_dir_all(&output);
        let mut command = Command::new(tool);
        command
            .args(arguments(url))
            .arg("-o")
            .arg(output.join("%(title).80B.%(ext)s"))
            .arg("--")
            .arg(url);
        let finished = (self.run)(&mut command, &errors, cancel).map_err(|message| ToolError {
            message,
            retry: false,
        })?;
        let file = fs::read_dir(&output)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|e| e != "part" && e != "ytdl"));
        match file {
            Some(file) if finished => {
                let title = file.file_stem().unwrap_or_default().to_string_lossy();
                Ok((file.clone(), title.into_owned()))
            }
            // Terminó bien sin bajar nada: no pasó los filtros de `arguments`.
            _ if finished => Err(ToolError {
                message: say!(
                    "dura más de 5 minutos, es muy pesado o está en vivo",
                    "it's over 5 minutes, too big or a live stream"
                ),
                retry: false,
            }),
            _ => Err(explain(&fs::read_to_string(&errors).unwrap_or_default())),
        }
    }
}

/// Compara con la lista "huella  archivo" que yt-dlp publica con cada versión.
fn matches_sum(content: &[u8], sums: &str, name: &str) -> bool {
    let expected = sums.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        let sum = words.next()?;
        (words.next()?.trim_start_matches('*') == name).then_some(sum)
    });
    let actual: String = Sha256::digest(content)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    expected.is_some_and(|sum| sum.eq_ignore_ascii_case(&actual))
}

struct ToolError {
    message: String,
    /// Con un yt-dlp más nuevo podría funcionar.
    retry: bool,
}

fn arguments(url: &str) -> Vec<String> {
    // El "solo audio" de TikTok es la canción, sin lo que se dice en el video.
    let format = if host(url).ends_with("tiktok.com") {
        "b[height<=720]/b"
    } else {
        // Primero lo que se lee sin convertir; el video entero, de último.
        "ba[acodec~='^(mp4a|aac)'][protocol^=http]/ba[ext=mp3]/ba[acodec~='^(mp4a|aac)']\
         /b[height<=720]/b/ba"
    };
    let filter = format!("!is_live & duration<=?{MAX_SECONDS}");
    let size = MAX_MEDIA.to_string();
    [
        "--ignore-config",
        "--no-playlist",
        "--playlist-items",
        "1",
        "--no-warnings",
        "--quiet",
        "--socket-timeout",
        "20",
        "--windows-filenames",
        "--no-mtime",
        "--match-filter",
        &filter,
        "--max-filesize",
        &size,
        "-f",
        format,
    ]
    .map(String::from)
    .into()
}

/// Traduce el error de yt-dlp a algo que la persona pueda usar.
fn explain(errors: &str) -> ToolError {
    let line = errors
        .lines()
        .rev()
        .find(|line| line.starts_with("ERROR"))
        .unwrap_or_default()
        .to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| line.contains(word));
    let (message, retry) = if has(&["login", "log in", "sign in", "cookies", "authentication"]) {
        (
            say!(
                "ese sitio pide una cuenta para ver ese link",
                "that site needs an account to open that link"
            ),
            true,
        )
    } else if has(&[
        "private",
        "removed",
        "deleted",
        "unavailable",
        "not available",
    ]) {
        (
            say!(
                "ese link es privado o ya no existe",
                "that link is private or no longer exists"
            ),
            true,
        )
    } else if has(&["unsupported url", "no video", "there is no"]) {
        (
            say!(
                "no encontré ningún sonido en ese link",
                "couldn't find any sound in that link"
            ),
            true,
        )
    } else if has(&[
        "getaddrinfo",
        "timed out",
        "failed to resolve",
        "connection",
    ]) {
        (
            say!(
                "no hay internet o el sitio no responde",
                "there's no internet or the site isn't responding"
            ),
            false,
        )
    } else {
        (
            say!(
                "no pude sacar el sonido de ese link. Revisa que sea público",
                "couldn't get the sound from that link. Check that it's public"
            ),
            true,
        )
    };
    ToolError { message, retry }
}

/// X no deja entrar a yt-dlp; FxTwitter da el archivo directo.
fn tweet(url: &str, work: &Path, cancel: &AtomicBool) -> Result<(PathBuf, String), String> {
    let (user, id) = tweet_id(url).ok_or("no es de X")?;
    let agent = agent(true);
    let api = format!("https://api.fxtwitter.com/{user}/status/{id}");
    let data: Value = serde_json::from_slice(&page(&agent, &api)?).map_err(|e| e.to_string())?;
    let tweet = &data["tweet"];
    let video = tweet["media"]["all"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|media| media["type"] == "video")
        .ok_or("no tiene video")?;
    let link = video["url"].as_str().ok_or("no tiene video")?;
    let file = work.join("video.mp4");
    save(&agent, link, &file, MAX_MEDIA, cancel)?;
    let title = tweet["text"].as_str().filter(|t| !t.trim().is_empty());
    let title = title.or(tweet["author"]["name"].as_str());
    Ok((file, title.unwrap_or_default().into()))
}

/// Los links cortos de TikTok no dicen si son de video o de fotos.
fn follow_short(url: String) -> String {
    let short = host(&url).ends_with("tiktok.com")
        && !["/video/", "/photo/"].iter().any(|kind| url.contains(kind));
    if !short {
        return url;
    }
    match agent(true).get(&url).call() {
        Ok(response) => response.get_uri().to_string(),
        Err(_) => url,
    }
}

/// Los TikTok de fotos traen su canción en la página.
fn tiktok_photo(id: &str, work: &Path, cancel: &AtomicBool) -> Result<(PathBuf, String), String> {
    let agent = agent(true);
    let partial = work.join("cancion");
    // A ratos, casi la mitad de las veces, responde con una página vacía.
    let mut attempt = 0;
    let title = loop {
        let html = page(&agent, &format!("https://www.tiktok.com/@x/video/{id}"));
        let found = html.and_then(|html| {
            let (song, title) = photo_song(&String::from_utf8_lossy(&html)).ok_or("sin canción")?;
            save(&agent, &song, &partial, MAX_MEDIA, cancel)?;
            Ok(title)
        });
        attempt += 1;
        match found {
            Ok(title) => break title,
            Err(_) => check(cancel)?,
        }
        if attempt == PHOTO_ATTEMPTS {
            return Err(say!(
                "TikTok no respondió. Inténtalo otra vez en un momento",
                "TikTok didn't respond. Try again in a moment"
            ));
        }
        thread::sleep(Duration::from_secs(1));
    };
    // Dice ser MP3, pero suele ser M4A.
    let mut start = [0; 8];
    let read = fs::File::open(&partial).and_then(|mut f| f.read_exact(&mut start));
    let m4a = read.is_ok() && &start[4..] == b"ftyp";
    let file = partial.with_extension(if m4a { "m4a" } else { "mp3" });
    fs::rename(&partial, &file).map_err(|e| disk(&e))?;
    Ok((file, title))
}

fn photo_song(html: &str) -> Option<(String, String)> {
    let start = html.find(r#"id="__UNIVERSAL_DATA_FOR_REHYDRATION__""#)?;
    let json = &html[start..];
    let json = &json[json.find('>')? + 1..];
    let data: Value = serde_json::from_str(&json[..json.find("</script>")?]).ok()?;
    let item = &data["__DEFAULT_SCOPE__"]["webapp.video-detail"]["itemInfo"]["itemStruct"];
    let song = item["music"]["playUrl"]
        .as_str()
        .filter(|s| !s.is_empty())?;
    let title = item["desc"].as_str().filter(|t| !clean_title(t).is_empty());
    let title = title.or(item["music"]["title"].as_str());
    Some((song.into(), title.unwrap_or_default().into()))
}

fn request(agent: &ureq::Agent, url: &str) -> Result<impl Read + use<>, String> {
    let headers: &[(&str, &str)] = if host(url).contains("tiktok") {
        &[
            ("User-Agent", BROWSER),
            ("Referer", "https://www.tiktok.com/"),
        ]
    } else {
        &[]
    };
    get(agent, url, headers)
}

fn page(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let mut content = Vec::new();
    copy(&mut request(agent, url)?, &mut content, MAX_PAGE)?;
    Ok(content)
}

fn save(
    agent: &ureq::Agent,
    url: &str,
    path: &Path,
    limit: u64,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let reader = request(agent, url)?;
    let mut file = fs::File::create(path).map_err(|e| disk(&e))?;
    copy(&mut Cancellable { reader, cancel }, &mut file, limit)
}

struct Cancellable<'a, R> {
    reader: R,
    cancel: &'a AtomicBool,
}

impl<R: Read> Read for Cancellable<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // No `Interrupted`: con ese, `io::copy` vuelve a intentarlo.
        check(self.cancel).map_err(io::Error::other)?;
        self.reader.read(buffer)
    }
}

fn check(cancel: &AtomicBool) -> Result<(), String> {
    match cancel.load(Ordering::Relaxed) {
        true => Err(say!("cancelado", "cancelled")),
        false => Ok(()),
    }
}

fn disk(error: &io::Error) -> String {
    say!(
        "no pude guardar la descarga: {error}",
        "couldn't save the download: {error}"
    )
}

/// El link que haya en el texto, aunque venga sin `https://` o entre palabras.
fn clean_url(text: &str) -> Option<String> {
    let words = || text.split_whitespace();
    let word = words()
        .find(|w| w.starts_with("https://") || w.starts_with("http://"))
        .or_else(|| words().find(|w| w.contains('.') && w.contains('/') && !w.contains("://")))?
        .trim_end_matches([')', '.', ',', '!', '"', '>']);
    let url = if word.contains("://") {
        word.to_owned()
    } else {
        format!("https://{word}")
    };
    host(&url).contains('.').then_some(url)
}

fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    host.to_lowercase()
}

fn path_parts(url: &str) -> Vec<&str> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    path.split('/').skip(1).collect()
}

fn tweet_id(url: &str) -> Option<(&str, &str)> {
    let host = host(url);
    let host = host
        .trim_start_matches("www.")
        .trim_start_matches("mobile.");
    let known = [
        "x.com",
        "twitter.com",
        "fxtwitter.com",
        "vxtwitter.com",
        "fixupx.com",
    ];
    match path_parts(url)[..] {
        [user, "status", id, ..] if known.contains(&host) && is_number(id) => Some((user, id)),
        _ => None,
    }
}

fn photo_id(url: &str) -> Option<String> {
    match path_parts(url)[..] {
        [_, "photo", id, ..] if is_number(id) => Some(id.into()),
        _ => None,
    }
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// Primera línea, sin etiquetas ni links, y corta.
fn clean_title(title: &str) -> String {
    let line = title.lines().map(str::trim).find(|l| !l.is_empty());
    let words = line.unwrap_or_default().split_whitespace();
    let words: Vec<&str> = words
        .filter(|w| !w.starts_with(['#', '@']) && !w.starts_with("http"))
        .collect();
    let mut short = String::new();
    for word in words {
        if !short.is_empty() && short.chars().count() + word.chars().count() > 50 {
            break;
        }
        if !short.is_empty() {
            short.push(' ');
        }
        short.extend(word.chars().take(50));
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_link() {
        let same = "https://www.tiktok.com/@a/video/1?x=2";
        assert_eq!(clean_url(same).as_deref(), Some(same));
        assert_eq!(
            clean_url("mira esto https://youtu.be/abc).").as_deref(),
            Some("https://youtu.be/abc")
        );
        assert_eq!(
            clean_url(" vt.tiktok.com/ZS/ ").as_deref(),
            Some("https://vt.tiktok.com/ZS/")
        );
        for bad in [
            "",
            "hola",
            "https://",
            "file:///C:/a.mp3",
            "-o x",
            "--exec=a",
        ] {
            assert_eq!(clean_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn checks_the_official_sum() {
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let sums = format!("{}  yt-dlp\n{abc}  yt-dlp.exe\n", "0".repeat(64));
        assert!(matches_sum(b"abc", &sums, "yt-dlp.exe"));
        assert!(!matches_sum(b"abd", &sums, "yt-dlp.exe"));
        assert!(!matches_sum(b"abc", &sums, "yt-dlp"));
        assert!(!matches_sum(b"abc", "", "yt-dlp.exe"));
    }

    #[test]
    fn recognizes_tweets_and_photos() {
        let id = |url| tweet_id(url);
        assert_eq!(id("https://x.com/a/status/12?s=20"), Some(("a", "12")));
        assert_eq!(
            id("https://mobile.twitter.com/a/status/12/video/1"),
            Some(("a", "12"))
        );
        assert_eq!(id("https://x.com/a"), None);
        assert_eq!(id("https://otro.com/a/status/12"), None);
        let photo = photo_id("https://www.tiktok.com/@a.b/photo/7694?_r=1");
        assert_eq!(photo.as_deref(), Some("7694"));
        assert_eq!(photo_id("https://www.tiktok.com/@a/video/123"), None);
    }

    #[test]
    fn reads_the_song_of_a_photo_post() {
        let html = r#"<script id="__UNIVERSAL_DATA_FOR_REHYDRATION__" type="application/json">{"__DEFAULT_SCOPE__":{"webapp.video-detail":{"itemInfo":{"itemStruct":{"desc":"  #fyp","music":{"title":"Canción","playUrl":"https://a/b"}}}}}}</script>"#;
        assert_eq!(
            photo_song(html),
            Some(("https://a/b".into(), "Canción".into()))
        );
        assert_eq!(photo_song("<html></html>"), None);
    }

    #[test]
    fn shortens_titles() {
        assert_eq!(
            clean_title("Risa malvada #fyp @ana https://t.co/x"),
            "Risa malvada"
        );
        assert_eq!(clean_title("\n Hola \n mundo"), "Hola");
        assert_eq!(clean_title("#fyp"), "");
        assert!(clean_title(&"palabra ".repeat(20)).chars().count() <= 50);
    }

    #[test]
    fn tiktok_uses_the_video_sound() {
        let format = |url| arguments(url).pop().unwrap();
        assert!(format("https://vt.tiktok.com/a").starts_with("b["));
        assert!(format("https://youtu.be/a").starts_with("ba["));
    }

    /// Hace falta internet.
    #[test]
    #[ignore]
    fn downloads_a_photo_post_without_the_tool() {
        let dir = tempfile::tempdir().unwrap();
        let (file, title) =
            tiktok_photo("7694284742786682145", dir.path(), &AtomicBool::new(false)).unwrap();
        assert_eq!(title, "sonido original");
        assert!(!crate::sound::decode(&file).unwrap().is_silent());
    }

    /// Hace falta internet: `cargo test --release --lib links -- --ignored`.
    #[test]
    #[ignore]
    fn downloads_from_x_without_the_tool() {
        let dir = tempfile::tempdir().unwrap();
        let links = Links::new(dir.path(), |_, _, _| Err("sin yt-dlp".into()));
        let url = "https://x.com/SpaceX/status/1732824684683784516";
        let found = links
            .download(url, &AtomicBool::new(false), |_| {})
            .unwrap();
        assert!(crate::sound::decode(&found.file).is_ok());
        let folder = found.file.parent().unwrap().to_owned();
        drop(found);
        assert!(!folder.exists());
    }
}
