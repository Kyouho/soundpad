use std::{
    collections::HashMap,
    net::TcpListener,
    sync::{Arc, Mutex},
};

use minisign::{KeyAlgorithm, KeyPair};

use super::*;

/// Servidor de prueba. Con `cut`, corta los programas a la mitad.
#[derive(Clone, Default)]
struct Files(Arc<Mutex<HashMap<String, Vec<u8>>>>, Arc<Mutex<bool>>);

struct Bench {
    files: Files,
    address: String,
    keys: KeyPair,
    data: tempfile::TempDir,
}

impl Bench {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let files = Files::default();
        let served = files.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap();
                let path = request.split(' ').nth(1).unwrap_or_default();
                let body = served.0.lock().unwrap().get(path).cloned();
                let Some(body) = body else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    continue;
                };
                let length = body.len();
                let cut = *served.1.lock().unwrap() && path != "/version.json";
                let sent = if cut { length / 2 } else { length };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(&body[..sent]);
            }
        });
        Self {
            files,
            address,
            keys: KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap(),
            data: tempfile::tempdir().unwrap(),
        }
    }

    fn updater(&self, current: &str) -> Updater {
        let source = Source {
            url: format!("{}/version.json", self.address),
            key: self.keys.pk.to_base64(),
            every: Duration::ZERO,
        };
        Updater::new(self.data.path(), source, Version::parse(current).unwrap())
    }

    fn sign(&self, program: &[u8], comment: &str) -> String {
        minisign::sign(None, &self.keys.sk, program, Some(comment), None)
            .unwrap()
            .into_string()
    }

    fn announce(&self, version: &str, program: &[u8], signature: String) {
        let manifest = Manifest {
            version: version.into(),
            url: format!("{}/programa", self.address),
            signature,
        };
        let mut files = self.files.0.lock().unwrap();
        files.insert("/programa".into(), program.into());
        files.insert(
            "/version.json".into(),
            serde_json::to_vec(&manifest).unwrap(),
        );
    }

    fn publish(&self, version: &str, program: &[u8]) {
        let signature = self.sign(program, &format!("soundpad {version}"));
        self.announce(version, program, signature);
    }
}

fn version(text: &str) -> Option<Version> {
    Version::parse(text)
}

#[test]
fn compares_versions_as_numbers() {
    assert!(version("0.10.0") > version("0.9.0"));
    assert_eq!(version("1.2.3").unwrap().to_string(), "1.2.3");
    for bad in ["", "1.2", "1.2.3.4", "1.2.x", "1.2.+3", "v1.2.3", "1..3"] {
        assert_eq!(version(bad), None, "{bad}");
    }
}

#[test]
fn downloads_a_newer_version_once() {
    let bench = Bench::new();
    bench.publish("0.10.0", b"nuevo");
    let updater = bench.updater("0.9.0");
    assert_eq!(updater.check(), Ok(version("0.10.0")));
    let ready = updater.ready().unwrap();
    assert_eq!(fs::read(ready.program).unwrap(), b"nuevo");
    assert_eq!(updater.check(), Ok(None));
    // Ya instalada, deja de ofrecerse y se borra.
    let updater = bench.updater("0.10.0");
    assert!(updater.ready().is_none());
    assert_eq!(updater.check(), Ok(None));
    assert!(!updater.program(version("0.10.0").unwrap()).exists());
}

#[test]
fn a_newer_version_replaces_the_waiting_one() {
    let bench = Bench::new();
    let updater = bench.updater("0.1.0");
    bench.publish("0.2.0", b"dos");
    updater.check().unwrap();
    bench.publish("0.3.0", b"tres");
    assert_eq!(updater.check(), Ok(version("0.3.0")));
    assert_eq!(updater.ready().unwrap().version, version("0.3.0").unwrap());
    assert!(!updater.program(version("0.2.0").unwrap()).exists());
    // Volver a anunciar la anterior no cambia nada.
    bench.publish("0.2.0", b"dos");
    assert_eq!(updater.check(), Ok(None));
    assert_eq!(updater.ready().unwrap().version, version("0.3.0").unwrap());
}

