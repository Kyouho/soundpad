---
name: actualizar-escritorio-general
description: Qué hacer y qué no hacer para que una app de escritorio se actualice sola sin molestar, con cualquier tecnología (Rust, Tauri, Electron, .NET, Qt, Python…) y fuera de las tiendas de apps. Úsala al agregar, cambiar o revisar la actualización automática de un programa de PC, al publicar una versión, o cuando no se actualiza, se cierra sola o pierde datos al actualizar.
---

# Actualizar una app de escritorio

Son reglas, no un paso a paso. No obligan a usar ninguna tecnología: mira cómo está hecha la app y aplícalas con lo que ya usa.

**La idea:** bajar siempre por detrás e instalar solo cuando nadie está usando la app. Si la están usando, avisar y que la persona decida.

## Antes de escribir código

1. Mira con qué está hecha la app, cómo se instala y en qué sistemas corre.
2. Busca si su tecnología ya tiene un actualizador mantenido, y lee su documentación actual. Prefiérelo a hacer uno propio: reemplazar un programa que está corriendo y verificar firmas es fácil de hacer mal.
3. Si no hay ninguno que sirva, haz uno propio que cumpla todo lo de abajo.
4. Pregunta al dueño lo que no puedas saber: dónde se van a alojar los instaladores y quién guarda la llave de firma.

## Cómo debe comportarse

| Situación | Qué pasa |
|---|---|
| Abren la app | Abre al instante; busca por detrás |
| Hay versión nueva y la están usando | Baja sin frenar nada. Al terminar: botón «Reiniciar para actualizar» |
| Hay versión nueva y nadie la usa (escondida, en la bandeja) | Se instala sola y vuelve a quedar escondida |
| La app se cierra del todo al cerrar la ventana | Instala al salir, o en la próxima apertura si ya estaba bajada |
| Tocan «Reiniciar para actualizar» | Vuelve abierta y a la vista, en la versión nueva |
| Sin internet o servidor caído | Nada: sigue normal y reintenta luego |

Minimizada cuenta como «en uso».

## Qué hacer

**Buscar y bajar**
- Buscar al abrir y cada cierto tiempo (por ejemplo, cada 15 minutos si la app queda abierta).
- Leer un archivo fijo en el servidor con la versión, la dirección del instalador y la firma. No hace falta una API.
- Servir ese archivo sin caché, o la gente verá la versión vieja un rato.
- Usar HTTPS.
- Poner tiempo límite a la búsqueda y a la descarga, y cortar si deja de llegar información.
- Si sale otra versión mientras una espera, cambiarla por la más nueva: un solo reinicio debe dejar la última.

**Seguridad**
- Firmar cada versión y comprobar la firma en la app **antes** de instalar. Un hash en el mismo servidor no basta: quien controle el servidor cambia los dos.
- Aceptar solo versiones **mayores** que la instalada, comparando números y no texto (0.10.0 es mayor que 0.9.0).
- Que la firma cubra también el número de versión, para que nadie haga pasar una vieja por nueva.
- Guardar la llave privada con clave y con respaldo. Si se pierde, las apps instaladas no aceptan más actualizaciones.

**Instalar**
- Comprobar justo antes de instalar que no haya nada a medias: formularios sin guardar, exportaciones, subidas.
- Si se puede, instalar en la carpeta del usuario para no pedir administrador.
- Tener una sola copia de la app abierta a la vez.
- Si la instalación falla, dejar la versión actual funcionando y reintentar después.
- Registrar los fallos en un archivo, sin datos personales.

**Datos**
- Guardarlos fuera de la carpeta del programa, para que actualizar no los borre.
- Hacer que la versión nueva entienda los datos viejos: valores por defecto para lo que falte, agregar campos en vez de quitarlos.

**Publicar**
- Subir el número de versión en el lugar que de verdad lee el actualizador.
- Subir primero el instalador, comprobar que descarga, y **de último** el archivo que anuncia la versión.
- Guardar las versiones anteriores.

## Qué no hacer

- Cerrar la app mientras la usan.
- Obligar a esperar al abrirla.
- Instalar con algo sin guardar.
- Instalar algo sin firma o con la firma mala, ni «solo esta vez».
- Mostrar errores de red a la persona: no puede hacer nada con ellos.
- Subir la llave privada o su clave al repo, a un chat o a un registro.
- Borrar el instalador anterior antes de anunciar el nuevo.
- Bajar el número para volver atrás. Si la 0.6.0 sale mala, se publica el arreglo como 0.6.1.
- Poner el actualizador donde un error de la app lo tumbe: una versión rota no podría recibir su arreglo.
- Volver a activar el arranque con el sistema si la persona lo apagó.
- Publicar sin permiso del dueño: llega solo a todos los PC.

## Ten en cuenta

- La primera versión con actualizador se instala a mano. Las que ya estén instaladas sin él no se enteran de nada.
- La firma de las actualizaciones y el certificado que reconoce el sistema son cosas distintas. Sin certificado, Windows puede avisar al instalar por primera vez, y macOS puede bloquear la app si no está firmada y notarizada.
- En Windows no se puede sobrescribir un programa abierto: tiene que cerrarse, y el instalador u otro proceso lo reemplaza y lo vuelve a abrir.
- En Linux depende del formato. Si se instaló con el gestor de paquetes, actualiza ese gestor, no la app.

## Cómo saber que quedó bien

Con un servidor de prueba, instala una versión, publica la siguiente y comprueba:

- [ ] Con la app en uso: baja, avisa y **no se cierra sola**
- [ ] «Reiniciar para actualizar»: vuelve a la vista, en la versión nueva
- [ ] Sin usarla: se actualiza sola
- [ ] Datos, sesión y ajustes siguen igual, también viniendo de una versión vieja
- [ ] Sin internet: abre y funciona normal
- [ ] Internet cortado a mitad de la descarga: se recupera después
- [ ] Firma cambiada: **no** instala
- [ ] Versión menor o igual anunciada: **no** instala
- [ ] Otra versión publicada mientras una espera: un solo reinicio deja la última
- [ ] La llave privada no está en el repo
