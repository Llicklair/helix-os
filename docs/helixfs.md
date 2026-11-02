# helixfs · el formato de disco de Hélix

helixfs es el formato de disco propio de Hélix (hito N5, [`nucleo.md`](nucleo.md)). Está
diseñado aquí y no sale de ningún otro sistema. La imagen se hace de una vez, a partir de un
árbol fijo, con `kernel/helixfs.py`, y el servidor de ficheros `fs` la lee. La versión 1 (hito
N9) añade los enlaces simbólicos. Lo que se escribe va a una capa en la memoria del servidor,
encima del disco (ver abajo). Desde la versión 2 (mejora 7), `sync` y `fsync` guardan esa capa
en el disco, con copia en escritura; las versiones 0 y 1 siguen siendo de solo lectura.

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
| 8 | 4 | Versión: 1 (el servidor lee también la 0, que no tiene enlaces, y la 2, que se escribe) |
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

**Lo que es igual se guarda una vez** (hito N10): dos inodos con el mismo SHA-256 apuntan a los
mismos bloques. Los DLL del prefijo de Wine son copias de los de Wine, y así el disco no los
lleva dos veces. El formato no cambia: un lector ya lee cada inodo por su primer bloque y su
número de bloques, y nada le decía que no los compartiera con otro. En la versión 2 (abajo) vale
igual: un commit nunca escribe en un bloque vivo, y el espacio libre sale de la tabla, así que un
bloque compartido sigue ocupado mientras lo use algún inodo. `--check` lo acepta (el mismo
contenido, con el mismo SHA-256).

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

### La versión 2 (mejora 7): un disco que se escribe

| Bloques | Qué |
|---|---|
| 0 y 1 | Los dos superbloques |
| 2 … | La tabla de inodos y los contenidos, como en la versión 1, al hacer la imagen |
| después | Bloques libres (`--free-mib`) |

Cada superbloque tiene los campos de la versión 1 (con la versión 2 y el primer bloque de la
tabla donde esté), y además:

| Byte | Tamaño | Campo |
|---|---|---|
| 88 | 8 | Generación: 1 la de la imagen, una más en cada commit |
| 96 | 32 | SHA-256 de los bytes 0 a 95 de este superbloque |

- **Vale el superbloque bueno de generación mayor.** Uno a medio escribir no cuadra con su
  SHA-256 y no vale. La imagen nueva lleva la generación 1 en el bloque 0, y el bloque 1 a ceros.
- **Un commit nunca escribe un bloque vivo.** Los contenidos nuevos y una tabla entera nueva van
  a bloques libres; después, `FLUSH`; después, el superbloque con la generación siguiente, en el
  hueco del que no vale ahora; después, `FLUSH`.
- **El espacio libre no se guarda**: son los bloques que no usan los dos superbloques, la tabla ni
  el contenido de ningún inodo en uso. Se calcula de la tabla al montar y tras cada commit.
- **Un inodo libre** tiene sus 128 bytes a cero. Los libres del final de la tabla no se guardan.
- **Los números se mantienen**: un fichero cambiado conserva el suyo, y uno borrado lo deja para
  otro.

`helixfs.py --check IMAGEN [--tree CARPETA]` lee una imagen de cualquier versión como la monta el
servidor y la comprueba entera: el superbloque que vale, la tabla contra su SHA-256, cada inodo al
que se llega desde la raíz contra el suyo (una sola vez cada uno, sin huérfanos), las entradas de
cada carpeta en orden, y ningún contenido fuera de la imagen ni encima de otro (salvo el mismo
contenido compartido). Con `--tree`, saca los ficheros.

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
- `--import CARPETA` pone en la raíz del disco todo lo que hay en CARPETA: ficheros, carpetas y
  enlaces, con sus nombres (hito N10: el árbol de Wine y su prefijo, que hace
  `kernel/wine-tree.sh`). Un fichero con algún bit `x` es un programa (`0755`). Si una ruta ya
  es una carpeta del árbol fijo y en CARPETA es un enlace, gana la carpeta.
- `/tmp` es una carpeta en la que todos pueden escribir (`1777`), y en el disco está vacía.
- `/etc/helix/data` lista los sitios de datos del sistema sellado (hito N11): `/tmp`, `/w` y
  `/wine`, uno por línea. Con sello, solo en ellos se escribe.
- `--seal FICHERO` escribe el sello del disco (hito N11): el SHA-256 de su tabla de inodos, la
  raíz de su árbol de Merkle. `kernel/run.sh` compila el núcleo con él.