#[test]
fn ignores_equal_and_older_versions() {
    let bench = Bench::new();
    let updater = bench.updater("0.5.0");
    for old in ["0.5.0", "0.4.9"] {
        bench.publish(old, b"viejo");
        assert_eq!(updater.check(), Ok(None));
        assert!(updater.ready().is_none());
    }
}

#[test]
fn rejects_bad_signatures() {
    let bench = Bench::new();
    let updater = bench.updater("0.1.0");
    let good = bench.sign(b"nuevo", "soundpad 0.2.0");
    let foreign = Bench::new().sign(b"nuevo", "soundpad 0.2.0");
    // Programa cambiado, versión vieja con número nuevo, comentario editado,
    // otra llave y sin firma.
    let edited = good.replace("soundpad 0.2.0", "soundpad 0.3.0");
    for (number, program, signature) in [
        ("0.2.0", &b"otro!"[..], good.clone()),
        ("0.3.0", b"nuevo", good),
        ("0.3.0", b"nuevo", edited),
        ("0.2.0", b"nuevo", foreign),
        ("0.2.0", b"nuevo", String::new()),
    ] {
        bench.announce(number, program, signature);
        assert!(updater.check().is_err());
        assert!(updater.ready().is_none());
    }
    // Lo rechazado no se baja otra vez; al publicarlo bien, sí.
    bench.announce("0.2.0", b"otro!", bench.sign(b"nuevo", "soundpad 0.2.0"));
    updater.check().unwrap_err();
    assert!(updater.check().unwrap_err().contains("ya se rechazó"));
    bench.publish("0.2.0", b"nuevo");
    assert_eq!(updater.check(), Ok(version("0.2.0")));
}

#[test]
fn recovers_from_a_cut_download() {
    let bench = Bench::new();
    let updater = bench.updater("0.1.0");
    assert!(updater.check().is_err(), "servidor sin anuncio");
    bench.publish("0.2.0", &[7; 100_000]);
    *bench.files.1.lock().unwrap() = true;
    assert!(updater.check().is_err());
    assert!(updater.ready().is_none());
    *bench.files.1.lock().unwrap() = false;
    assert_eq!(updater.check(), Ok(version("0.2.0")));
}

#[test]
fn a_download_changed_on_disk_is_not_installed() {
    let bench = Bench::new();
    let updater = bench.updater("0.1.0");
    bench.publish("0.2.0", b"nuevo");
    updater.check().unwrap();
    fs::write(updater.ready().unwrap().program, b"otro!").unwrap();
    assert!(updater.ready().is_none());
    // Y se vuelve a bajar.
    assert_eq!(updater.check(), Ok(version("0.2.0")));
}

#[test]
fn installs_over_the_same_file() {
    let dir = tempfile::tempdir().unwrap();
    let (new, target) = (dir.path().join("nuevo"), dir.path().join("soundpad.exe"));
    fs::write(&new, b"nuevo").unwrap();
    fs::write(&target, b"el anterior, mas largo").unwrap();
    install(&new, &target, dir.path(), Duration::ZERO).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"nuevo");
    let backup = dir.path().join("actualizacion").join(BACKUP);
    assert_eq!(fs::read(backup).unwrap(), b"el anterior, mas largo");
}

#[test]
fn finishes_an_install_cut_halfway() {
    let dir = tempfile::tempdir().unwrap();
    let (new, target) = (dir.path().join("nuevo"), dir.path().join("soundpad.exe"));
    let updates = dir.path().join("actualizacion");
    fs::create_dir(&updates).unwrap();
    fs::write(&new, b"nuevo").unwrap();
    fs::write(&target, b"nueerior").unwrap();
    fs::write(updates.join(BACKUP), b"anterior").unwrap();
    fs::write(updates.join(WRITING), b"").unwrap();
    assert!(interrupted(dir.path()));
    install(&new, &target, dir.path(), Duration::ZERO).unwrap();
    assert!(!interrupted(dir.path()));
    assert_eq!(fs::read(&target).unwrap(), b"nuevo");
    // La copia buena no se cambia por la que quedó a medias.
    assert_eq!(fs::read(updates.join(BACKUP)).unwrap(), b"anterior");
}

#[test]
fn the_published_key_is_valid() {
    PublicKey::from_base64(KEY.lines().nth(1).unwrap()).unwrap();
}
