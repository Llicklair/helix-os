# helixfs · el formato de disco de Hélix

helixfs es el formato de disco propio de Hélix (hito N5, [`nucleo.md`](nucleo.md)). Está
diseñado aquí y no sale de ningún otro sistema. La imagen se hace de una vez, a partir de un
árbol fijo, con `kernel/helixfs.py`, y el servidor de ficheros `fs` la lee. La versión 1 (hito
N9) añade los enlaces simbólicos. El disco sigue siendo de solo lectura: lo que se escribe va a
una capa en la memoria del servidor, encima del disco (ver abajo).

Su rasgo propio: **cada inodo guarda el SHA-256 de su contenido, y el superbloque el de la
tabla de inodos.** Las carpetas también son contenido, con su SHA-256, así que todo el disco
se puede comprobar desde el superbloque hacia abajo, como un árbol de Merkle. Un byte
cambiado en cualquier sitio se nota.

## La imagen

Todo va en bloques de **4096 bytes**, y los números en *little endian*.

| Bloques | Qué |
|---|---|
| 0 | El superbloque |
| 1 … | La tabla de inodos, de 128 bytes cada uno, empezando por el inodo 1 |
| después | El contenido de cada fichero y de cada carpeta, en bloques seguidos, en orden de inodo |

### El superbloque (bloque 0)

| Byte | Tamaño | Campo |
|---|---|---|
| 0 | 8 | Firma: `HELIXFS\0` |
| 8 | 4 | Versión: 1 (el servidor lee también la 0, que no tiene enlaces) |
| 12 | 4 | Tamaño de bloque: 4096 |
| 16 | 8 | Bloques de la imagen |
| 24 | 8 | Inodos |
| 32 | 8 | Primer bloque de la tabla de inodos (1) |
| 40 | 8 | Bloques de la tabla de inodos |
| 48 | 8 | Inodo de la raíz (1) |
| 56 | 32 | SHA-256 de la tabla de inodos (los inodos × 128 bytes, sin el relleno del último bloque) |

El resto del bloque va a cero.

### Un inodo (128 bytes)

| Byte | Tamaño | Campo |
|---|---|---|
| 0 | 2 | Tipo: 1 fichero, 2 carpeta, 3 enlace simbólico (desde la versión 1) |
| 2 | 2 | Permisos (los 12 bits de Unix, por ejemplo `0644`) |
| 4 | 4 | Dueño |
| 8 | 4 | Grupo |
| 12 | 4 | Enlaces: 1 un fichero; 2 más sus subcarpetas una carpeta |
| 16 | 8 | Tamaño en bytes |
| 24 | 8 | Fecha de modificación, segundos desde 1970 (con signo) |
| 32 | 4 | Nanosegundos de esa fecha |
| 36 | 4 | Cero |
| 40 | 8 | Primer bloque del contenido (0 si está vacío) |
| 48 | 8 | Bloques del contenido |
| 56 | 32 | SHA-256 del contenido |
| 88 | 40 | Cero |

El contenido de cada inodo ocupa bloques **seguidos**. En una imagen de solo lectura hecha de
una vez, no hace falta más: no hay huecos ni fragmentación.

### Una carpeta

Su contenido son sus entradas, **ordenadas por nombre** (byte a byte). Cada una:

| Byte | Tamaño | Campo |
|---|---|---|
| 0 | 8 | Inodo |
| 8 | 1 | Tipo, como en el inodo |
| 9 | 1 | Longitud del nombre (1 a 255) |
| 10 | — | El nombre, en UTF-8, sin `/` ni byte 0 |

Cada entrada se rellena con ceros hasta un múltiplo de 8. `.` y `..` no se guardan: los pone
el servidor, como hace Unix.

### Un enlace simbólico (versión 1)

Su contenido es la ruta a la que apunta, tal cual, sin byte 0 al final; su tamaño, la longitud
de esa ruta. Tiene permisos `0777`, como en Unix, y su SHA-256 como cualquier contenido. Una
ruta relativa se toma desde la carpeta del enlace. El servidor los sigue al resolver una ruta,
como mucho 40 seguidos (después, `ELOOP`).

### Los números de inodo

La raíz es el 1. Los demás se numeran recorriendo el árbol a lo ancho, con las entradas de
cada carpeta en orden de nombre. La misma entrada da siempre la misma imagen, byte a byte.

## La herramienta

```bash
python3 kernel/helixfs.py IMAGEN [--file DESTINO=ORIGEN ...] [--link DESTINO=OBJETIVO ...] [--cpio FICHERO] [--tree CARPETA]
```