- `--tamper SALIDA --path RUTA [--path RUTA…] [--rehash]` (hito N11) no hace una imagen: copia
  IMAGEN con un byte cambiado en medio de cada RUTA, que no puede compartir bloques con otro
  contenido. Sin `--rehash`, nada más (el fichero ya no cuadra con su inodo). Con `--rehash`,
  rehace hacia arriba el SHA-256 de cada inodo, el de la tabla y el superbloque: un disco que
  cuadra por dentro, pero cuya raíz ya no es el sello.
- Todo con dueño y grupo 1000, permisos `0755` las carpetas y los programas, `0644` los demás
  ficheros y `0777` los enlaces, y fecha 2026-11-02 00:00:00 UTC.
- `--cpio` escribe el mismo árbol, desde la raíz, como archivo cpio (newc), con el mismo dueño,
  los mismos permisos y las mismas fechas. Es para el initramfs de Linux, la vara de medir,
  que no lee helixfs.
- `--tree` escribe los ficheros en una carpeta, para que el host calcule sus SHA-256 con sus
  propias herramientas (`sha256sum`).
- Mejora 7: `--version 2 --free-mib N` hace un disco de la versión 2 con N MiB libres, y
  `--check` lee y comprueba una imagen en vez de hacerla (arriba). Sin `--version`, la imagen es
  la de la versión 1, byte a byte la de antes.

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

En un disco de las versiones 0 y 1, lo escrito se pierde al apagar. En uno de la versión 2 que se
puede escribir, `sync`, `fsync`, `fdatasync` y `syncfs` lo guardan (mejora 7, abajo).

## Lo que la versión 1 no tiene

- **Escritura en el disco.** Escribir pide reservar bloques y mantener los SHA-256 al día hacia
  arriba, hasta el superbloque. Es la versión 2 (mejora 7, arriba).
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

**Cómo se construyó**:

- **El driver** (`virtio-blk.rs`, 409 líneas) acepta `VIRTIO_BLK_F_FLUSH` si el dispositivo lo
  ofrece, y entonces QEMU guarda en caché lo escrito y lo lleva al fichero de la imagen con cada
  `FLUSH`. Su `READY` dice en un byte si el dispositivo es de solo lectura y si tiene caché.
  `FAIL_AFTER` cuenta ahora todas las peticiones (lecturas, escrituras y `FLUSH`), y con 0 se
  retira.
- **El commit** (`helix-user/src/bin/fs/commit.rs`) se hace en dos pasos:
  - **El plan**, sin escribir nada. Cada nodo de la capa recibe su número: el del inodo del disco
    del que salió o como el que se guardó, o el libre más bajo. Se rehacen solo las carpetas
    donde hay un nombre de la capa o un *whiteout*, y una carpeta cuyas entradas no cambian no se
    reescribe. Lo que ninguna carpeta lista ya se libera, con todo lo que tiene debajo. Los
    bloques salen del primer hueco que cabe, así que el mismo disco y la misma capa dan siempre
    el mismo plan.
  - **La escritura**: los contenidos y la tabla nueva por la ventana del driver (32 bloques por
    petición), `FLUSH`, el superbloque y `FLUSH`. Si una petición falla o el driver vuelve a
    arrancar, el commit se para (`stopped`): ya no sale nada más de él, ni hacia el driver nuevo.
    Después, `fs` lee los dos superbloques (`reconcile`): si el nuevo llegó, el commit vale; si
    no, el disco es el de antes y la capa lo guarda todo para el siguiente.
- **Tras el commit**, los nombres y los *whiteouts* de la capa se van. Los manejadores abiertos de
  sus carpetas pasan a ser del disco. Un fichero abierto se queda, ya guardado, y sale de la capa
  al cerrarse si no cambió. Uno que se borró estando abierto se copia antes a la capa, sin nombre,
  y su número no se reutiliza mientras corre el servidor.
- **El núcleo** recuerda qué pidió cada ranura. Cuando llega la respuesta de un `SYNC`, olvida las
  páginas guardadas (mejora 6) de los inodos que lista (`storage::forget_changed`). La
  personalidad Linux manda `fsync`, `fdatasync` y `syncfs` de un fichero del disco, y `sync`,
  como `SYNC`.
- **`CHECK`** monta en frío: lee los dos superbloques, la tabla y todo el contenido, y lo comprueba
  todo sin tocar lo montado. **`VERIFY`** recorre ahora el árbol desde la raíz: un inodo puede ir
  antes que su carpeta, y un inodo en uso al que no se llega es un error.
