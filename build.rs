fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-light".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("no compila la interfaz");

    println!("cargo:rerun-if-changed=ui/icon.ico");
    println!("cargo:rerun-if-changed=ui/soundpad.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("ui/icon.ico");
        // Controles modernos y texto nítido en pantallas con escala.
        resource.set_manifest_file("ui/soundpad.manifest");
        resource.set("ProductName", "Soundpad");
        resource.set("FileDescription", "Soundpad");
        resource.compile().expect("no se pudo incluir el icono");
    }
}
