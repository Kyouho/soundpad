# Soundpad

Soundpad ligero para Windows, en Rust. Añade sonidos a tu micrófono de siempre, para Discord, WhatsApp y juegos.

## Usarlo

1. Descarga [`soundpad.exe`](https://github.com/Kyouho/soundpad/releases/latest/download/soundpad.exe) y guárdalo donde quieras. No se instala. Windows puede avisar la primera vez, porque el programa no tiene un certificado de pago: pulsa "Más información" y "Ejecutar de todas formas".
2. Ábrelo, pulsa **Activar** y acepta el permiso. El sonido del PC se corta unos segundos.
3. Arrastra tus audios o videos (MP3, WAV, OGG, FLAC, M4A, AAC, MP4, MOV o WEBM) a la ventana, o pega un link.

Los demás programas siguen usando tu micrófono normal: no hay que elegir nada en ellos. En Discord, desactiva la supresión de ruido, la cancelación de eco y el control automático de ganancia, que borran o deforman los sonidos.

Para cambiar un atajo, púlsalo en la lista y teclea el nuevo. Los primeros nueve sonidos reciben los atajos `Ctrl+Shift+1` a `Ctrl+Shift+9`, y `Ctrl+Shift+Retroceso` detiene todo.

Los sonidos y los ajustes se guardan en `%APPDATA%\Soundpad`.

Abajo a la izquierda se cambia el idioma (español o inglés) y el modo oscuro.

La primera vez crea un acceso directo en el escritorio y otro en el menú Inicio. Si los borras no vuelven, y si mueves el programa a otra carpeta se corrigen al abrirlo.

### Tenerlo siempre listo

Los atajos solo funcionan con el programa abierto. En "Ajustes" hay dos opciones, apagadas al principio: **Iniciar con Windows**, que lo abre sin ventana, y **Seguir abierta al cerrar la ventana**, que lo deja junto al reloj. Desde ese icono se abre, se detienen los sonidos o se cierra del todo.

### Ordenar, renombrar y recortar

Arrastra los puntos a la izquierda de un sonido para cambiarlo de sitio. Su atajo va con él.

El botón del lápiz abre un editor pequeño para cambiar el nombre y elegir la parte que suena: arrastra los extremos sobre la onda para elegir desde dónde y hasta dónde suena, y afina con − y +. "Escuchar" suena solo en tus auriculares, no por el micrófono. El archivo no cambia, así que "Usar completo" lo deja como estaba.

### Volumen parejo

Cada sonido nuevo se ajusta solo para oírse tan fuerte como los demás, con su barra en 100 %. La barra es para que uno destaque o moleste menos. Los que añadiste antes de la versión 0.9.0 suenan como siempre; para igualar uno, bórralo y vuelve a añadirlo.

### Sonidos desde un link

**Pegar link** baja el sonido de un video o audio de TikTok, YouTube, Instagram, X, Facebook, Pinterest, SoundCloud y muchos otros sitios, de hasta 5 minutos. Los links privados o que piden una cuenta no sirven. Baja solo lo que tengas permiso de usar.

Las descargas las hace [yt-dlp](https://github.com/yt-dlp/yt-dlp), que la app baja de su página oficial la primera vez (unos 25 MB) y renueva cuando hace falta, en `%APPDATA%\Soundpad\links`. Los links de X pasan por [FxTwitter](https://github.com/FxEmbed/FxEmbed), porque X no deja entrar a yt-dlp.

### Qué cambia en Windows

Al activarlo, el soundpad pone un filtro de audio en tu micrófono. Como no está firmado por Microsoft, también apaga la protección que solo admite filtros firmados (`DisableProtectedAudioDG`).

**Si juegas a algo con antitrampas (Valorant, Fortnite y otros), no lo actives:** el juego podría no abrir o sancionar tu cuenta.

Se quita desde "Ajustes" > "Quitar del micrófono", o desde el menú Inicio con "Quitar filtro del soundpad", aunque ya hayas borrado el programa. Windows queda como estaba.

Algunos micrófonos no admiten filtros de Windows. En ese caso el soundpad lo avisa y no cambia nada.

## Actualizaciones

El programa busca una versión nueva al abrirse y cada 15 minutos, la baja sin interrumpir y comprueba su firma. Se instala al cerrar el programa, o al pulsar "Reiniciar para actualizar". Si se va la luz mientras se instala, Windows termina la instalación al volver a iniciar sesión. Los fallos quedan en `%APPDATA%\Soundpad\actualizaciones.log`.

### Publicar una versión

1. Sube el número de `version` en `Cargo.toml` y pasa el cambio a `main`. Nunca lo bajes: si una versión sale mal, publica el arreglo con un número mayor.
2. En GitHub, abre Actions > Publicar versión > Run workflow.
3. Cuando termine de compilar, revisa y aprueba el trabajo "publicar". Desde ese momento llega sola a todos los PC.

La llave privada y su contraseña están en los secretos del entorno `publicar`, nunca en el código. `llave.pub` es la pública. Si la privada se pierde, las copias instaladas no aceptarán más versiones.

La actualización solo cambia `soundpad.exe`, no el filtro de micrófono: que se queda como lo puso la versión con la que se activó. El formato que comparten (`nucleo/src/link.rs`) debe seguir siendo compatible.

## Compilar

En Windows: `cargo build --release`

Desde Linux: `cargo build --release --target x86_64-pc-windows-gnu` (requiere `mingw-w64`)

Pruebas: `cargo test --release`. Las que bajan links de verdad: `cargo test --bin soundpad -- --ignored --nocapture`

Vista previa de la ventana sin abrirla: `cargo run --release --example captura -- ventana.png`

Los textos van en español y en inglés, uno al lado del otro: `Lang.t("…", "…")` en la ventana y `say!("…", "…")` en Rust.

## Licencias de terceros

La interfaz usa [Slint](https://slint.dev) con su licencia gratuita, que pide mostrar su crédito, que está en "Ajustes". La tipografía es [Geist](https://github.com/vercel/geist-font), con licencia SIL OFL 1.1 (`ui/fonts/OFL.txt`).
