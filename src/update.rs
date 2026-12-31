//! Actualización automática: buscar, bajar, comprobar la firma e instalar.
//!
//! Se baja con la app abierta y solo se instala al cerrarla, al abrirla o cuando
//! la persona lo pide. Windows no deja escribir un programa abierto: instala el
//! programa nuevo, ejecutado desde la carpeta de datos con [`INSTALL_ARG`].

use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
    time::Duration,
};

use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use ureq::Agent;

/// Primer argumento del programa nuevo cuando debe instalarse.
pub const INSTALL_ARG: &str = "--instalar";
/// Abrir sin intentar instalar, para no repetir sin fin una instalación fallida.
pub const SKIP_ARG: &str = "--sin-instalar";

const READY: &str = "lista.json";
const PARTIAL: &str = "descarga.tmp";
const BACKUP: &str = "anterior.exe";
/// Existe mientras se escribe el programa. Si quedó ahí, se cortó a la mitad.
const WRITING: &str = "instalando";
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_PROGRAM: u64 = 200 * 1024 * 1024;
const FRESH: &[(&str, &str)] = &[("Cache-Control", "no-cache")];
/// Sin recibir nada durante este tiempo, se corta.
const STALLED: Duration = Duration::from_secs(20);

/// Siempre lleva al anuncio de la última versión publicada.
const URL: &str = "https://github.com/Kyouho/soundpad/releases/latest/download/version.json";
/// Comentario y llave pública de minisign.
const KEY: &str = include_str!("../llave.pub");
const EVERY: Duration = Duration::from_secs(15 * 60);

/// De dónde vienen las versiones y con qué llave se comprueban.
#[derive(Clone)]
pub struct Source {
    pub url: String,
    pub key: String,
    pub every: Duration,
}

impl Source {
    /// Para probar con otro servidor y otra llave, se compila con
    /// `SOUNDPAD_VERSIONES`, `SOUNDPAD_LLAVE` y `SOUNDPAD_CADA_SEGUNDOS`.
    pub fn built_in() -> Self {
        let key = option_env!("SOUNDPAD_LLAVE").or(KEY.lines().nth(1));
        let every = option_env!("SOUNDPAD_CADA_SEGUNDOS").and_then(|s| s.parse().ok());
        Self {
            url: option_env!("SOUNDPAD_VERSIONES").unwrap_or(URL).into(),
            key: key.unwrap_or_default().into(),
            every: every.map_or(EVERY, Duration::from_secs),
        }
    }
}

/// Compara números: 0.10.0 es mayor que 0.9.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|part| {
            let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| part.parse().ok()).flatten()
        });
        let version = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Self(version))
    }

    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("la versión tiene tres números")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// El archivo que anuncia la última versión.
#[derive(Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub url: String,
    /// Contenido del `.minisig`.
    pub signature: String,
}

/// Lo que debe decir el comentario firmado, para que nadie anuncie un programa
/// viejo con un número nuevo.
pub fn signed_comment(version: Version) -> String {
    format!("soundpad {version}")
}

fn verify(program: &[u8], manifest: &Manifest, key: &str) -> Result<Version, String> {
    let version = Version::parse(&manifest.version).ok_or("versión mal escrita")?;
    let key = PublicKey::from_base64(key).map_err(|e| format!("llave pública: {e}"))?;
    let signature = Signature::decode(&manifest.signature).map_err(|e| format!("firma: {e}"))?;
    key.verify(program, &signature, false)
        .map_err(|e| format!("firma: {e}"))?;
    if signature.trusted_comment() != signed_comment(version) {
        return Err("la firma es de otra versión".into());
    }
    Ok(version)
}

/// Una versión comprobada y lista para instalar.
pub struct Ready {
    pub version: Version,
    pub program: PathBuf,
}

pub struct Updater {
    dir: PathBuf,
    source: Source,
    current: Version,
    /// Firma del último anuncio rechazado, para no bajarlo otra vez.
    rejected: Mutex<String>,
}