- **La prueba** (`tests_m7.rs`, `kernel/m7.sh`): en los arranques de la cadena, el núcleo solo
  arranca el disco y hace la prueba de la mejora. Para C3 (b), el guardián del driver apaga la
  máquina (`storage::cut_power`) en vez de volver a arrancarlo. La imagen `m7.img` y la de ext4
  de Linux viven en el `/tmp` del contenedor, no en la carpeta que comparte con Windows: así sus
  `FLUSH` llegan al disco de Linux de WSL2 igual para los dos.

**Resultado (2026-11-02): cumplida**, los seis criterios. Lo comprueba `bash kernel/run.sh`: los 3
arranques de siempre y la cadena P1, P2 y P3. Los brutos están en
[`evidence/mejora7/`](evidence/mejora7/): `run.log` es la pasada entera; `m7-serial-1.log` a
`m7-serial-3.log`, los arranques de la cadena; `keep-p1.txt` a `keep-p3.txt`, lo que dijo el
guion de mirar en cada uno; y `fsync-linux.txt`, la medida de Linux.

| # | Resultado |
|---|---|
| C1 | ✓ **P2 ve al empezar lo mismo que P1 al terminar, byte a byte** (36 líneas del guion de mirar), **y P3 lo mismo que P2** (32 líneas). Entre ellas: la copia de BusyBox (2 124 608 bytes, `chmod 700`), los 1 228 800 bytes de `random.bin` con 5 bloques cambiados por `dd conv=notrunc` en P2, el nombre `vacío`, el enlace `d/l` (hasta que P2 borra `d`), `os-release` movido a `/keep`, y `a.txt` con una línea más en cada arranque. El driver leyó al empezar los 47 751 168 bytes de la imagen, y su SHA-256 fue el del host en los 3 arranques |
| C2 | ✓ (a) La lectura en frío dio todo bueno y el mismo estado que el servidor tenía montado tras los 6 guiones, tras los 18 intentos de C3 (a) y tras los 200 commits de C5. (b) `VERIFY` dio los 7, 13 y 13 ficheros que el host sacó de la imagen antes de cada arranque, con el SHA-256 de `sha256sum`. (c) `helixfs.py --check` dio la imagen por buena 4 veces (antes de cada arranque y después del último), y cada vez con la generación y la tabla que había guardado el arranque anterior: 241, 242 y 243 |
| C3 | ✓ (a) El commit del cambio X, cortado tras su petición j para j = 1 a 17: **16 veces el disco de antes** (generación 7, entero) **y 1 el de después** (generación 8, entero; el corte tras la 17.ª, el último `FLUSH`, cuando el superbloque nuevo ya estaba escrito). **Ninguna mezcla.** Con j = 18 el commit ya no se corta, y guarda X. El servidor siguió sirviendo tras cada corte. (b) P2 apagó la máquina a mitad del commit del cambio C, tras su petición 5. P3 encontró la generación 242 con la tabla que P2 había guardado (`996ad048…`): sin `/keep/c.txt` y con `/keep/bb`, que C borraba. El host también |
| C4 | ✓ N1 a N9 en 3 de 3 arranques, con los casos de N4 a N9 idénticos a Linux en los tres, y el SHA-256 del disco de solo lectura igual al del host (N5.1). En los tres, `sync` y `linux-check fsync` sobre `/tmp` dieron 0, `/tmp/s` y `/tmp/f` siguieron en la capa de la memoria, y no hubo ningún commit |
| C5 | ✓ 200 commits seguidos: marcos libres 254 514 → 254 514, montón 16 706 160 → 16 706 160 bytes, la capa [0, 0, 0, 0, 0] → [0, 0, 0, 0, 0]; en el disco, 7166 → 7166 bloques libres y 32 → 32 inodos en la tabla (31 en uso). La lectura en frío, después, todo bueno |
| C6 | ✓ En la misma máquina emulada (abajo). El commit de 1 MiB mandó al driver **14 peticiones** (2 lecturas de carpetas, 8 escrituras de 128 KiB, la tabla, el superbloque y 2 `FLUSH`) y escribió **258 bloques**: el MiB, la tabla y el superbloque (umbral, 264) |

| Medido (media de 20) | Hélix | Linux 6.8, ext4 |
|---|---|---|
| Escribir 1 MiB en un fichero y guardarlo con `fsync`: solo el `fsync` | 74,3 millones de ciclos | 29,3 millones |
| La vuelta entera (crear, escribir, `fsync` y cerrar) | 89,3 millones | 67,5 millones |

