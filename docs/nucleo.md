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
| Capacidades no falsificables; no hay root | Cada tarea solo puede usar lo que su tabla de capacidades le da (hito N3) |
| La capa inmune observa los eventos del núcleo | El motor (`helix-immune`, ya `no_std`) ve las llamadas al sistema directamente, sin eBPF (hito N3) |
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
| N1 | Arranca y se gobierna solo: memoria, interrupciones, temporizador, planificación | **cumplido** (2026-11-02) |
| N2 | Tareas de usuario aisladas y llamadas al sistema; el núcleo, protegido contra sí mismo | criterios abajo |
| N3 | Mensajes con capacidades entre tareas, y el sistema inmune dentro del núcleo | se fija antes de empezarlo |
| N4 | Personalidad Linux: un binario estático de Linux, sin modificar, se ejecuta | — |
| N5 | Drivers fuera del núcleo (virtio), disco y sistema de ficheros | — |
| N6 | Windows sobre la personalidad Linux (Wine); macOS (cargador Mach-O, como Darling) | — |

El 2026-11-02, antes de empezarlo, el antiguo N2 se partió en dos (N2 y N3): era
demasiado para un solo paso, y cada mitad se puede comprobar sola.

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

**Resultado (2026-11-02): cumplido**, los seis criterios en **3 de 3 arranques**. Lo
comprueba `bash kernel/run.sh`, y los brutos están en
[`evidence/nucleo-n1/`](evidence/nucleo-n1/).

| # | Resultado |
|---|---|
| N1.1 | ✓ OVMF arranca `helix-boot`, que carga el núcleo (4 segmentos en `0xffffffff80000000`), sale del firmware y salta. El núcleo escribe en el puerto serie |
| N1.2 | ✓ 1017 MiB en 260 467 marcos. Tablas de páginas propias (las del cargador dejan de usarse) y memoria física mapeada hasta 4 GiB. Pasan las pruebas de marcos (20 000, únicos y sin pisarse), de páginas y del montón (1000 bloques disjuntos e intactos) |
| N1.3 | ✓ El breakpoint vuelve; el temporizador pasa de 0 a 101 tics |
| N1.4 | ✓ Dos hilos que nunca ceden avanzan los dos (unas 53 000 → 105 000 vueltas cada uno) |
| N1.5 | ✓ 100 000 reservas y liberaciones verificadas y 10 002 cambios de contexto. Marcos libres 256 349 → 256 349; montón libre 16 711 584 → 16 711 584 bytes; ninguna excepción inesperada |
| N1.6 | ✓ **1349 líneas** de Rust en el núcleo, 69 en lo que comparte con el cargador y 357 en el cargador. **3 paquetes, los tres de este repositorio**. `check.sh` comprueba que siga así |

Como referencia, no como competición todavía: Linux pasa de los 30 millones de líneas,
y seL4, el microkernel verificado, ronda las 10 000 de C.

**Lo que destapó**:

1. **Un fallo de compilador, no de la máquina.** El primer arranque se quedaba esperando
   para siempre en N1.5.
   - `hlt`, `cli` y `sti` estaban declarados como instrucciones que no tocan memoria
     (`nomem`).
   - Con eso, el compilador podía sacar del bucle de espera la lectura del contador de
     cambios de contexto, y no la volvía a hacer nunca.
   - Arreglo: esas instrucciones son barreras para el compilador, y lo que el temporizador
     cambia es atómico.
2. **El enlazador dejaba la `.got` del `core` precompilado de Rust en una página compartida
   con `.rodata`.** El cargador lo rechazó, porque cada segmento tiene que tener sus propias
   páginas. Ahora va con los datos.
3. Una prueba mal escrita: medía el montón con una copia aún viva.

**Lo que N1 aún no tiene** (para N2): permisos por segmento (hoy todo el núcleo se puede
escribir), páginas de guarda en las pilas, y que el código de usuario pueda pedir algo.


## Hito N2 · tareas aisladas y llamadas al sistema (fijado el 2026-11-02, antes de construirlo)

En QEMU con OVMF, por el puerto serie, como N1. Los programas de prueba son ELF propios,
hechos en este repositorio, que el núcleo lleva dentro.

| # | Criterio |
|---|---|
| N2.1 | **Tareas de usuario**: el núcleo carga dos programas en el anillo 3, cada uno en su propio espacio de direcciones, y los dos avanzan con desalojo |
| N2.2 | **Aislamiento**: una tarea que lee la memoria del núcleo, escribe en la de otra tarea o ejecuta una instrucción privilegiada (`cli`, `hlt`, `out`) es terminada por el núcleo con la causa en el puerto serie, y las demás siguen sin notarlo |
| N2.3 | **Llamadas al sistema** con `syscall`: escribir en la consola, ceder el turno, saber el tiempo y terminar. Un número desconocido o un puntero fuera de la memoria de la tarea devuelve un error, y nunca cuelga ni tumba el núcleo |
| N2.4 | **El núcleo, protegido contra sí mismo**: su código no se puede escribir y sus datos no se pueden ejecutar (W^X con NX), y las pilas tienen página de guarda. Una escritura en el código del núcleo o un desbordamiento de pila es un fallo detectado, nunca una corrupción silenciosa |
| N2.5 | **Salud**: 1000 tareas creadas y terminadas una tras otra, y al final los marcos y el montón libres son los del principio, en 3 arranques seguidos |
| N2.6 | **Medido**: se publica lo que cuesta una llamada al sistema vacía (ciclos), junto a lo que cuesta en Linux en la misma máquina virtual |