- Hace la imagen del árbol fijo de N5, que desde N6 está bajo `/disk`, porque el disco es la
  raíz de las tareas de Linux:
  - `/disk/etc/os-release`, el de Ubuntu 24.04 byte a byte (su SHA-256 está en la
    herramienta);
  - `/disk/data/random.bin`, 8 MiB pseudoaleatorios: SHA-256 de `helixfs random.bin` y un
    contador;
  - `/disk/dir/a.txt` y `/disk/dir/sub/señal.txt`, carpetas anidadas y un nombre en UTF-8.
- Cada `--file` pone los bytes de ORIGEN en DESTINO, como programa (`0755`). Así llegan en N6
  el cargador y la glibc de Ubuntu y sus coreutils. `kernel/run.sh` los saca de sus paquetes,
  con cada SHA-256 comprobado.
- Cada `--link` pone en DESTINO un enlace simbólico a OBJETIVO (hito N9: `/bin/sh`, que apunta
  al BusyBox del disco).
- `/tmp` es una carpeta en la que todos pueden escribir (`1777`), y en el disco está vacía.
- Todo con dueño y grupo 1000, permisos `0755` las carpetas y los programas, `0644` los demás
  ficheros y `0777` los enlaces, y fecha 2026-11-02 00:00:00 UTC.
- `--cpio` escribe el mismo árbol, desde la raíz, como archivo cpio (newc), con el mismo dueño,
  los mismos permisos y las mismas fechas. Es para el initramfs de Linux, la vara de medir,
  que no lee helixfs.
- `--tree` escribe los ficheros en una carpeta, para que el host calcule sus SHA-256 con sus
  propias herramientas (`sha256sum`).

No usa nada de Linux: solo la biblioteca estándar de Python. Hecha en Windows y en el
contenedor de Ubuntu, da la misma imagen, byte a byte.

## La capa escribible (hito N9)

El servidor `fs` pone encima del disco una capa que guarda en su memoria, como el `overlayfs`
de Linux sobre un disco de solo lectura:

- Lo que se crea (ficheros, carpetas, enlaces y nombres de sockets) vive en la capa.
- Un fichero del disco que se abre para escribir se copia entero a la capa antes.
- Un nombre del disco que se borra o se renombra queda tapado (*whiteout*). El disco no cambia
  nunca, y sus SHA-256 siguen valiendo.
- Una carpeta de la capa encima de una del disco muestra las dos juntas. Renombrar una carpeta
  del disco da `EXDEV`, como en `overlayfs`.
- Los inodos de la capa empiezan en 2³²; los del disco están por debajo.
- Cada fichero de la capa guarda su contenido en páginas suyas, y el núcleo puede mapear esas
  mismas páginas para un `MAP_SHARED`.

Lo escrito se pierde al apagar.

## Lo que la versión 1 no tiene

- **Escritura en el disco.** Escribir pide reservar bloques y mantener los SHA-256 al día hacia
  arriba, hasta el superbloque. Es para una versión posterior.
- **Ficheros especiales y atributos extendidos.**
- **Un límite pensado.** Desde N9, el servidor guarda la tabla de inodos entera en memoria
  (hasta 2²⁰ inodos) y lee cada carpeta entera cada vez que la recorre.

## Mejora 7 · lo escrito se guarda en el disco (fijada el 2026-11-02, antes de escribir el código)

Hasta N9, lo que escriben los programas de Linux vive en la capa que el servidor `fs` guarda en su
memoria, y se pierde al apagar. En la mejora 7, `sync`, `fsync`, `fdatasync` y `syncfs` lo guardan
en el disco, en helixfs, sin perder su rasgo: cada inodo guarda el SHA-256 de su contenido, y el
superbloque el de la tabla de inodos, así que el disco entero se sigue comprobando desde el
superbloque hacia abajo. Todo sigue en el anillo 3: el driver aprende a escribir, y `fs` a guardar
su capa. El núcleo solo pasa la petición (N1.6).

**Diseño**:

- **El driver escribe.** Con virtio 1.0: `VIRTIO_BLK_T_OUT` para escribir y `VIRTIO_BLK_T_FLUSH`
  para que lo escrito quede en el disco de verdad, y no en una caché del dispositivo (acepta
  `VIRTIO_BLK_F_FLUSH`). En su `READY` dice si el dispositivo es de solo lectura
  (`VIRTIO_BLK_F_RO`). Su ventana se cede a `fs` también para escribir: `fs` pone ahí lo que el
  driver escribe.