impl Updater {
    pub fn new(data: &Path, source: Source, current: Version) -> Self {
        Self {
            dir: data.join("actualizacion"),
            source,
            current,
            rejected: Mutex::default(),
        }
    }

    pub fn every(&self) -> Duration {
        self.source.every
    }

    fn program(&self, version: Version) -> PathBuf {
        self.dir.join(format!("soundpad-{version}.exe"))
    }

    /// La versión bajada, si es mayor que esta y su firma sigue siendo buena.
    pub fn ready(&self) -> Option<Ready> {
        let manifest: Manifest =
            serde_json::from_slice(&fs::read(self.dir.join(READY)).ok()?).ok()?;
        let version = Version::parse(&manifest.version).filter(|v| *v > self.current)?;
        let program = self.program(version);
        verify(&fs::read(&program).ok()?, &manifest, &self.source.key).ok()?;
        Some(Ready { version, program })
    }

    /// Busca una versión mayor que la instalada y que la ya bajada. Al volver, la
    /// que haya encontrado está comprobada y lista.
    pub fn check(&self) -> Result<Option<Version>, String> {
        let ready = self.ready().map(|r| r.version);
        self.clean(ready);
        // Solo en pruebas se usa un servidor de este mismo PC, sin HTTPS.
        let local = self.source.url.starts_with("http://127.0.0.1:");
        let agent = agent(!local);

        let mut manifest = Vec::new();
        let mut response = get(&agent, &self.source.url, FRESH)?;
        copy(&mut response, &mut manifest, MAX_MANIFEST)?;
        let manifest: Manifest =
            serde_json::from_slice(&manifest).map_err(|_| "el anuncio no se entiende")?;
        let announced = Version::parse(&manifest.version).ok_or("versión mal escrita")?;
        if announced <= ready.unwrap_or(self.current) {
            return Ok(None);
        }
        let mut rejected = self.rejected.lock().unwrap_or_else(|e| e.into_inner());
        if !rejected.is_empty() && *rejected == manifest.signature {
            return Err("esa versión ya se rechazó por su firma".into());
        }

        fs::create_dir_all(&self.dir).map_err(text)?;
        let partial = self.dir.join(PARTIAL);
        let mut file = fs::File::create(&partial).map_err(text)?;
        copy(
            &mut get(&agent, &manifest.url, FRESH)?,
            &mut file,
            MAX_PROGRAM,
        )?;
        file.sync_all().map_err(text)?;
        drop(file);
        let checked = fs::read(&partial)
            .map_err(text)
            .and_then(|program| verify(&program, &manifest, &self.source.key));
        if let Err(error) = checked {
            let _ = fs::remove_file(&partial);
            rejected.clone_from(&manifest.signature);
            return Err(error);
        }
        fs::rename(&partial, self.program(announced)).map_err(text)?;
        // De último: hasta aquí seguía lista la anterior.
        let list = self.dir.join("lista.tmp");
        fs::write(&list, serde_json::to_vec(&manifest).map_err(text)?).map_err(text)?;
        fs::rename(list, self.dir.join(READY)).map_err(text)?;
        self.clean(Some(announced));
        Ok(Some(announced))
    }

