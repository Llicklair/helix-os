# El núcleo de Hélix

El 2026-11-01 Marcos decidió **adelantar la fase 2**: empezar ya el núcleo propio, en vez
de esperar a cruzar la puerta 1. Hasta ese día, Hélix Live arrancaba el núcleo Linux
compilado por Ubuntu, con una base mínima de Ubuntu encima (`docs/sistema.md`). Eso fue un
andamio, la vía que el whitepaper da para la fase 1. A partir de aquí:

- Linux sigue siendo el **laboratorio del sistema inmune**, hasta portarlo (puerta 1).
- El núcleo de Hélix crece en este repositorio, en `kernel/`, con sus propios hitos.

## Qué pide el whitepaper, y cómo se traduce

| El whitepaper | En el núcleo |
|---|---|
| Microkernel en Rust: el núcleo solo gestiona memoria, planificación, interrupciones y comunicación entre procesos | Eso y nada más. Drivers, sistemas de ficheros y red, fuera, como procesos (hitos posteriores) |
| Unos pocos miles de líneas, para poder verificarlo | Se cuenta en cada hito. **Ninguna dependencia de fuera del repositorio**: todo lo que se ejecuta en el anillo 0 está aquí y se puede leer |
| Capacidades no falsificables; no hay root | Cada tarea solo puede usar lo que su tabla de capacidades le da (hito N2) |
| La capa inmune observa los eventos del núcleo | El motor (`helix-immune`, ya `no_std`) ve las llamadas al sistema directamente, sin eBPF (hito N2) |
| Unificación: lo mejor de Linux, macOS y Windows; sus programas con capas aisladas | Un núcleo y varias **personalidades**: Linux traduciendo sus llamadas al sistema (como WSL1), Windows con Wine sobre esa capa y, por petición de Marcos, macOS (como Darling). Ninguna capa da más permisos por venir de donde viene |

No se fusionan los núcleos de Linux, Windows y macOS: son decenas de millones de líneas con
diseños incompatibles. Se toman sus ideas y se ejecutan sus programas.

## Diseño de partida

- **Arranque**: UEFI → `helix-boot`, una aplicación UEFI propia que lleva el núcleo dentro.
  Monta las tablas de páginas, recoge el mapa de memoria, sale de los servicios de arranque
  del firmware y salta al núcleo.
- **Memoria virtual**: el núcleo vive en la mitad alta (`0xffff_ffff_8000_0000`). Toda la
  memoria física está mapeada aparte (`0xffff_8000_0000_0000`). La mitad baja queda para
  las tareas.
- **Plataforma**: x86_64. Se prueba en QEMU con OVMF, que ya usa Hélix Live. Consola por
  el puerto serie; la pantalla, más adelante.

## Hitos

| Hito | Qué | Estado |
|---|---|---|
| N1 | Arranca y se gobierna solo: memoria, interrupciones, temporizador, planificación | criterios abajo |
| N2 | Tareas de usuario aisladas, llamadas al sistema, mensajes con capacidades y el sistema inmune dentro | se fija antes de empezarlo |
| N3 | Personalidad Linux: un binario estático de Linux, sin modificar, se ejecuta | — |
| N4 | Drivers fuera del núcleo (virtio), disco y sistema de ficheros | — |
| N5 | Windows sobre la personalidad Linux (Wine); macOS (cargador Mach-O, como Darling) | — |

## Hito N1 · el núcleo arranca y se gobierna solo (fijado el 2026-11-01, antes de construirlo)

En QEMU con OVMF, por el puerto serie. Cada prueba del núcleo escribe su resultado en una
línea `HELIX-KERNEL:`.

| # | Criterio |
|---|---|
| N1.1 | Arranca por UEFI con su propio cargador, sale de los servicios de arranque del firmware y escribe en el puerto serie |
| N1.2 | **Memoria**: toma el mapa de memoria del firmware y monta sus propias tablas de páginas (núcleo en la mitad alta y memoria física aparte). Las pruebas de marcos (cada marco una sola vez), de páginas (mapear, traducir, desmapear) y del montón (bloques que no se pisan, verificados) pasan |
| N1.3 | **Interrupciones**: un breakpoint llega a su manejador y la ejecución vuelve. El temporizador del APIC late y su cuenta avanza |
| N1.4 | **Planificación con desalojo**: dos hilos del núcleo que nunca ceden el paso avanzan los dos, solo porque el temporizador los alterna |
| N1.5 | **Salud**: una pasada de estrés de 100 000 reservas y liberaciones verificadas y 10 000 cambios de contexto, sin ninguna excepción inesperada y sin perder memoria (los marcos libres al final son los del principio), en 3 arranques seguidos |
| N1.6 | **Pequeño y propio**: ninguna dependencia fuera del repositorio, y se publica cuántas líneas tiene (el cargador aparte) |
