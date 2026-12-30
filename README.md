# Soundpad

Soundpad ligero para Windows, en Rust. Mezcla tu micrófono con sonidos y los envía a Discord o a un juego por un cable de audio virtual.

Estado: prueba de audio. Todavía no tiene interfaz.

## Probarlo

1. Descarga [VB-CABLE](https://vb-audio.com/Cable/), descomprime el archivo, ejecuta `VBCABLE_Setup_x64.exe` como administrador y reinicia el PC. VB-CABLE es donationware: todas las contribuciones son bienvenidas.
2. En la configuración de sonido de Windows, comprueba que tus altavoces y tu micrófono de siempre sigan siendo los predeterminados.
3. Abre `soundpad-prueba.exe`, elige tu micrófono y pulsa Enter para reproducir el sonido. Para usar un sonido propio, arrastra un `.wav` sobre el `.exe`.
4. En Discord, abre Ajustes > Voz y vídeo, elige `CABLE Output` como dispositivo de entrada y desactiva la supresión de ruido, que puede borrar los sonidos.

## Compilar

En Windows: `cargo build --release`

Desde Linux: `cargo build --release --target x86_64-pc-windows-gnu` (requiere `mingw-w64`)

Pruebas: `cargo test --release`
