# Soundpad

Soundpad ligero para Windows, en Rust. Mezcla tu micrófono con sonidos y los envía a Discord o a un juego por un cable de audio virtual.

## Usarlo

1. Descarga [VB-CABLE](https://vb-audio.com/Cable/), descomprime el archivo, ejecuta el instalador como administrador y reinicia el PC. VB-CABLE es donationware: todas las contribuciones son bienvenidas.
2. En el sonido de Windows, comprueba que tus altavoces y tu micrófono de siempre sigan siendo los predeterminados.
3. Abre `soundpad.exe` y arrastra tus audios (MP3, WAV, OGG, FLAC, M4A o AAC) a la ventana. Para cambiar un atajo, púlsalo en la lista y teclea el nuevo. Los primeros nueve sonidos reciben los atajos `Ctrl+Shift+1` a `Ctrl+Shift+9`, y `Ctrl+Shift+Retroceso` detiene todo.
4. En Discord, abre Ajustes > Voz y vídeo, elige `CABLE Output` como entrada y tus auriculares como salida. Desactiva la supresión de ruido, la cancelación de eco y el control automático de ganancia, que borran o deforman los sonidos.

### Notas de voz de WhatsApp y otros programas sin selector de micrófono

Estos programas usan el micrófono predeterminado de Windows. En Windows 11, con el programa abierto, ve a Configuración > Sistema > Sonido > Mezclador de volumen, elige `CABLE Output` como su dispositivo de entrada y reinícialo. El soundpad tiene que estar abierto mientras grabas.

Los sonidos y los ajustes se guardan en `%APPDATA%\Soundpad`.

## Actualizaciones

El programa busca una versión nueva al abrirse y cada 15 minutos, la baja sin interrumpir y comprueba su firma. Se instala al cerrar la ventana, o al pulsar "Reiniciar para actualizar". Los fallos quedan en `%APPDATA%\Soundpad\actualizaciones.log`.

### Publicar una versión

1. Sube el número de `version` en `Cargo.toml` y pasa el cambio a `main`. Nunca lo bajes: si una versión sale mal, publica el arreglo con un número mayor.
2. En GitHub, abre Actions > Publicar versión > Run workflow.
3. Cuando termine de compilar, revisa y aprueba el trabajo "publicar". Desde ese momento llega sola a todos los PC.

La llave privada y su contraseña están en los secretos del entorno `publicar`, nunca en el código. `llave.pub` es la pública. Si la privada se pierde, las copias instaladas no aceptarán más versiones.

La actualización solo cambia `soundpad.exe`, no el filtro de micrófono: el formato que comparten (`nucleo/src/link.rs`) debe seguir siendo compatible con los filtros ya instalados.

## Compilar

En Windows: `cargo build --release`

Desde Linux: `cargo build --release --target x86_64-pc-windows-gnu` (requiere `mingw-w64`)

Pruebas: `cargo test --release`

Vista previa de la ventana sin abrirla: `cargo run --release --example captura -- ventana.png`

## Licencias de terceros

La interfaz usa [Slint](https://slint.dev) con su licencia gratuita, que pide mostrar el crédito de "Acerca de". La tipografía es [Geist](https://github.com/vercel/geist-font), con licencia SIL OFL 1.1 (`ui/fonts/OFL.txt`).
