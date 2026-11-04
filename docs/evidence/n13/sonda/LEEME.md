# Sonda de N13 (2026-11-04)

Lo que pide la sesión de escritorio de Hélix Live, mirado en Linux como herramienta de desarrollo
(un contenedor de Ubuntu 24.04, `cage` sin pantalla, `strace` y `WAYLAND_DEBUG`), antes de fijar los
criterios de N13 (`docs/nucleo.md`). `probe.sh` la corre y `analyze.py` lee las trazas, que no se
guardan por tamaño. Cada carpeta es una pasada:

- `base`: `kiosk.py`, como en Hélix Live.
- `nojit`: sin JIT y sin EGL. WebKit no arranca («Could not create default EGL display»).
- `soft`: sin JIT, Mesa con `softpipe` y Skia en la CPU. Carga; solo queda la página RWX de libffi.
- `ckiosk`, `ckiosk2`: el quiosco en C (`kernel/helix-kiosk/kiosk.c`), en modo de prueba. Ninguna
  página RWX. Las dos fotos difieren en 10 píxeles (Skia pinta en varios hilos).
- `st1`, `st2`: lo mismo con `WEBKIT_SKIA_CPU_PAINTING_THREADS=0`. Las dos fotos, iguales.

`packages.txt` son los paquetes del contenedor de ese día, con versión y tamaño (KiB).
