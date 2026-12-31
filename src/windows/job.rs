//! Ejecuta un programa sin ventana que se cierra, con todo lo que haya abierto,
//! al cancelar o si el soundpad se cierra.

use std::{
    fs::File,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    ptr::null,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use soundpad_core::say;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::CREATE_NO_WINDOW,
    },
};

const LIMIT: Duration = Duration::from_secs(3 * 60);

/// Al cerrarse, Windows cierra los programas que contiene.
struct Job(HANDLE);

impl Job {
    fn new() -> Option<Self> {
        // SAFETY: el tamaño es el de `limits`, que vive durante la llamada.
        unsafe {
            let job = CreateJobObjectW(null(), null());
            if job.is_null() {
                return None;
            }
            let job = Self(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            );
            (set != 0).then_some(job)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: es nuestro y se cierra una vez.
        unsafe { CloseHandle(self.0) };
    }
}

pub fn run(command: &mut Command, errors: &Path, cancel: &AtomicBool) -> Result<bool, String> {
    let failed = |e: std::io::Error| {
        say!(
            "no pude abrir el programa de descargas: {e}",
            "couldn't open the download tool: {e}"
        )
    };
    let job = Job::new().ok_or_else(|| failed(std::io::Error::last_os_error()))?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(errors).map_err(failed)?)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(failed)?;
    // SAFETY: el proceso sigue abierto mientras exista `child`.
    if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) } == 0 {
        let error = std::io::Error::last_os_error();
        // Si ya terminó, no hay nada que agrupar.
        if child.try_wait().map_err(failed)?.is_none() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed(error));
        }
    }
    let start = Instant::now();
    let stop = |error: String| {
        drop(job);
        error
    };
    loop {
        if let Some(status) = child.try_wait().map_err(failed)? {
            return Ok(status.success());
        }
        let error = if cancel.load(Ordering::Relaxed) {
            say!("cancelado", "cancelled")
        } else if start.elapsed() > LIMIT {
            say!("tardó demasiado", "it took too long")
        } else {
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        let error = stop(error);
        // Sin esperar, sus archivos seguirían en uso y no se podrían borrar.
        let _ = child.wait();
        return Err(error);
    }
}

/// Hace falta internet: `cargo test --release --bin soundpad -- --ignored`.
#[cfg(test)]
mod tests {
    use super::*;
    use soundpad_core::{links::Links, sound};

    #[test]
    #[ignore]
    fn downloads_from_every_site() {
        let dir = tempfile::tempdir().unwrap();
        let links = Links::new(dir.path(), run);
        let never = AtomicBool::new(false);
        let get = |url: &str| {
            let start = Instant::now();
            let result = links.download(url, &never, |_| {}).and_then(|found| {
                let clip = sound::decode(&found.file)?;
                assert!(!clip.is_silent(), "{url}: mudo");
                Ok((found.title.clone(), clip.duration(), clip.rate))
            });
            println!("{:?} {url}: {result:?}", start.elapsed());
            result
        };
        // El primero prepara yt-dlp.
        let first = get("https://www.youtube.com/watch?v=jNQXAC9IVRw");
        let urls = [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "youtube.com/shorts/tPEE9ZwTmy0",
            "https://www.tiktok.com/@scout2015/video/6718335390845095173",
            "https://vt.tiktok.com/ZSGgCkpQ3/",
            "https://www.tiktok.com/@a.b/photo/7694284742786682145",
            "https://x.com/SpaceX/status/1732824684683784516",
            "https://www.instagram.com/reel/CtjoC2BNsB2/",
            "https://www.facebook.com/watch/?v=10153231379946729",
            "https://www.pinterest.com/pin/1084663891475263837/",
            "https://soundcloud.com/forss/flickermood",
            "https://samplelib.com/lib/preview/mp3/sample-3s.mp3",
        ];
        let failed: Vec<&str> = thread::scope(|scope| {
            let jobs = urls.map(|url| (url, scope.spawn(move || get(url).is_ok())));
            let failed = jobs.into_iter().filter_map(|(url, job)| {
                let ok = job.join().unwrap_or(false);
                (!ok).then_some(url)
            });
            failed.collect()
        });
        assert!(first.is_ok() && failed.is_empty(), "{failed:?}");
        // Más de 5 minutos.
        let long = links.download(
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            &never,
            |_| {},
        );
        assert!(long.unwrap_err().contains("5 minutos"));
    }

    #[test]
    fn cancelling_closes_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::Relaxed);
            });
            let mut command = Command::new("cmd");
            command.args(["/c", "ping -n 30 127.0.0.1"]);
            assert!(run(&mut command, &dir.path().join("errores"), &cancel).is_err());
        });
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
