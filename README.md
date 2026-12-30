# Soundpad

Soundpad ligero para Windows, en Rust. Mezcla tu micrófono con sonidos y los envía a Discord o a un juego por un cable de audio virtual.

Estado: todas las funciones, con una consola provisional. La ventana está pendiente.

## Usarlo

1. Descarga [VB-CABLE](https://vb-audio.com/Cable/), descomprime el archivo, ejecuta el instalador como administrador y reinicia el PC. VB-CABLE es donationware: todas las contribuciones son bienvenidas.
2. En el sonido de Windows, comprueba que tus altavoces y tu micrófono de siempre sigan siendo los predeterminados.
3. Abre `soundpad.exe` y arrastra un audio (MP3, WAV, OGG, FLAC, M4A o AAC) a su ventana. Los primeros nueve sonidos reciben los atajos `Ctrl+Shift+1` a `Ctrl+Shift+9`, y `Ctrl+Shift+Retroceso` detiene todo.
4. En Discord, abre Ajustes > Voz y vídeo, elige `CABLE Output` como entrada y tus auriculares como salida, y desactiva la supresión de ruido, que puede borrar los sonidos.

Los sonidos y los ajustes se guardan en `%APPDATA%\Soundpad`.

## Compilar

En Windows: `cargo build --release`

Desde Linux: `cargo build --release --target x86_64-pc-windows-gnu` (requiere `mingw-w64`)

Pruebas: `cargo test --release`
