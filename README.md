# Soundpad

Soundpad ligero para Windows, en Rust. Añade sonidos a tu micrófono de siempre, para Discord, WhatsApp y juegos.

## Usarlo

1. Descarga [`soundpad.exe`](https://github.com/Kyouho/soundpad/releases/latest/download/soundpad.exe) y guárdalo donde quieras. No se instala. Windows puede avisar la primera vez, porque el programa no tiene un certificado de pago: pulsa "Más información" y "Ejecutar de todas formas".
2. Ábrelo, pulsa **Activar** y acepta el permiso. El sonido del PC se corta unos segundos.
3. Arrastra tus audios (MP3, WAV, OGG, FLAC, M4A o AAC) a la ventana.

Los demás programas siguen usando tu micrófono normal: no hay que elegir nada en ellos. En Discord, desactiva la supresión de ruido, la cancelación de eco y el control automático de ganancia, que borran o deforman los sonidos.

Para cambiar un atajo, púlsalo en la lista y teclea el nuevo. Los primeros nueve sonidos reciben los atajos `Ctrl+Shift+1` a `Ctrl+Shift+9`, y `Ctrl+Shift+Retroceso` detiene todo.

Los sonidos y los ajustes se guardan en `%APPDATA%\Soundpad`.

### Qué cambia en Windows

Al activarlo, el soundpad pone un filtro de audio en tu micrófono. Como no está firmado por Microsoft, también apaga la protección que solo admite filtros firmados (`DisableProtectedAudioDG`).

**Si juegas a algo con antitrampas (Valorant, Fortnite y otros), no lo actives:** el juego podría no abrir o sancionar tu cuenta. Usa VB-CABLE.

Se quita desde "Acerca de" > "Quitar del micrófono", o desde el menú Inicio con "Quitar filtro del soundpad", aunque ya hayas borrado el programa. Windows queda como estaba.

### Con VB-CABLE

Sirve para los juegos con antitrampas y para los micrófonos que no admiten el filtro.

1. Descarga [VB-CABLE](https://vb-audio.com/Cable/), ejecuta el instalador como administrador y reinicia el PC. Es donationware: todas las contribuciones son bienvenidas.
2. Comprueba que tus altavoces y tu micrófono de siempre sigan siendo los predeterminados de Windows.
3. Con el soundpad abierto, elige `CABLE Output` como micrófono en Discord o en el juego. Para WhatsApp, elígelo en Configuración > Sistema > Sonido > Mezclador de volumen.

## Actualizaciones

El programa busca una versión nueva al abrirse y cada 15 minutos, la baja sin interrumpir y comprueba su firma. Se instala al cerrar la ventana, o al pulsar "Reiniciar para actualizar". Los fallos quedan en `%APPDATA%\Soundpad\actualizaciones.log`.

### Publicar una versión

1. Sube el número de `version` en `Cargo.toml` y pasa el cambio a `main`. Nunca lo bajes: si una versión sale mal, publica el arreglo con un número mayor.
2. En GitHub, abre Actions > Publicar versión > Run workflow.
3. Cuando termine de compilar, revisa y aprueba el trabajo "publicar". Desde ese momento llega sola a todos los PC.

La llave privada y su contraseña están en los secretos del entorno `publicar`, nunca en el código. `llave.pub` es la pública. Si la privada se pierde, las copias instaladas no aceptarán más versiones.

La actualización solo cambia `soundpad.exe`, no el filtro de micrófono: que se queda como lo puso la versión con la que se activó. El formato que comparten (`nucleo/src/link.rs`) debe seguir siendo compatible.

## Compilar

En Windows: `cargo build --release`

Desde Linux: `cargo build --release --target x86_64-pc-windows-gnu` (requiere `mingw-w64`)

Pruebas: `cargo test --release`

Vista previa de la ventana sin abrirla: `cargo run --release --example captura -- ventana.png`

## Licencias de terceros

La interfaz usa [Slint](https://slint.dev) con su licencia gratuita, que pide mostrar el crédito de "Acerca de". La tipografía es [Geist](https://github.com/vercel/geist-font), con licencia SIL OFL 1.1 (`ui/fonts/OFL.txt`).
