//! Lleva la actualización automática en su propio hilo, aparte del audio y de la
//! ventana, para que un fallo de ellos no impida recibir el arreglo.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        mpsc::{RecvTimeoutError, channel},
    },
    thread,
    time::Duration,
};

use soundpad_core::update::{
    INSTALL_ARG, SKIP_ARG, Source, Updater, Version, install, interrupted,
};

use super::system;

/// Abrir sin mostrar la ventana, solo con el icono junto al reloj.
pub const HIDDEN_ARG: &str = "--oculto";
/// Para el instalador: volver a abrir la app, con su ventana.
pub const OPEN_ARG: &str = "--abrir";

/// La app se cierra en un momento; de sobra para un PC lento.
const CLOSING: Duration = Duration::from_secs(30);
/// Si la app no llega abierta hasta aquí, se considera que falló al abrir.
const SETTLED: Duration = Duration::from_secs(10);
/// Lo que se espera un arreglo cuando la última vez falló al abrir.
const RESCUE: Duration = Duration::from_secs(60);
const MAX_LOG: u64 = 64 * 1024;

/// Atiende la instalación. Devuelve `true` si este proceso solo venía a eso.
pub fn install_if_asked(data: &Path) -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|arg| arg != INSTALL_ARG) {
        return false;
    }
    let Some(target) = args.next().map(PathBuf::from) else {
        return true;
    };
    let reopen = args.next();
    // Si hay dos a la vez, la segunda espera y encuentra el trabajo hecho.
    let _turn = system::wait_turn("Local\\Kyouho.Soundpad.Instalar", CLOSING);
    let result = std::env::current_exe()
        .map_err(|e| e.to_string())
        .and_then(|new| {
            // Si se va la luz al escribir, el programa no abriría: Windows repite
            // la instalación al iniciar sesión.
            if let Err(error) = system::run_at_next_login(&retry_command(&new, &target)) {
                log(data, &format!("no se pudo prever un corte: {error}"));
            }
            install(&new, &target, data, CLOSING)
        });
    if !interrupted(data) {
        system::cancel_run_at_next_login();
    }
    if let Err(error) = &result {
        log(data, &format!("no se instaló: {error}"));
    }
    if let Some(how) = reopen {
        let mut command = Command::new(&target);
        if how == HIDDEN_ARG {
            command.arg(HIDDEN_ARG);
        }
        if result.is_err() {
            command.arg(SKIP_ARG);
        }
        if let Err(error) = command.spawn() {
            log(data, &format!("no se pudo volver a abrir: {error}"));
        }
    }
    true
}

fn retry_command(new: &Path, target: &Path) -> String {
    format!(
        "\"{}\" {INSTALL_ARG} \"{}\"",
        new.display(),
        target.display()
    )
}

pub fn skips_install() -> bool {
    std::env::args_os().any(|arg| arg == SKIP_ARG)
}

pub fn starts_hidden() -> bool {
    std::env::args_os().any(|arg| arg == HIDDEN_ARG)
}

/// Vuelve a abrir esta misma versión, si no se pudo instalar la nueva.
pub fn reopen_as_is() {
    let _ = std::env::current_exe().and_then(|exe| Command::new(exe).arg(SKIP_ARG).spawn());
}

pub struct AutoUpdate {
    updater: Arc<Updater>,
    data: PathBuf,
}

impl AutoUpdate {
    pub fn new(data: &Path) -> Self {
        let updater = Updater::new(data, Source::built_in(), Version::current());
        Self {
            updater: Arc::new(updater),
            data: data.to_owned(),
        }
    }

    fn opening_mark(&self) -> PathBuf {
        self.data.join("abriendo")
    }

    /// Instala lo que quedó bajado. `true` si hay que cerrar para que ocurra.
    pub fn install_on_open(&self) -> bool {
        if skips_install() {
            return false;
        }
        let failed_last_time = self.opening_mark().exists();
        if failed_last_time && self.updater.ready().is_none() {
            // Quizá ya haya un arreglo: vale la pena esperarlo.
            let (updater, data) = (self.updater.clone(), self.data.clone());
            let (done, wait) = channel();
            thread::spawn(move || {
                if let Err(error) = updater.check() {
                    log(&data, &format!("no se pudo buscar: {error}"));
                }
                let _ = done.send(());
            });
            let _ = wait.recv_timeout(RESCUE);
        }
        self.install(Some(if starts_hidden() {
            HIDDEN_ARG
        } else {
            OPEN_ARG
        }))
    }

    /// Lanza el programa nuevo para que reemplace a este al cerrarse. `reopen` dice
    /// cómo volver a abrirlo después.
    pub fn install(&self, reopen: Option<&str>) -> bool {
        let Some(ready) = self.updater.ready() else {
            return false;
        };
        let started = std::env::current_exe().and_then(|target| {
            let mut command = Command::new(ready.program);
            command.arg(INSTALL_ARG).arg(target);
            command.args(reopen);
            command.spawn()
        });
        if let Err(error) = &started {
            log(&self.data, &format!("no se pudo instalar: {error}"));
        }
        started.is_ok()
    }

    /// Busca ahora y cada cierto tiempo. Avisa de cada versión lista.
    pub fn watch(&self, found: impl Fn(Version) + Send + 'static) -> Watch {
        let _ = fs::write(self.opening_mark(), "");
        let (updater, data, mark) = (self.updater.clone(), self.data.clone(), self.opening_mark());
        thread::spawn(move || {
            if let Some(ready) = updater.ready() {
                found(ready.version);
            }
            let mut last = String::new();
            loop {
                match updater.check() {
                    Ok(Some(version)) => found(version),
                    Ok(None) => last.clear(),
                    // Sin internet se repetiría cada vez: basta con la primera.
                    Err(error) if error != last => {
                        log(&data, &format!("no se pudo buscar: {error}"));
                        last = error;
                    }
                    Err(_) => {}
                }
                thread::sleep(updater.every());
            }
        });
        let (closed, wait) = channel::<()>();
        thread::spawn(move || {
            // Al cerrar bien también se quita.
            if wait.recv_timeout(SETTLED) == Err(RecvTimeoutError::Timeout) {
                let _ = fs::remove_file(mark);
            }
        });
        Watch {
            mark: self.opening_mark(),
            _closed: closed,
        }
    }
}

/// Mientras exista, la app está abierta. Soltarla es cerrar sin fallos.
pub struct Watch {
    mark: PathBuf,
    _closed: std::sync::mpsc::Sender<()>,
}

impl Watch {
    pub fn closed_well(self) {
        let _ = fs::remove_file(&self.mark);
    }
}

/// Apunta un fallo, sin nombres de carpetas ni datos de la persona.
fn log(data: &Path, message: &str) {
    let path = data.join("actualizaciones.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG) {
        let _ = fs::remove_file(&path);
    }
    let file = fs::OpenOptions::new().create(true).append(true).open(path);
    if let Ok(mut file) = file {
        let _ = writeln!(
            file,
            "{} {}: {message}",
            system::local_time(),
            Version::current()
        );
    }
}
