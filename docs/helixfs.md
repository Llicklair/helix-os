# helixfs · el formato de disco de Hélix

helixfs es el formato de disco propio de Hélix (hito N5, [`nucleo.md`](nucleo.md)). Está
diseñado aquí y no sale de ningún otro sistema. La versión 0 es de solo lectura: la imagen se
hace de una vez, a partir de un árbol fijo, con `kernel/helixfs.py`, y el servidor de
ficheros `fs` la lee.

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
| 8 | 4 | Versión: 0 |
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
| 0 | 2 | Tipo: 1 fichero, 2 carpeta |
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

### Los números de inodo

La raíz es el 1. Los demás se numeran recorriendo el árbol a lo ancho, con las entradas de
cada carpeta en orden de nombre. La misma entrada da siempre la misma imagen, byte a byte.

## La herramienta

```bash
python3 kernel/helixfs.py IMAGEN [--file DESTINO=ORIGEN ...] [--cpio FICHERO] [--tree CARPETA]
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
- Todo con dueño y grupo 1000, permisos `0755` las carpetas y los programas y `0644` los
  demás ficheros, y fecha 2026-11-02 00:00:00 UTC.
- `--cpio` escribe el mismo árbol, desde la raíz, como archivo cpio (newc), con el mismo dueño,
  los mismos permisos y las mismas fechas. Es para el initramfs de Linux, la vara de medir,
  que no lee helixfs.
- `--tree` escribe los ficheros en una carpeta, para que el host calcule sus SHA-256 con sus
  propias herramientas (`sha256sum`).

No usa nada de Linux: solo la biblioteca estándar de Python. Hecha en Windows y en el
contenedor de Ubuntu, da la misma imagen, byte a byte.

## Lo que la versión 0 no tiene

- **Escritura.** Escribir pide reservar bloques y mantener los SHA-256 al día hacia arriba,
  hasta el superbloque. Es para una versión posterior.
- **Enlaces simbólicos, ficheros especiales, atributos extendidos.**
- **Un límite pensado.** El servidor de N5 guarda la tabla de inodos entera en memoria (hasta
  256 inodos) y lee cada carpeta entera (hasta 64 KiB).