- **helixfs, versión 2**:
  - **Dos superbloques**, en los bloques 0 y 1. Cada uno lleva un número de generación y el
    SHA-256 de sí mismo. Vale el bueno con la generación mayor; uno a medio escribir no es bueno.
  - **Copia en escritura.** Un commit nunca escribe en un bloque vivo. Primero, lo nuevo
    (contenidos de ficheros y carpetas, y una tabla de inodos nueva) va a bloques libres. Después,
    `FLUSH`. Después, el superbloque nuevo, con la generación siguiente, en el hueco del otro.
    Después, `FLUSH` otra vez. Hasta que el superbloque nuevo está en el disco, el disco es el de
    antes; desde entonces, el nuevo. Nunca una mezcla: el corte entre los dos es una sola escritura
    de un bloque.
  - **El espacio libre no se guarda.** Es lo que no usan los superbloques, la tabla y los
    contenidos de sus inodos, y se calcula al montar. No hay un mapa de bits que mantener al día,
    ni que pueda contradecir a la tabla.
  - **Los números de inodo se mantienen.** Un fichero cambiado conserva el suyo; uno borrado lo
    deja libre para otro. Cada contenido sigue en bloques seguidos.
- **`fs` guarda su capa** (un commit, la petición `SYNC`):
  - Lo que la capa tiene va al disco, y lo que tapaba (lo borrado, lo renombrado) deja libres sus
    inodos y sus bloques.
  - Tras el commit, la capa se vacía, salvo los ficheros que siguen abiertos o mapeados: esos se
    quedan en memoria, ya guardados.
  - Si una petición al driver falla, o el driver se para a mitad, el commit se deja. `fs` mira en
    el disco qué superbloque quedó, y lo que no llegó a guardarse sigue en la capa para el
    siguiente.
  - Un disco que no se puede escribir (versiones 0 y 1, o un dispositivo de solo lectura) sigue
    como en N9: lo escrito vive en la memoria, y un `SYNC` da 0, como un `fsync` en un tmpfs.
- **La personalidad Linux**: `fsync`, `fdatasync` y `syncfs` sobre un fichero del disco, y `sync`,
  piden un commit a `fs` y esperan su respuesta. Un `fsync` guarda todo lo escrito, no solo ese
  fichero, como el commit de un diario.
- **El núcleo olvida las páginas que guardaba** (mejora 6) de los inodos que un commit cambia o
  libera: la respuesta de `SYNC` le dice cuáles. Sigue sin saber nada del formato.
- **La herramienta**: `helixfs.py IMAGEN --version 2 --free-mib N` hace un disco escribible, con N
  MiB libres. `helixfs.py --check IMAGEN [--tree CARPETA]` comprueba una imagen desde el
  superbloque hacia abajo con su propio código (Python y `hashlib`, no el de `fs`), y saca sus
  ficheros para que el host los compruebe con `sha256sum`.

**Cómo se prueba.** El disco de N5 a N9 sigue siendo de solo lectura y no cambia: N5.1 compara su
SHA-256 con el del host al empezar, como siempre. La mejora se prueba en otro disco, `m7.img`, que
el host hace en helixfs 2 con el árbol de N5, el BusyBox de N4 en `/usr/bin/busybox` (y `/bin/sh`,
un enlace a él), `linux-check` y 32 MiB libres. Ese disco arranca solo, **tres veces seguidas**
(P1, P2 y P3), sin rehacerlo entre una y otra. En esos arranques el disco es la raíz de las tareas
de Linux, y el núcleo solo hace la prueba de la mejora: un fichero `m7.boot` en la partición de
arranque le dice el número del arranque (`kernel/m7.sh`). Antes de cada uno, el host calcula el
SHA-256 de la imagen entera, y con `helixfs.py --check --tree` y `sha256sum`, el de cada fichero.

Los guiones están fijados en `kernel/keep-cases.rs`. Cada uno es `sh -c GUION`, con el BusyBox del
disco, `argv[0]` igual a `sh`, el entorno de N4 y sin entrada estándar:

| Arranque | Qué escribe y guarda |
|---|---|
| P1 | (1) carpetas anidadas, un nombre en UTF-8, añadir a un fichero, un fichero vacío y un enlace, con `sync`; (2) una copia de BusyBox (2 MB) con `chmod 700`, y 1,2 MB de `random.bin` con `dd`, con `sync`; (3) cambiar, borrar y mover ficheros del propio disco, con `sync`; (4) `linux-check fsync`: escribe 100 KiB, `fsync`, `pwrite` y `fdatasync`, `ftruncate` y `fsync`, y `syncfs` |
| P1 | El cambio X (un fichero de 575 KiB, una carpeta, un borrado y un renombrado), que se guarda con cortes (C3 a) |
| P2 | (5) añadir, borrar una carpeta entera, escribir en medio de un fichero con `dd conv=notrunc` y mover, con `sync`. Después, el cambio C (un fichero de 917 KiB y un borrado), cuyo commit corta la luz (C3 b) |
| P3 | (6) añadir, una carpeta y una copia, con `sync` |