    /// Borra descargas que ya no sirven. Lo que esté en uso queda para la próxima.
    fn clean(&self, ready: Option<Version>) {
        let keep = ready.map(|v| self.program(v));
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let needed =
                Some(&path) == keep.as_ref() || name == BACKUP || (name == READY && keep.is_some());
            if !needed {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn agent(https_only: bool) -> Agent {
    let config = Agent::config_builder()
        .https_only(https_only)
        .user_agent("soundpad")
        .timeout_resolve(Some(STALLED))
        .timeout_connect(Some(STALLED))
        .timeout_recv_response(Some(STALLED))
        .timeout_per_read(Some(STALLED))
        .timeout_global(Some(Duration::from_secs(15 * 60)));
    // Usa los certificados y el cifrado de Windows.
    #[cfg(windows)]
    let config = config.tls_config(
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build(),
    );
    config.build().new_agent()
}

pub(crate) fn get(
    agent: &Agent,
    url: &str,
    headers: &[(&str, &str)],
) -> Result<impl Read + use<>, String> {
    let request = headers
        .iter()
        .fold(agent.get(url), |request, (name, value)| {
            request.header(*name, *value)
        });
    let response = request.call().map_err(text)?;
    let expected = response.body().content_length();
    let reader = response.into_body().into_reader();
    Ok(Exact { reader, expected })
}

/// Falla si la descarga termina antes de lo anunciado.
struct Exact<R> {
    reader: R,
    expected: Option<u64>,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.reader.read(buffer)?;
        if let Some(left) = &mut self.expected {
            if count == 0 && *left > 0 && !buffer.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            *left = left.saturating_sub(count as u64);
        }
        Ok(count)
    }
}

pub(crate) fn copy(from: &mut impl Read, to: &mut impl Write, limit: u64) -> Result<(), String> {
    let copied = io::copy(&mut from.take(limit + 1), to).map_err(text)?;
    if copied > limit {
        return Err("el archivo es demasiado grande".into());
    }
    Ok(())
}

/// Copia `new` sobre `target` en cuanto se cierre. Escribe en el mismo archivo,
/// sin crear otros al lado, para que su icono no se mueva del escritorio. Si algo
/// falla, deja el programa anterior. Tras un corte, basta con volver a llamarla.
pub fn install(new: &Path, target: &Path, data: &Path, patience: Duration) -> Result<(), String> {
    let program = fs::read(new).map_err(text)?;
    let mut previous = fs::read(target).map_err(text)?;
    let dir = data.join("actualizacion");
    let writing = dir.join(WRITING);
    if program == previous {
        let _ = fs::remove_file(writing);
        return Ok(());
    }
    fs::create_dir_all(&dir).map_err(text)?;
    if writing.exists() {
        // `target` está a medias: el bueno es el que se guardó antes del corte.
        previous = fs::read(dir.join(BACKUP)).map_err(text)?;
    } else {
        write_synced(&dir.join(BACKUP), &previous).map_err(text)?;
    }

    // Mientras el programa siga abierto, Windows no deja ni empezar a escribir y
    // responde ERROR_SHARING_VIOLATION. Otros fallos no se arreglan esperando.
    let open = |error: &io::Error| cfg!(windows) && error.raw_os_error() == Some(32);
    let brief = Duration::from_secs(2).min(patience);
    let step = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    let mut file = loop {
        match fs::OpenOptions::new().write(true).open(target) {
            Ok(file) => break file,
            Err(error) if waited >= if open(&error) { patience } else { brief } => {
                return Err(text(error));
            }
            Err(_) => {
                thread::sleep(step);
                waited += step;
            }
        }
    };
    write_synced(&writing, b"").map_err(text)?;
    let mut write = |content: &[u8]| {
        io::Seek::rewind(&mut file)?;
        file.write_all(content)?;
        file.set_len(content.len() as u64)?;
        file.sync_all()
    };
    if let Err(error) = write(&program) {
        return Err(match write(&previous) {
            Ok(()) => {
                let _ = fs::remove_file(&writing);
                text(error)
            }
            Err(second) => format!("{error}; tampoco pude volver a la anterior: {second}"),
        });
    }
    let _ = fs::remove_file(writing);
    Ok(())
}

/// `true` si el programa quedó a medio escribir y hay que repetir [`install`].
pub fn interrupted(data: &Path) -> bool {
    data.join("actualizacion").join(WRITING).exists()
}

/// Escribe y espera a que llegue al disco.
fn write_synced(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(content)?;
    file.sync_all()
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
