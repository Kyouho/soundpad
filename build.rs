use std::{env, path::PathBuf, process::Command};

fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-light".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("no compila la interfaz");

    println!("cargo:rerun-if-changed=ui/icon.ico");
    println!("cargo:rerun-if-changed=ui/soundpad.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        build_filter();
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("ui/icon.ico");
        // Controles modernos y texto nítido en pantallas con escala.
        resource.set_manifest_file("ui/soundpad.manifest");
        resource.set("ProductName", "Soundpad");
        resource.set("FileDescription", "Soundpad");
        resource.compile().expect("no se pudo incluir el icono");
    }
}

/// La DLL del filtro viaja dentro del programa, que la instala.
fn build_filter() {
    for path in [
        "filtro/Cargo.toml",
        "filtro/src",
        "filtro/instalador",
        "nucleo/src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let target = env::var("TARGET").unwrap();
    // En otra carpeta: la de siempre está bloqueada por esta compilación.
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("filtro");
    let status = Command::new(env::var_os("CARGO").unwrap())
        .args(["build", "--release", "--locked", "-p", "filtro"])
        .args(["--target", &target, "--target-dir"])
        .arg(&dir)
        .status()
        .expect("no se pudo ejecutar cargo");
    assert!(status.success(), "no compila el filtro");
    let dll = dir.join(target).join("release/soundpad_filtro.dll");
    println!("cargo:rustc-env=SOUNDPAD_FILTRO={}", dll.display());
}