El guion de mirar (`LOOK`) dice de `/keep`, `/disk/dir` y `/disk/etc` el nombre, el tipo y los
permisos de cada cosa, el tamaño y el SHA-256 de cada fichero, y adónde apunta cada enlace. Cada
arranque lo ejecuta al empezar (salvo P1) y al terminar.

**Criterios**, en QEMU con OVMF:

| # | Criterio | Umbral |
|---|---|---|
| C1 | **Lo escrito sigue ahí al volver a arrancar.** Lo que P1 escribe y guarda está en P2, byte a byte, y lo de P2, en P3: el guion de mirar da al empezar cada arranque las mismas líneas que al terminar el anterior. Y cada arranque empieza con el disco que dejó el anterior: el SHA-256 de la imagen entera, que lee el driver al empezar, es el que calcula el host | 2 de 2 pares, idénticas; el SHA-256, en los 3 arranques |
| C2 | **El árbol de Merkle, entero.** (a) Tras cada guion que escribe, tras cada corte de C3 (a) y tras los 200 commits de C5, una lectura en frío (los dos superbloques, la tabla y todos los contenidos, leídos del disco como al montar) da por buenos todos los SHA-256 desde el superbloque, sin inodos huérfanos, y da el mismo estado que `fs` tiene montado: la misma generación y el mismo SHA-256 de la tabla. (b) Al empezar cada arranque, `VERIFY` da por buenos todos los ficheros, y son los que el host saca de la imagen, con el SHA-256 de `sha256sum`. (c) Tras cada arranque, `helixfs.py --check`, en el host, da la imagen por buena | todo bueno, en cada comprobación |
| C3 | **Un commit cortado deja el disco de antes o el de después, nunca una mezcla.** (a) En P1, el commit del cambio X se corta tras su petición j al driver (`storage::fail_after`), para cada j desde 1 hasta la última del commit. Tras cada corte, la lectura en frío da el estado de antes o el de después, entero (su SHA-256 de la tabla, y todo bueno), y `fs` sigue sirviendo. El `sync` que ya no se corta lo guarda. (b) Un corte de verdad: en P2, QEMU se apaga a mitad del commit del cambio C, tras su petición 5. P3 encuentra entero el estado del último commit de P2 (C1), sin nada de C, y el host lo da por bueno (C2 c) | todos los j; (b), sí |
| C4 | **Lo de antes, igual.** N1 a N9 (y las mejoras 5 y 6) se siguen cumpliendo en 3 de 3 arranques, con el disco de solo lectura de siempre. En esos arranques, `sync` y `linux-check fsync` sobre `/tmp` dan 0, y lo escrito sigue en la capa de la memoria, como en N9 | 3 de 3 |
| C5 | **Salud.** 200 commits seguidos (`linux-check churn-sync`: 100 veces crear un fichero en `/keep`, escribir 64 KiB, `fsync`, borrarlo y `fsync` de la carpeta) dejan como al principio los marcos y el montón libres, la capa de `fs` y, en el disco, los bloques libres y los inodos de la tabla | iguales |
| C6 | **Medido**, en la misma máquina emulada: escribir 1 MiB en un fichero y guardarlo con `fsync` (`linux-check commit`, media de 20, el `fsync` solo y la vuelta entera), en Hélix y en Linux 6.8 con ext4 sobre un disco virtio igual. Y lo que escribe en Hélix ese commit: peticiones al driver y bloques | se dice; como mucho 1 MiB y 8 bloques más (264) |

N1.6 sigue: en el anillo 0 no entra código de fuera ni código de disco o de ficheros.

**Lo que la mejora 7 no cubre, y se dice**:

- **Un disco de verdad con caché volátil**, que puede perder o desordenar lo que no se ha mandado
  con `FLUSH`. Los cortes de la prueba caen entre peticiones, y QEMU escribe cada petición en el
  orden en que le llega. Lo que protege a un disco de verdad son los dos `FLUSH`, y aquí no se
  prueban contra uno.
- **Guardar solo.** Sin `sync` ni `fsync`, lo escrito se pierde al apagar (Linux lo guarda solo al
  cabo de unos segundos).
- **Escrituras síncronas** (`O_SYNC`, `O_DSYNC`).
- **Copiar solo lo cambiado.** Cambiar un byte de un fichero lo reescribe entero en el siguiente
  commit, y cada commit reescribe la tabla entera.
- **Fragmentación.** Cada contenido va en bloques seguidos: un fichero mayor que el mayor hueco
  libre da `ENOSPC`, aunque en total quepa.
- **El disco de N5 a N10, escribible**, y más de un disco a la vez.
- **Los nombres de los sockets**, que siguen solo en la capa, y las fechas, que siguen fijas.
- Un fichero abierto durante un commit tiene el número de inodo de la capa hasta que se cierra;
  después, el del disco.