En una pasada anterior de la cadena, con el mismo código, Hélix dio 76,6 y 91,7 millones.

Con la mejora, el núcleo tiene **13 152 líneas** de Rust, 2418 de ellas pruebas de arranque (en
N9, 12 599 y 1942). El servidor de ficheros pasa de 1350 a 2383 líneas, el driver de 350 a 409, y
los protocolos de 403 a 548. En el anillo 0 no entró nada de disco ni de ficheros: el núcleo solo
pasa el `SYNC` y olvida las páginas que le dicen. El camino de las llamadas no cambió: la llamada
vacía da 606-650 ciclos (N9, 620-636) y `getppid` en `linux-check` 648-736 (N9, 641-752).

**Cómo hay que leerlo**:

- **El `fsync` de Hélix cuesta 2,5 veces el de ext4, y la vuelta entera 1,3 veces.** Lo que Hélix
  hace y ext4 no: calcula en el anillo 3 el SHA-256 del MiB entero (el árbol de Merkle), copia el
  MiB de las páginas de la capa a la ventana del driver, y manda las 8 escrituras una detrás de
  otra, esperando cada respuesta. Cuánto pesa cada cosa no se midió por separado. Escribir el MiB
  antes del `fsync` cuesta menos en Hélix (15 millones, frente a 38), porque se queda en las
  páginas del servidor.
- **Lo que se ve de los cortes es lo que QEMU deja en el fichero.** Cortado tras la escritura del
  superbloque (la petición 16), el disco fue el de antes: el driver se paró con la escritura ya
  pedida, y el dispositivo se paró y se reinició antes de hacerla. Cortado tras el último `FLUSH`,
  el de después. Las dos cosas valen: el paso de uno a otro es esa sola escritura.
- **La cadena es reproducible**: dos pasadas dieron las mismas generaciones, el mismo SHA-256 de
  la tabla en cada una y el mismo SHA-256 de la imagen tras P1. Los bloques se reparten siempre
  igual.
- La máquina es emulada, como en los hitos, y otra sesión usaba QEMU en el mismo ordenador a la vez.

**Lo que destapó**:

1. **La primera pasada de la cadena se paró en P1, en el guion 3**, por un fallo mío en `fs`: al
   copiar a la capa un fichero del disco (`copy_up`), el nodo nuevo se hacía sin nombre
   (`copy_of`) y no se marcaba con él. El primer `close` lo liberaba aunque su nombre seguía en la
   capa, y la siguiente búsqueda paraba el servidor. Habría pasado igual en el disco de N9 con
   cualquier fichero del disco abierto para escribir. Arreglado antes de medir; los criterios no
   cambiaron.
2. **Repasando el código antes de la segunda pasada salió otro**: si el driver volvía a arrancar
   durante una de las lecturas del plan, la carpeta que se leía se saltaba y el resto del commit
   seguía con el driver nuevo, así que se habría guardado un commit a medias. Ahora un commit
   parado no manda nada más (`stopped`), y solo se salta lo que de verdad ya no está. Los primeros
   cortes de C3 (a) caen justo en esas lecturas.
3. **El manejador de pánico de los programas del anillo 3 solo decía «panic».** Ahora dice el
   fichero, la línea y el mensaje (`helix-user/src/lib.rs`).

**Lo que la mejora 7 aún no tiene**, además de lo que no cubría:

- Un fichero mapeado con `MAP_SHARED` se queda en la capa y se reescribe entero en cada commit,
  porque el servidor no ve lo que se escribe en el mapa.
- Volver a arrancar `fs`: si para, lo no guardado se pierde, y el disco queda en su último commit.
- Una caché de las carpetas del disco: cada commit vuelve a leer las que cambian.

**Con N10 (2026-11-02).** La rama de la mejora 7 se juntó con main después de N10. En `bash
kernel/run.sh` pasaron los 3 arranques (N1 a N10, con M7.4), la cadena P1 a P3 y los casos de
Wine, comparados con Linux y con Windows 10. Todo salvo N7.2: en el caso 5, Linux escribió
«Terminated» (`linux.log`), la carrera del lado de Linux que ya describe N7, y los tres arranques
de Hélix no. Se repitió solo el arranque de Linux (`linux-otra-vez.log`), y sus líneas, todas, son
las de los tres arranques de Hélix. Los brutos están en
[`evidence/mejora7/con-n10/`](evidence/mejora7/con-n10/).
