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
| Microkernel en Rust: el núcleo solo gestiona memoria, planificación, interrupciones y comunicación entre procesos | Eso, y la traducción de las llamadas de cada personalidad a esas cuatro cosas. Drivers, sistemas de ficheros y red, fuera, como procesos (la línea exacta, en «Qué entra en el anillo 0», abajo) |
| Unos pocos miles de líneas, para poder verificarlo | Se cuenta en cada hito. **Ninguna dependencia de fuera del repositorio**: todo lo que se ejecuta en el anillo 0 está aquí y se puede leer |
| Capacidades no falsificables; no hay root | Cada tarea solo puede usar lo que su tabla de capacidades le da (hito N3) |
| La capa inmune observa los eventos del núcleo | El motor (`helix-immune`, ya `no_std`) ve las llamadas al sistema directamente, sin eBPF (hito N3) |
| Unificación: lo mejor de Linux, macOS y Windows; sus programas con capas aisladas | **El objetivo del proyecto** (sección siguiente): un núcleo propio que cumple los contratos de los tres con sus programas y usa sus drivers, cada uno aislado. Ninguna capa da más permisos por venir de donde viene |

## La unificación (decidido el 2026-11-02)

Para Marcos, unificar Linux, Windows y macOS es el propósito de Hélix: un antes y un
después. No se descarta por grande: el tamaño es trabajo. Lo que impide fusionar el código
de los tres núcleos tal cual son tres muros de otra clase:

1. **El código de Windows no es público.** El filtrado no se usa nunca: contaminaría el
   proyecto entero. ReactOS, que reimplementa Windows desde los 90, no acepta código de
   quien lo haya visto.
2. **Sus diseños se contradicen.** Linux es monolítico, XNU es Mach con BSD encima y NT
   gira alrededor de su gestor de objetos. Juntar su código daría uno de los tres con trozos
   de los otros pegados, y millones de líneas en el anillo 0 que nadie puede auditar, justo
   lo que el whitepaper quiere dejar atrás.
3. **Las licencias.** GPLv2 (Linux) y APSL 2.0 (XNU) no pueden ir en el mismo binario que
   se distribuya.

Lo que se unifica:

- **Los contratos con los programas.** Para un programa, un núcleo es un contrato: sus
  llamadas al sistema, su formato de ejecutable y sus bibliotecas. Hélix cumple los tres como
  **personalidades**: Linux, traduciendo sus llamadas (como WSL1); Windows, con el formato PE
  y Win32; macOS, con Mach-O (como Darling; dejado el 2026-11-02, abajo). En Windows el
  contrato está en sus bibliotecas (`ntdll`, `kernel32`), no en las llamadas al sistema, cuyos
  números cambian de una versión a otra: por eso esa personalidad empieza como Wine, sobre la
  de Linux. El propio NT nació así: su primera versión (1993) traía personalidades Win32, OS/2
  y POSIX.
- **Sus drivers.** Aquí entran de verdad los millones de líneas. Drivers de Linux a través
  de una capa de traducción (como la LinuxKPI, con la que FreeBSD usa los drivers gráficos
  de Linux) y de Windows (como hacía ndiswrapper con los de red), cada uno como proceso
  aislado fuera del núcleo, bajo la ley y el sistema inmune.
- **Un solo modelo de seguridad.** Ningún programa ni driver recibe más permisos por venir
  de donde viene, y el sistema inmune aprende cada uno, sea del sistema que sea.

Piezas sueltas ya hay: Linux con Wine y Darling ejecuta algunos programas de los tres. Lo
que no existe es un núcleo propio con las tres personalidades nativas, los drivers de los
tres y un solo modelo de seguridad. El último hito (N18) lo demuestra.

### macOS: sus ideas, no sus programas (decidido el 2026-11-02)

Con N10 cumplido, Marcos dejó la compatibilidad con macOS. Para hacer programas de macOS y
comparar su salida hace falta un Mac: el SDK de Apple solo se puede usar en su hardware, y las
salidas de referencia hay que grabarlas en un macOS de verdad. No hay Mac, y Marcos descartó las
otras vías: los runners de macOS de GitHub, en este repositorio privado o en uno público aparte.
Así que, en sus palabras, «si no se puede compatibilizar con mac lo dejamos estar y solo cogemos
lo bueno de su sistema para implementarlo en el nuestro». Antes se investigó cómo sería una
personalidad XNU propia ([`evidence/macos/investigacion.md`](evidence/macos/investigacion.md)): el
contrato del núcleo de macOS es público, y lo que lo impide es el userland de Apple, no el núcleo.

Lo que Hélix toma de macOS:
- **N11, el sistema sellado**: el disco del sistema, sellado y comprobado al leerlo, de solo
  lectura, y que solo ejecuta sus propios programas (abajo).
- **Más adelante**, por decidir: instantáneas del disco y volver a una (APFS y Time Machine, sobre
  la copia en escritura de la mejora 7), servicios que arrancan cuando se les llama y vuelven si
  caen (`launchd`), y perfiles de lo que cada programa puede hacer (el *sandbox* de las apps).

La unificación queda en Linux y Windows: sus programas y sus drivers, sobre un solo núcleo y un
solo modelo de seguridad, con lo mejor de macOS dentro.

## Qué entra en el anillo 0 (decidido el 2026-11-04)

Al contar el núcleo durante N12 salió algo que no estaba escrito: la personalidad Linux vive en el
anillo 0, y es la mitad del núcleo. De unas 12 150 líneas, sin las pruebas de arranque, unas 6 100
son suyas: la traducción de las llamadas (`linux.rs`), los procesos, las señales, las tuberías, los
sockets `AF_UNIX` y `futex`. En un microkernel estricto, esa capa sería un proceso más. Marcos dejó
la decisión a esta sesión, y la personalidad se queda dentro, con esta línea:

- **En el anillo 0**:
  - memoria, planificación, interrupciones y comunicación entre procesos;
  - la traducción de las llamadas de cada personalidad a esas cuatro cosas. Los procesos, los
    hilos, las señales, las tuberías, los sockets locales y `futex` de Linux son planificación y
    comunicación, con la forma de Linux;
  - las páginas de los ficheros que el núcleo guarda (mejora 6), que son memoria;
  - la ley y el sistema inmune, que juzgan cada llamada, como pide el whitepaper.
- **Fuera, siempre**:
  - todo lo que habla con un dispositivo (los drivers);
  - todo formato de disco y la lógica de los ficheros (`fs`);
  - las pilas de red;
  - el servidor de pantalla (el núcleo solo pinta sus barras de arranque, hasta que alguien abre
    `/dev/fb0`);
  - y todo código que no esté escrito en este repositorio. Los drivers ajenos de N16 son procesos
    aislados.

**Por qué**:
- **Sacarla convertiría cada llamada de Linux en un mensaje de ida y vuelta** a otro proceso. En
  la misma máquina emulada, una llamada de Linux cuesta hoy unos 650 ciclos en Hélix y 2087 en
  Linux (N4.6, N8). Un mensaje de ida y vuelta entre dos tareas cuesta unos 90 000 (N3.6). Con eso,
  `getppid` pasaría de costar tres veces menos que en Linux a costar unas 40 veces más. Wine, que
  hace miles de llamadas, lo notaría entero.
- **Lo que el microkernel protege, para la unificación, sigue fuera**: el código ajeno y los
  drivers. Es ahí donde entran los millones de líneas.
- **No es un diseño nuevo.** XNU lleva su capa BSD dentro del núcleo, junto a Mach, y WSL1
  traducía las llamadas de Linux dentro del núcleo de Windows (`lxcore.sys`). NT 4.0 metió la parte
  gráfica de Win32 en el núcleo por lo mismo: el coste de los mensajes.

**Lo que cuesta, dicho**:
- **La personalidad es la mayor superficie del anillo 0.** Todo programa de Linux entra por ella,
  y Wine con él, y un fallo suyo es un fallo del núcleo.
- **Lo que la contiene**:
  - está escrita aquí, en Rust, desde lo publicado y sin código de fuera;
  - la ley y el sistema inmune ven cada llamada;
  - sus líneas se cuentan en cada hito.
- **Hélix es, por tanto, un núcleo híbrido**: microkernel en lo que lleva fuera, y con las
  personalidades dentro.

**Se vuelve a mirar** cuando un mensaje de ida y vuelta cueste del orden de una llamada de Linux en
Linux.

### Cómo se conoce lo cerrado

Linux es abierto, y el núcleo de macOS también: se leen. Lo cerrado es Windows entero y,
en macOS, sus bibliotecas (AppKit, Metal y demás). Para eso, ingeniería inversa, por este
orden:

1. **Lo publicado**: la documentación de Win32 y del formato PE, las cabeceras de los SDK,
   las especificaciones abiertas de Microsoft, y el código abierto de Apple (XNU, dyld,
   partes de libSystem).
2. **Caja negra**: pruebas que se ejecutan en el sistema de verdad y en Hélix, y tienen que
   dar lo mismo, como hace la batería de pruebas de Wine. Es el método de N4 con Linux: la
   misma salida, byte a byte, que en un Linux de verdad.
3. **Desensamblar o descompilar**, solo para la interoperabilidad y solo lo necesario. La
   directiva europea 2009/24/CE (arts. 5.3 y 6; en España, el art. 100 de la Ley de
   Propiedad Intelectual) lo permite a quien usa legítimamente el programa, para que otro
   creado de forma independiente funcione con él, cuando esa información no está publicada.
   Lo aprendido se escribe como especificación, y el código se escribe desde la
   especificación (sala limpia), nunca copiando.

Nunca código filtrado. Antes de publicar el repositorio, esto lo revisa alguien que sepa de
derecho.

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
| N2 | Tareas de usuario aisladas y llamadas al sistema; el núcleo, protegido contra sí mismo | **cumplido** (2026-11-02) |
| N3 | Mensajes con capacidades entre tareas, y el sistema inmune dentro del núcleo | **cumplido** (2026-11-02) |
| N4 | Personalidad Linux: programas estáticos de Linux que no son nuestros, sin modificar, dan la misma salida que en Linux | **cumplido** (2026-11-02) |
| N5 | El disco y los ficheros, fuera del núcleo: el driver virtio y el sistema de ficheros como procesos, y los programas de Linux leen ficheros | **cumplido** (2026-11-02) |
| N6 | Programas de Linux dinámicos, desde el disco: el cargador y la glibc de Ubuntu, sin tocar | **cumplido** (2026-11-02) |
| N7 | Procesos de Linux: `fork`, `execve`, `wait`, tuberías y señales; el `sh` de BusyBox ejecuta tuberías de programas del disco | **cumplido** (2026-11-02) |
| N8 | Hilos y sockets locales de Linux: `clone` de hilos, `futex`, sockets `AF_UNIX` | **cumplido** (2026-11-02) |
| N9 | Lo que Wine pide a Linux: ficheros escribibles, enlaces, carpeta de trabajo, sockets con nombre, `MAP_SHARED`, pila de señales, GS, y W^X con permiso de alternar | **cumplido** (2026-11-02) |
| N10 | Personalidad Windows: programas PE de consola de Windows, sin tocar, sobre Wine y la personalidad Linux | **cumplido** (2026-11-02) |
| N11 | Lo mejor de macOS (1), **el sistema sellado**: el disco del sistema, sellado y comprobado al leerlo, de solo lectura, y solo corren sus programas | **cumplido** (2026-11-03) |
| N12 | Pantalla, teclado y ratón, fuera del núcleo, y un servidor de pantalla propio que habla Wayland: programas de Wayland de Ubuntu, sin tocar, se ven y reciben la entrada como en Linux | — |
| N13 | El escritorio de Hélix sobre el núcleo propio: el `ui/` de hoy y su servidor, en el WebKit y el Python de Ubuntu sin tocar, sobre ese servidor de pantalla, igual que en Linux | — |
| N14 | **Se retira el andamio**: Hélix Live sobre su núcleo, sin Linux debajo: arranca en el escritorio, se instala, se apaga, aprende en su primer arranque, y el escritorio enseña el sistema inmune del núcleo | — |
| N15 | La red: un driver de red fuera del núcleo, y los programas de Linux hablan por ella | **cumplido** (2026-11-10) |
| N16 | Un driver de Linux, sin tocar, como proceso aislado bajo la ley y el sistema inmune (`8139cp.ko` de Ubuntu, con `linuxkpi`) | — |
| N17 | Un driver de Windows, sin tocar, como proceso aislado bajo la ley y el sistema inmune (NetKVM de `virtio-win`, con `ndiskpi`) | — |
| N18 | **La unificación**: un programa de Linux y uno de Windows, sin modificar, a la vez, sobre un driver de Linux y uno de Windows, bajo la misma ley y el mismo sistema inmune, en el sistema sellado, y medidos frente a cada sistema original | — |
| N19 | **Actualizar sin miedo** (el hito J de Hélix Live, en el núcleo propio): dos ranuras del sistema sellado, la versión nueva en la que no está en uso con la aprobación de la persona, y vuelta atrás sola si no arranca bien | — |
| N20 | **Arranque verificado con las claves de la persona** (el hito K de Hélix Live, en el núcleo propio): el firmware solo arranca el cargador que firmó su clave, el cargador solo el núcleo que firmó, el núcleo solo el sistema de su sello, y una actualización solo se escribe si la firmó ella | — |
| N21 | **El rescate** (el hito M de Hélix Live, en el núcleo propio): cada arranque cuenta, un núcleo rechazado deja paso a la otra ranura, y con las dos rotas arranca un rescate desde la memoria, que dice qué pasa en cada una y escribe una versión comprobada desde un disco de actualización | — |

Desde el 2026-11-07, a petición de Marcos, se construye primero y las tandas medidas se pasan
juntas más adelante: drivers, servicios, una API y un servidor MCP, en
[`ampliacion.md`](ampliacion.md), con lo que cada pieza tiene que hacer escrito antes.

El 2026-11-02, antes de empezarlo, el antiguo N2 se partió en dos (N2 y N3): era
demasiado para un solo paso, y cada mitad se puede comprobar sola. Ese mismo día, con N3
cumplido, la hoja de ruta se rehízo con la unificación como objetivo: N4 a N10 sustituyen a
los antiguos N4 a N6. El orden de N5 a N9 puede cambiar; los criterios de cada hito se fijan
antes de empezarlo. Con N4 cumplido, antes de empezar N5, este se partió en dos (N5 y N6), y
los siguientes corrieron un número: la unificación es N11. Con N6 cumplido, antes de empezar
Windows, entraron dos hitos delante: Wine necesita lanzar procesos, hilos, señales y sockets
locales, que la personalidad Linux aún no tiene (N7 y N8). La unificación es N13. Con N8
cumplido, antes de empezar Windows, se trazó Wine en Linux y entró otro hito delante (N9): lo
que Wine pide a Linux y la personalidad aún no tenía. Windows es N10, y la unificación, N14.
Con N10 cumplido, macOS dejó de ser una personalidad (sección de la unificación): N11, que era
«Personalidad macOS: programas Mach-O de consola», es ahora el sistema sellado, la primera idea de
macOS, y N14 ya no lleva un programa de macOS. El 2026-11-03, con N11 cumplido, Marcos pidió el
resto de las ideas de macOS antes de N12, en este orden: las instantáneas del disco, los servicios
que arrancan cuando se les llama y los perfiles de lo que cada programa puede hacer. Van como
mejoras 8, 9 y 10 (en `docs/helixfs.md` la 8), para no correr otra vez los números de los hitos. Las tres
se cumplieron ese mismo día. La mejora 11 (una caché de bloques en `fs`) destapó la 12 (las pilas
del núcleo, a cero), y se cumplieron juntas, también el 2026-11-03. Ese día, antes de empezarlo, N12
(«pantalla, teclado, ratón y red: el escritorio») se partió en tres, como N2 y N5: la pantalla y la
entrada con un servidor de Wayland (N12), el escritorio (N13) y la red (N14). Los dos últimos hitos
corrieron dos números (N15 y N16). Donde una sección anterior dice «la red: N12», es ahora N14.
El 2026-11-04, antes de empezarlo, N13 se partió en dos: el escritorio (N13) y retirar el andamio
(N14), que es mucho más que el escritorio. Los tres últimos corrieron un número: la red es N15, los
drivers ajenos N16 y la unificación N17. Donde una sección anterior dice N14, N15 o N16 para esos,
es ahora N15, N16 y N17. El 2026-12-10, antes de empezarlo, N16 se partió en dos: el driver de
Linux (N16) y el de Windows (N17). La unificación es N18; donde una sección anterior dice N17 para
ella, es ahora N18.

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

**Resultado (2026-11-02): cumplido**, los seis criterios en **3 de 3 arranques**, y N1 se
sigue cumpliendo en los tres. Lo comprueba `bash kernel/run.sh`, y los brutos están en
[`evidence/nucleo-n2/`](evidence/nucleo-n2/).

| # | Resultado |
|---|---|
| N2.1 | ✓ Dos trabajadores en el anillo 3 que nunca ceden, cada uno en su espacio de direcciones (`0x608a000` y `0x609f000`), avanzan los dos |
| N2.2 | ✓ El núcleo para a cada programa en el sitio exacto y con su causa. Leer el núcleo da fallo de página `0x5` (presente, lectura, desde el anillo 3). Escribir donde `owner` guarda su página da `0x6` (no presente, escritura): en su espacio no hay nada ahí. `cli`, `hlt` y `out` dan protección general. Mientras, `owner` y los trabajadores siguen, y la página de `owner` queda intacta |
| N2.3 | ✓ Funcionan escribir, ceder el turno, el tiempo y terminar. Devuelven error, sin colgar el núcleo: una llamada que no existe (`-38`), la memoria del núcleo, memoria de nadie y una dirección que da la vuelta (`-14`), y una longitud por encima del límite (`-22`) |
| N2.4 | ✓ Código del núcleo de solo lectura y ejecutable; datos escribibles y no ejecutables; memoria física no ejecutable. Escribir en el código del núcleo falla y no cambia nada. Ejecutar sus datos falla. El desbordamiento de pila de una tarea se para en su página de guarda, y el de un hilo del núcleo también, con una falta doble en su propia pila: se para ese hilo y los demás siguen |
| N2.5 | ✓ 1000 tareas creadas, ejecutadas y terminadas, cada una con su código de salida. Marcos libres 255 972 → 255 972; montón 16 769 024 → 16 769 024 bytes |
| N2.6 | ✓ Una llamada al sistema vacía cuesta **585-674 ciclos** en Hélix. En Linux 6.8 (el núcleo de Ubuntu que usa Hélix Live), en la misma máquina emulada y medido igual: **1294** una llamada que no existe y **2255** `getppid` |

El núcleo tiene ya **2342 líneas** de Rust, 427 de ellas pruebas de arranque. Los paquetes
de la compilación son 5, todos de este repositorio. Los programas de prueba suman 226
líneas.

**Cómo hay que leer N2.6**:

- **La máquina es emulada (QEMU sin KVM).** El número dice cuántos ciclos del anfitrión
  cuesta la llamada emulada, no lo que costaría en hardware real.
- **Linux paga mitigaciones que Hélix aún no tiene**: contra Spectre v2, retpolines y
  llenado del RSB. Además hace más trabajo por llamada: auditoría, seccomp y puntos de
  traza. Parte de la diferencia es eso.
- **El camino hasta el número**, cada paso medido igual:

  | Paso | Ciclos |
  |---|---|
  | Primera medida: vuelta con `iretq`, con los trabajadores corriendo y hilos ociosos que se quedaban su turno | 7842 |
  | Vuelta con `sysretq` (lo que hace Linux) | 3986 |
  | Medida sin otras tareas en marcha, como en el lado de Linux | 3013 |
  | Los hilos que esperan duermen y no se quedan su turno | 812 |
  | Los 3 arranques del resultado | 585-674 |

  Dos de esos pasos aceleraron el núcleo: `sysretq` y los hilos que duermen, que es una
  función del planificador y no un truco de la prueba. El tercero corrigió la medida.

**Lo que destapó**:

1. **La primera comparación era injusta en contra de Hélix**, sin que se notara. `rdtsc`
   mide el reloj de toda la máquina, y la tarea de medida compartía la CPU con tareas que
   no ceden. El lado de Linux no tenía nada más corriendo.
2. **Un hilo que esperaba con `hlt` se quedaba su turno entero sin hacer nada.** Ahora el
   planificador tiene un estado de dormido (`sched::sleep`), un hilo ocioso y una forma
   de ceder el turno al instante (`int 0x81`, solo para el núcleo).
3. **Volver con `sysretq` tiene una trampa conocida**: con una dirección no canónica,
   falla en el anillo 0 con la pila de la tarea. La vuelta rápida solo se usa si la
   dirección es canónica, y la NMI tiene pila propia para el instante en que la pila de
   la tarea ya está puesta.

**Lo que N2 aún no tiene**: mitigaciones contra Spectre y Meltdown, varios procesadores,
y que una tarea pueda pedir memoria o lanzar otra. Lo siguiente es N3.

## Hito N3 · mensajes con capacidades y el sistema inmune dentro (fijado el 2026-11-02, antes de construirlo)

**Diseño**:

- **Canales.** El núcleo tiene canales de mensajes asíncronos, cada uno con una cola
  acotada.
- **Capacidades.**
  - Cada tarea tiene su tabla de capacidades. Una capacidad es un canal y unos derechos:
    enviar, recibir y ceder.
  - Una tarea solo nombra un canal por el número de un hueco de su propia tabla. No hay
    forma de nombrar un canal que no le han dado.
  - Una capacidad se consigue de dos maneras: creando el canal, o recibiéndola en un
    mensaje de quien la tiene con derecho a cederla. Se cede igual o con menos derechos,
    nunca con más.
- **Llamadas nuevas**: crear canal, enviar (con una capacidad cedida, si se quiere) y
  recibir. Recibir duerme hasta que llega un mensaje.
- **La ley.** Las reglas son las mismas de `helix-policy`: enviar al canal N es «conectar
  al puerto N». Se comprueba antes de que el mensaje entre en la cola, y se audita.
- **El sistema inmune, dentro del núcleo.**
  - Es el mismo motor, `helix-immune`, y ve cada llamada al sistema de cada tarea
    directamente, sin sensor.
  - Para que entre en el anillo 0 sin código de fuera, `serde` y `libm` pasan a ser
    opcionales. En el host siguen encendidos por defecto, así que todo lo medido antes no
    cambia. El núcleo usa un `log2` propio.
  - Una escalada a limitar le quita turnos a la tarea; a aislar, se los quita todos. Solo
    endurece.

En QEMU con OVMF, **en 3 arranques seguidos**:

| # | Criterio |
|---|---|
| N3.1 | **Mensajes**: un cliente y un servidor se pasan 10 000 peticiones y sus respuestas por canales, en orden y sin perder ni duplicar ninguna |
| N3.2 | **Capacidades**: enviar con un hueco vacío, fuera de rango o sin el derecho da error, y no llega nada. Una tarea que recibe una capacidad cedida puede usarla; ceder sin derecho a ceder, o ceder más derechos de los que se tienen, da error |
| N3.3 | **La ley en el núcleo**: con la regla `<programa> cannot connect to port N`, los mensajes de ese programa al canal N se rechazan antes de entrar en la cola y quedan anotados; los de otro programa al mismo canal pasan |
| N3.4 | **El sistema inmune dentro**: el núcleo aprende en el arranque lo propio de un servicio. Con la misma carga, el servicio normal no llega a limitar. Una variante con el mismo nombre que se sale de lo propio llega a aislar y deja de correr, con la explicación en el puerto serie, mientras el resto sigue |
| N3.5 | **Ni una dependencia de fuera en el anillo 0** (N1.6 sigue), y el host saca exactamente lo mismo que antes: los JSON de `eval adfa --half dev` y `eval plaid --half dev`, idénticos byte a byte (el método de la mejora 4) |
| N3.6 | **Medido**: lo que cuesta un mensaje de ida y vuelta entre dos tareas (ciclos), junto a una tubería de ida y vuelta entre dos procesos de Linux en la misma máquina virtual |

**Resultado (2026-11-02): cumplido**, los seis criterios en **3 de 3 arranques**, y N1 y N2
se siguen cumpliendo en los tres. Lo comprueba `bash kernel/run.sh`, y los brutos están en
[`evidence/nucleo-n3/`](evidence/nucleo-n3/).

| # | Resultado |
|---|---|
| N3.1 | ✓ 10 000 peticiones y sus respuestas por dos canales: ninguna fuera de orden, perdida ni repetida |
| N3.2 | ✓ Dan error: un hueco vacío, un hueco fuera de rango, recibir con un permiso solo de enviar, ceder sin derecho a ceder, y ceder más derechos de los que se tienen. La capacidad cedida solo para enviar llega a `taker`, que envía con ella y no puede cederla. En su canal hay un mensaje de `taker` y en los demás nada |
| N3.3 | ✓ Con «lawbreaker cannot connect to port 5», los 5 mensajes de `lawbreaker` se rechazan en el núcleo antes de llegar al canal, y cada bloqueo queda anotado. Los 5 de `lawful` al mismo canal pasan |
| N3.4 | ✓ El núcleo aprende de 12 trazas del servicio y su cliente; umbrales [0,5; 1; 2; 4] bits por llamada. El servicio normal, otra vez con la misma carga, se queda en Normal. Una variante con el mismo nombre que se tuerce sube de registrar a vigilar, limitar y aislar, y se congela. La explicación sale en el puerto serie («strays from self: 7.2 bits of surprise per syscall… Last thing it did: time → nothing → yield…»). El servicio sano de al lado termina bien, en Normal |
| N3.5 | ✓ En el anillo 0 hay 4 paquetes, todos del repositorio: el núcleo, el motor, la ley y lo que comparte con el cargador. En el host, los JSON e informes de ADFA-LD, PLAID y LID-DS (mitades de desarrollo) son idénticos byte a byte antes y después del cambio (`host-identical.txt`, con sus SHA-256) |
| N3.6 | ✓ Un mensaje de ida y vuelta entre dos tareas (petición y respuesta, 4 llamadas al sistema) cuesta **89 811-97 411 ciclos**; con el sistema inmune juzgando cada llamada, **273 818-287 404**. En Linux 6.8, en la misma máquina emulada, una ida y vuelta por tuberías entre dos procesos (8 bytes por sentido, 4 llamadas) cuesta **486 414** |

El núcleo tiene ya **2974 líneas** de Rust, 589 de ellas pruebas de arranque. A eso se
suman el motor inmune y la ley, que son los mismos crates del host.

**Cómo hay que leer N3.6**:

- **La máquina es emulada**: el número no dice cuánto costaría en hardware real.
- **No es lo mismo por dentro.** Una tubería de Linux es un flujo de bytes detrás de
  descriptores de fichero, con todo el sistema de ficheros virtual por medio. Un canal de
  Hélix es una cola de mensajes pequeños, y tiene menos que hacer. Esa sencillez es una
  decisión de diseño del microkernel, pero también parte de la ventaja.
- **Linux sigue pagando mitigaciones contra Spectre** que Hélix aún no tiene.
- **El sistema inmune triplica el coste dentro del núcleo.** La causa: el target del
  núcleo no tiene SSE, y toda la coma flotante del motor (`f64`, el `log2` de cada llamada)
  se emula por software. Pasar la sorpresa a aritmética entera es la mejora evidente.

**Lo que destapó**:

1. **El motor dependía de `serde` y `libm`.** Ahora son opcionales: el núcleo usa un
   `log2` propio, que las pruebas comparan con el de `libm` (diferencia por debajo de
   10⁻¹⁴), y el host da exactamente lo mismo que antes.
2. **La medida de Linux se colgaba por un fallo mío**: el proceso hijo no cerraba su
   extremo de escritura de la tubería, así que nunca veía el final.
3. **Docker Desktop en Windows servía viejo o a medias un binario montado directamente
   desde `target/`** (cargo lo deja como enlace duro). Moría antes de `main`. Copiarlo antes
   de montarlo lo evita.

**Lo que N3 aún no tiene**:

- Los canales no se liberan nunca: hay 64 en total.
- No hay memoria compartida para datos grandes. El whitepaper la pide («copia cero»).
- El sistema inmune aprende en el arranque y pierde lo aprendido al apagar.
- La coma flotante del motor, emulada. Resuelto en la mejora 5 (`docs/fase1.md`): el
  núcleo puntúa en aritmética entera, y el sobrecoste del sistema inmune baja un 55 %.

## Hito N4 · personalidad Linux (fijado el 2026-11-02, antes de construirlo)

El primer paso de la unificación: programas de Linux que no son nuestros, sin tocarlos, se
ejecutan en el núcleo de Hélix y hacen exactamente lo mismo que en Linux.

**Diseño**:

- **Una personalidad por tarea.** El núcleo arranca cada programa como tarea de Hélix o
  como tarea de Linux. Las dos entran por la misma instrucción `syscall`. Para una tarea de
  Linux, el número es el de Linux x86_64, y el núcleo lo atiende con lo suyo.
- **El arranque de un programa de Linux.** El núcleo carga un ELF estático, a dirección
  fija o independiente de la posición (los de Rust con musl lo son). Le prepara la pila que
  espera su biblioteca de C: argumentos, entorno y vector auxiliar.
- **Lo que necesita su biblioteca de C**:
  - memoria (`brk`, `mmap`, `munmap`, `mprotect`);
  - el registro del almacenamiento local de hilo (`arch_prctl`);
  - entrada, salida y error estándar;
  - la hora y salir.

  La pila crece sola hasta 8 MiB, como en Linux.
- **La coma flotante y SSE de cada tarea pasan a ser suyas.** El núcleo las guarda y las
  repone en cada cambio de tarea. El propio núcleo sigue sin usarlas.
- **Sin disco todavía (N5).**
  - Los programas llegan como ficheros de la partición de arranque: `helix-boot` carga los
    de `\HELIX\PROGRAMS` y se los pasa al núcleo. No van dentro del núcleo.
  - Abrir cualquier fichero da `ENOENT`, salvo lo que la ley prohíba, que da `EACCES`.
- **Señales, todavía no.** `rt_sigaction` se acepta, pero no se entrega ninguna señal. Un
  fallo termina la tarea, como a una nativa.
- **Nada de lo cerrado.** Linux es abierto, y la personalidad se escribe desde lo publicado
  (las páginas de manual, el ABI de System V para x86_64) y por caja negra: comparando con
  Linux.

**Los programas**, fijados antes de empezar:

- **BusyBox 1.36.1 de Ubuntu 24.04.** Es el binario `usr/bin/busybox` del paquete
  `busybox-static_1.36.1-6ubuntu3.1_amd64.deb`, tal cual.
  - SHA-256 del paquete:
    `944b2728f53ceb3916cec2c962873c9951e612408099601751db2a0a5d81e0ed`.
  - SHA-256 del binario:
    `dbac288c29ba568459550a2da9e7ae0ded6b1fc728ee9fad3044c44e62d6ac14`.
  - Es estático, con glibc 2.39, a dirección fija. No es nuestro: lo compiló Ubuntu.
- **`linux-check`**, un programa Rust para `x86_64-unknown-linux-musl`: musl, independiente
  de la posición, compilado con la cadena de siempre y sin nada de Hélix.
  - Escribe sus argumentos y `HOME`.
  - Lee la entrada estándar entera y cuenta sus palabras en un `BTreeMap`.
  - Suma 1/k² hasta 100 000 y escribe la suma y √(6·suma).
  - Escribe un seno y una exponencial (la `libm` de musl).
  - Llena un bloque de 4 MiB y escribe su suma de comprobación.
  - Intenta abrir `/etc/hostname` y escribe qué error le da.
  - Sale con código 3.
  - Tiene además modos de prueba, que solo se ejecutan en Hélix: `astray`, `kernel`,
    `cli`, `wx`, `odd` y `bench`.

**Los casos**: programa, argumentos y entrada estándar. Son los mismos en Hélix y en Linux,
con el entorno `HOME=/` y `PATH=/bin`, y `argv[0]` igual al nombre del programa.

| Caso | Programa y argumentos | Entrada estándar |
|---|---|---|
| 1 | `busybox echo hola, Hélix` | — |
| 2 | `busybox printf '%s %d %x %5.2f\n' texto 42 255 3.14159` | — |
| 3 | `busybox seq 1 3 30` | — |
| 4 | `busybox expr 6 '*' 7` | — |
| 5 | `busybox expr 2 + 2 = 5` (escribe 0 y sale con 1) | — |
| 6 | `busybox false` | — |
| 7 | `busybox sha256sum` | `abc` |
| 8 | `busybox sort` | `pera`, `manzana`, `uva`, `higo`, una por línea |
| 9 | `busybox wc` | `uno dos tres` y `cuatro`, una por línea |
| 10 | `busybox tr a-z A-Z` | `helix` y salto de línea |
| 11 | `busybox sed s/o/0/g` | `foo boo` y salto de línea |
| 12 | `busybox awk 'BEGIN { print 2^10, sqrt(2), 1/3 }'` | — |
| 13 | `busybox factor 1234567890` | — |
| 14 | `busybox basename /usr/lib/helix/start.sh .sh` | — |
| 15 | `busybox nada` (no existe: error y código 127) | — |
| 16 | `busybox cat` | 200 líneas, de `línea 1` a `línea 200` |
| 17 | `linux-check uno dos` | `a b a c b a` y salto de línea |

En QEMU con OVMF, **en 3 arranques seguidos**, y N1, N2 y N3 se siguen cumpliendo:

| # | Criterio |
|---|---|
| N4.1 | **Un programa que no es nuestro.** En los casos 1 a 16, BusyBox (el binario de Ubuntu, con su SHA-256) da en Hélix la misma salida estándar, el mismo error estándar y el mismo código de salida, byte a byte, que en Linux 6.8 en la misma máquina emulada |
| N4.2 | **Las dos bibliotecas de C de Linux.** En el caso 17, `linux-check` (musl) da en Hélix lo mismo, byte a byte, que en Linux, con el mismo fichero |
| N4.3 | **Lo que falta, dicho.** Una llamada de Linux que Hélix no tiene devuelve `-ENOSYS` y queda anotada con su nombre la primera vez que cada programa la pide. Nunca cuelga ni tumba el núcleo (`linux-check odd` pide todos los números de 335 a 511 y uno absurdo). Se publican las llamadas implementadas y las que se pidieron y faltan |
| N4.4 | **Ningún permiso de más por venir de Linux.** (a) Una tarea de Linux que lee la memoria del núcleo (`kernel`) o ejecuta una instrucción privilegiada (`cli`) se para con su causa, y las demás siguen. (b) W^X: pedir memoria escribible y ejecutable a la vez se rechaza con `EACCES`, por `mmap` y por `mprotect` (`wx`); escribible y luego ejecutable, por separado, sí. (c) La ley: con `busybox cannot read /etc/shadow`, `busybox cat /etc/shadow` recibe «Permission denied» y el bloqueo queda anotado; `busybox cat /etc/hostname` recibe «No such file or directory». (d) El sistema inmune aprende BusyBox con los casos 1 a 16, tres veces. Con la misma carga no llega a limitar. Una variante con el mismo nombre que se sale de lo propio (`linux-check astray`, arrancado como `busybox`) llega a aislar y se congela, con la explicación, mientras una tarea nativa de al lado sigue |
| N4.5 | **Salud.** (a) La coma flotante de cada tarea es suya: dos tareas con patrones distintos en los 16 registros XMM se ceden el turno 10 000 veces cada una y nunca ven los de la otra. (b) 1000 ejecuciones seguidas de `busybox true` dejan los marcos y el montón libres como al principio |
| N4.6 | **Medido**, en la misma máquina emulada: una llamada de Linux (`getppid`, con `linux-check bench`, el mismo fichero en los dos) en Hélix y en Linux. Y lo que cuesta arrancar y terminar un programa (`busybox true`, media de 100): en Hélix, cargarlo, ejecutarlo y recogerlo; en Linux, `fork`, `execve` y `wait4` |

N1.6 sigue: en el anillo 0 no entra código de fuera. BusyBox y `linux-check` se ejecutan en
el anillo 3 y llegan como ficheros.

**Cómo se comprueba.** `bash kernel/run.sh` hace todo esto:

1. Baja el paquete de Ubuntu y comprueba sus dos SHA-256.
2. Arranca Hélix tres veces.
3. Ejecuta los mismos casos en Linux 6.8, en la misma máquina emulada.
4. Compara las líneas de cada caso: en Linux y en cada arranque de Hélix tienen que ser
   idénticas.

Cada caso se escribe en una línea con su código de salida, su salida y su error. Los bytes
que no son ASCII imprimible van como `\xNN`, igual en los dos lados.

**Resultado (2026-11-02): cumplido**, los seis criterios en **3 de 3 arranques**, y N1, N2 y
N3 se siguen cumpliendo en los tres. Lo comprueba `bash kernel/run.sh`; los brutos están en
[`evidence/nucleo-n4/`](evidence/nucleo-n4/), con las 17 líneas de Linux en
`cases-linux.txt`, idénticas byte a byte a las de cada arranque de Hélix.

| # | Resultado |
|---|---|
| N4.1 | ✓ Los 16 casos de BusyBox dan en Hélix la misma salida, el mismo error y el mismo código que en Linux 6.8, en los 3 arranques. Hay de todo: texto en UTF-8, `printf` con coma flotante, SHA-256, ordenar, expresiones regulares (`sed`), factorizar, un programa que no existe (código 127) y 200 líneas por `cat` |
| N4.2 | ✓ El caso 17, `linux-check` con musl, es idéntico también: argumentos, entorno, entrada estándar, `BTreeMap`, coma flotante, el bloque de 4 MiB y «`/etc/hostname`: NotFound» |
| N4.3 | ✓ Los números de 335 a 511 y uno absurdo devuelven `ENOSYS`, y el programa termina bien. Hay **52 llamadas implementadas** (la lista sale en el puerto serie). BusyBox pidió 5 que faltan (`sendfile`, `setuid`, `setgid`, `prctl` y `rseq`) y aun así dio lo mismo que en Linux. `linux-check astray` pidió a propósito `socket`, `kill` y `ptrace` |
| N4.4 | ✓ (a) Leer la memoria del núcleo da fallo de página `0x5` en una dirección del núcleo, y `cli`, protección general; un par nativo de al lado termina bien. (b) W^X: `mmap` y `mprotect` escribible y ejecutable a la vez dan `EACCES`; escribible y luego ejecutable, sí, y el código escrito se ejecuta. (c) Con «busybox cannot read /etc/shadow», BusyBox dice él mismo «cat: can't open '/etc/shadow': Permission denied», y el bloqueo queda anotado; con `/etc/hostname`, «No such file or directory». (d) El sistema inmune aprende de 48 trazas de BusyBox. Con la misma carga llega como mucho a registrar, y los resultados no cambian. `linux-check astray`, arrancado como `busybox`, sube a limitar y a aislar, y se congela: «strays from self: 6.6 bits of surprise per syscall … Last thing it did: kill → getppid → open → stat → getuid → socket → ptrace…». El par nativo de al lado termina bien |
| N4.5 | ✓ Las dos tareas con patrones distintos en los 16 registros XMM se ceden el turno 10 000 veces cada una y no los ven cambiados ninguna vez. 1000 ejecuciones de `busybox true` terminan con 0. Marcos libres 255 140 → 255 140, montón 16 747 696 → 16 747 696 bytes |
| N4.6 | ✓ En la misma máquina emulada y con el mismo fichero, `getppid` cuesta **722-749 ciclos en Hélix y 2087 en Linux**. Arrancar y terminar `busybox true` cuesta **2,56-2,67 millones de ciclos en Hélix** (cargarlo, ejecutarlo y recogerlo) y **16,6 millones en Linux** (`fork`, `execve` y `wait4`) |

El núcleo tiene ya **4670 líneas** de Rust, 841 de ellas pruebas de arranque, y el cargador
475. En el anillo 0 siguen solo los 4 paquetes del repositorio. BusyBox y `linux-check` se
ejecutan en el anillo 3 y llegan como ficheros.

**Cómo hay que leer N4.6**:

- **La máquina es emulada**, como en N2 y N3: el número no dice cuánto costaría en hardware
  real.
- **Arrancar un programa en Hélix es más barato porque hace menos.**
  - Hélix no copia lo que el programa solo lee: sus páginas de código y de datos de solo
    lectura son las del fichero, compartidas entre todas las tareas que lo ejecutan. Solo
    copia lo que el programa puede escribir.
  - Linux, en cambio, duplica el proceso que lanza (`fork`), lee el fichero por el sistema
    de ficheros y va trayendo cada página la primera vez que se toca.
  - Esa es la ventaja de diseño. Pero Hélix tampoco tiene todavía sistema de ficheros,
    procesos padre e hijo ni señales, que Linux sí paga.
- **El caso 12 no prueba lo que se quería.** El BusyBox de Ubuntu está compilado sin
  matemáticas en `awk`, y en los dos sistemas responde «Math support is not compiled in»
  con código 1. La comparación sigue siendo válida, pero ese caso no ejercita la coma
  flotante de `awk`. La coma flotante sí la ejercitan `printf` (caso 2) y `linux-check`.
- **El motor juzgó con su perfil general.** Las 48 trazas no le bastaron para un modelo
  propio de BusyBox («not enough experience with this program»). Aun así separó la carga
  normal de la variante.

**Lo que destapó**:

1. **Dos fallos míos en `open` y `openat`**: tomaban los argumentos en otro orden, y leían
   la ruta del registro de las opciones.
   - El primer arranque lo enseñó: el caso 17 decía «Uncategorized» en vez de «NotFound».
   - Por lo mismo, la ley no llegó a ver `/etc/shadow`.
2. **El primer arranque se colgó hasta el límite de QEMU.** El motor inmune de N3 seguía
   vigilando las tareas nativas, y congeló, con razón, a las dos tareas de prueba de la
   coma flotante, que solo ceden el turno. `sched::wait` esperaba para siempre a una tarea
   congelada. Ahora el motor de las tareas de Hélix se para al terminar N3. Por eso el par
   nativo de N4.4 ya no lo juzga nadie, y que llegue a Normal no prueba nada del sistema
   inmune: solo que sigue corriendo.
3. **Una regresión en las medidas de N2 y N3, que se encontró y se arregló antes de dar
   N4 por bueno.** La primera versión que pasaba los tres arranques tenía estas cifras:

   | Medida | Antes (N2 y N3) | Primera versión de N4 |
   |---|---|---|
   | Llamada al sistema vacía | 585-674 ciclos | 1051-1076 |
   | Ida y vuelta de un mensaje | 89 811-97 411 ciclos | 117 718-119 568 |

   Ese mismo día, el commit de N3, arrancado otra vez en la misma máquina, daba 708 y
   87 268. Las causas, medidas con variantes del núcleo:

   - **Guardar y reponer la coma flotante en cada cambio de tarea** costaba unos 19 000
     ciclos por ida y vuelta, y escribir el registro FS unos 5000.
     - Ahora cada tarea empieza con CR0.TS puesto, y su primera instrucción de coma
       flotante o SSE avisa al núcleo (#NM). Solo desde entonces se le guardan y reponen
       los registros.
     - Una tarea que no los ha usado nunca corre con los registros limpios, nunca con los
       de otra, ni siquiera con unos que todavía no puede leer. Eso evita la fuga LazyFP
       (CVE-2018-3665).
     - FS solo se escribe cuando cambia.
   - **El resto venía de cómo el compilador había partido el camino caliente.**
     - La memoria física no influía: desplazarla 0, 1, 3 y 16 marcos dio 835-862 ciclos.
     - Lo que influía era que unas funciones mínimas del planificador quedaran como
       llamadas aparte. Bajo emulación, cada llamada y cada retorno cuesta una búsqueda en
       la caché de traducción.
     - Ahora esas funciones van siempre en línea, y el camino de interrupciones y
       llamadas va junto en una sección propia (`.text.hot`).

   Con todo ello, la versión final da **573-588 ciclos** por llamada vacía y **82 234-83 426**
   por ida y vuelta (276 597-278 754 con el sistema inmune). Es menos que en N2 y N3.

**Lo que N4 aún no tiene**:

- Sistema de ficheros: abrir cualquier fichero da `ENOENT` (N5).
- Programas dinámicos, que necesitan un cargador `ld.so` (N5).
- Que un programa de Linux lance otro: no hay `fork`, `execve` ni `clone`, así que tampoco
  hilos.
- Señales y tuberías entre programas de Linux.
- Un reloj de verdad: la hora empieza en 1970 al arrancar.
- `getrandom` usa RDRAND si la CPU lo tiene. Si no, una mezcla del contador de ciclos, que
  no es buena aleatoriedad.

## Hito N5 · el disco y los ficheros, fuera del núcleo (fijado el 2026-11-02, antes de construirlo)

El 2026-11-02, antes de empezarlo, el N5 del plan se partió en dos, como el antiguo N2:
- **N5**: el driver del disco y el sistema de ficheros, como procesos.
- **N6**: los programas dinámicos de Linux, que necesitan esos ficheros.

Los hitos siguientes corren un número, y la demostración de la unificación pasa a ser N11.

**Cambiado el mismo día, antes de construir nada: el formato del disco es propio.** La
primera versión de estos criterios usaba ext2, el formato de Linux. Marcos decidió que el
núcleo y el sistema entero sean totalmente propios en la fase final. El disco de Hélix usa
ahora **helixfs**, un formato diseñado aquí. Leer los formatos de los demás (ext4, NTFS,
APFS) es compatibilidad, para hitos posteriores. Como Linux no puede leer helixfs, recibe
los mismos ficheros por su lado para comparar. Por eso cambian dos casos y la medida:
- `ls -la` y `find` dependían de cómo guarda Linux los ficheros en memoria (los tamaños de
  las carpetas y el orden de las entradas), no de los ficheros;
- la velocidad se compara driver contra driver, sobre el mismo disco en crudo.

**Diseño**:

- **El driver es un programa.** El disco es el virtio-blk de QEMU. Su driver, `virtio-blk`,
  es una tarea de Hélix en el anillo 3. El núcleo no tiene código de disco: solo enumera
  PCI y le da al driver, por capacidades, dos cosas:
  - los registros de su dispositivo, mapeados en su espacio;
  - unas páginas para DMA, cuyas direcciones físicas conoce.

  El driver no espera interrupciones: sondea su cola.
- **Memoria compartida por capacidades** (la «copia cero» del whitepaper). Una tarea puede
  ceder páginas suyas a otra, por un mensaje, con los mismos permisos o menos. Así viajan
  los bloques del driver al servidor de ficheros sin pasar por mensajes de 64 bytes.
- **helixfs**, versión 0, solo lectura:
  - bloques de 4 KiB;
  - un superbloque con su firma y su versión;
  - una tabla de inodos (tipo, permisos, dueño, enlaces, tamaño, fecha, dónde están sus
    bloques);
  - carpetas como listas de entradas ordenadas por nombre.

  Cada inodo guarda el SHA-256 de su contenido, así que el servidor puede comprobar lo que
  lee. El formato se describe en `docs/helixfs.md`. La imagen la hace una herramienta
  propia, `kernel/helixfs.py`, a partir de un árbol fijo con dueño, permisos y fecha fijos:
  - el `os-release` de Ubuntu 24.04;
  - un fichero de 8 MiB de bytes pseudoaleatorios de semilla fija;
  - carpetas anidadas;
  - un nombre en UTF-8.
- **El sistema de ficheros es otro programa.** `fs`, en el anillo 3, lee helixfs pidiendo
  bloques al driver.
- **La personalidad Linux le pide los ficheros a `fs`.**
  - Las rutas bajo `/disk` son las del disco.
  - Para `openat`, `read`, `pread64`, `lseek`, `fstat`, `newfstatat`, `getdents64` y
    `close`, el núcleo le pasa la petición a `fs` por un canal, y la tarea de Linux espera
    la respuesta.
  - La ley se sigue mirando antes, en el núcleo.
- **Linux, como vara de medir.** No lee helixfs. Recibe el mismo árbol en su sistema de
  ficheros de arranque, en `/disk`, con el mismo dueño, permisos y fechas. Para medir el
  disco, lee el mismo virtio-blk en crudo (`/dev/vda`, sin caché).
- Los programas siguen llegando como ficheros de arranque (BusyBox y `linux-check`).
  Cargarlos del disco es de N6.

**Los casos**, fijados ahora, los mismos en Hélix y en Linux (BusyBox de N4, con su
SHA-256):

| Caso | Programa y argumentos |
|---|---|
| 1 | `busybox cat /disk/etc/os-release` |
| 2 | `busybox wc -c /disk/data/random.bin` |
| 3 | `busybox sha256sum /disk/data/random.bin` |
| 4 | `busybox head -n 3 /disk/etc/os-release` |
| 5 | `busybox ls -R /disk/dir` (solo nombres, ordenados) |
| 6 | `busybox stat -c '%n %s %a %u %g %h %F' /disk/dir/a.txt /disk/dir/sub/señal.txt` |
| 7 | `busybox cat /disk/dir/sub/señal.txt` |
| 8 | `busybox cat /disk/no/such/file` (error y código 1) |
| 9 | `busybox grep -c ID /disk/etc/os-release` |
| 10 | `busybox wc -l /disk/etc/os-release /disk/dir/a.txt` |

En QEMU con OVMF, **en 3 arranques seguidos**, y N1 a N4 se siguen cumpliendo:

| # | Criterio |
|---|---|
| N5.1 | **El driver, fuera.** El núcleo no tiene código de disco. El driver, en el anillo 3, lee la imagen entera, y su SHA-256 es el que calcula el host. Tocar memoria que no es suya ni de su dispositivo lo para con su causa, y el núcleo sigue |
| N5.2 | **Los ficheros, fuera, y en formato propio.** `fs`, en el anillo 3, lee cada fichero del árbol desde helixfs. Lo que lee coincide con el SHA-256 que guarda su inodo y con el que calcula el host |
| N5.3 | **Programas de Linux con ficheros.** En los 10 casos, BusyBox da en Hélix la misma salida, el mismo error y el mismo código, byte a byte, que en Linux 6.8 con el mismo árbol |
| N5.4 | **Memoria compartida por capacidades.** Una tarea solo puede ceder páginas suyas, y quien las recibe no tiene más permisos que los cedidos: escribir en una página cedida solo para leer la para, y ceder lo que no es suyo da error |
| N5.5 | **Salud y fallos.** 1000 aperturas, lecturas y cierres seguidos dejan los marcos y el montón libres como al principio. Si el driver se para a mitad de una lectura, el núcleo sigue, lo vuelve a arrancar, y los programas acaban con la misma salida |
| N5.6 | **Medido**, en la misma máquina emulada: leer 8 MiB del disco en crudo, el driver de Hélix contra el de Linux (`/dev/vda`, sin caché); y `busybox sha256sum` del fichero de 8 MiB, en Hélix desde su disco y en Linux desde memoria (se dice) |

N1.6 sigue: en el anillo 0 no entra código de fuera ni código de disco o de ficheros. Ni
helixfs ni su herramienta usan nada de Linux.

**Lo que N5 no cubre, y se dice**: sin IOMMU, un driver con DMA puede escribir en cualquier
memoria física por medio del dispositivo. Su aislamiento es el del procesador, no el del
bus. El IOMMU de QEMU (intel-iommu) queda para un hito posterior.

**Cómo se construyó**:

- **En el núcleo** no hay código de disco ni de ficheros: nada de virtio, de sectores ni de
  helixfs.
  - `pci.rs` enumera el bus, mide las BAR de cada dispositivo y las mapea, sin caché, en el
    espacio del driver. También le da páginas para DMA y le dice sus direcciones físicas.
    Todo es lo que define el estándar PCI.
  - El dispositivo llega al driver como una capacidad más (`ipc::DEVICE`), que no se puede
    ceder.
  - `storage.rs` arranca el driver y `fs`, y un guardián que vuelve a arrancar el driver si
    termina. Además pasa a `fs` las llamadas de ficheros de las tareas de Linux.
- **La memoria compartida** es una llamada nueva, `share`: un mensaje que lleva páginas
  propias de quien lo manda.
  - Quien lo recibe las encuentra mapeadas en un sitio nuevo de su mitad. Las tiene de solo
    lectura salvo que se cedieran para escribir, nunca ejecutables y marcadas como recibidas:
    no puede cederlas a otro.
  - Un marco con varios dueños se cuenta (`memory::hold`, `let_go`), y lo libera el último.
- **El driver**, `virtio-blk`, sigue la especificación virtio 1.0 de OASIS.
  - Lee del espacio de configuración dónde está cada estructura. Resetea el dispositivo y
    solo acepta `VIRTIO_F_VERSION_1`.
  - Monta una cola de 64 descriptores en una página de DMA. Lee hasta 128 KiB por petición en
    su ventana, 32 páginas que cede a `fs` para leer, y sondea la cola cediendo el turno.
- **El servidor**, `fs`, lee el superbloque y la tabla de inodos, y comprueba la tabla con el
  SHA-256 del superbloque.
  - Lleva sus propios manejadores, con la posición de cada fichero y de cada carpeta.
  - Sus errores son los números de POSIX.
  - No sabe nada de Linux: el núcleo traduce sus atributos a `struct stat`, y sus entradas
    ya tienen la forma de `linux_dirent64`, la de los directorios de Unix.
- **Una tarea de Linux que pide un fichero espera** (`sched::wait_for_answer`).
  - Cuando llega la respuesta, repite la misma llamada y la encuentra en su ranura de
    transferencia: cuatro ranuras de 17 páginas del núcleo, mapeadas en `fs`.
  - Al terminar la tarea, `fs` cierra todo lo que tenía abierto.
  - Las rutas se resuelven en el núcleo, `.` y `..` incluidos, antes de mirar la ley.
- **El SHA-256 del driver y de `fs`** está escrito aquí (`helix-user/src/sha256.rs`). En el
  anillo 3 tampoco entra nada de fuera.

**Resultado (2026-11-02): cumplido**, los seis criterios en **3 de 3 arranques**, y N1 a
N4 se siguen cumpliendo en los tres. Lo comprueba `bash kernel/run.sh`. Los brutos están en
[`evidence/nucleo-n5/`](evidence/nucleo-n5/): las 10 líneas de Linux en `disk-linux.txt`,
idénticas byte a byte a las de cada arranque de Hélix, y lo que dice el host del disco en
`disk.manifest` y `disk.sha256`.

| # | Resultado |
|---|---|
| N5.1 | ✓ El núcleo enumera PCI y da al driver el virtio-blk moderno (`1af4:1042`) por una capacidad. Le mapea sus registros, una BAR de 16 KiB que OVMF pone en `0xc000000000`, por encima de 4 GiB, y le da 34 páginas para DMA. **El driver, en el anillo 3, lee la imagen entera**, 8 429 568 bytes: su SHA-256 es `8181e23d…7a93`, el mismo que calcula el host. Un `virtio-blk` que lee el byte de después de sus registros (`0x5004004000`) se para ahí con fallo de página, y el núcleo sigue |
| N5.2 | ✓ Al montar el disco, `fs` comprueba la tabla de inodos contra el SHA-256 del superbloque. En la verificación lee los 9 inodos, 4 ficheros y 5 carpetas, y todos coinciden con el SHA-256 que guarda su inodo. Los 4 ficheros coinciden además con el que calcula el host con `sha256sum` |
| N5.3 | ✓ **Los 10 casos dan en Hélix la misma salida, el mismo error y el mismo código que en Linux 6.8, byte a byte, en los 3 arranques.** Entre ellos: `ls -R` con un nombre en UTF-8, `stat` con dueño, permisos y enlaces, `sha256sum` de los 8 MiB y «No such file or directory» con código 1. Con «busybox cannot read /disk/etc/os-release», la ley responde en el núcleo antes de llegar a `fs`, y BusyBox dice «Permission denied» |
| N5.4 | ✓ A `lender` se le rechaza ceder memoria de nadie, memoria del núcleo, su código para escribir y cero páginas. Después cede una página para leer y otra para escribir. `borrower` lee la primera y escribe la segunda, y `lender` ve lo escrito. A `borrower` se le rechaza ceder la página recibida, y al escribir en la de solo lectura se para (fallo de página `0x7`, en `0x400000000000`). Los marcos libres quedan como estaban |
| N5.5 | ✓ `linux-check files` abre, lee y cierra `/disk/etc/os-release` 1000 veces, y las 1000 dan los mismos 400 bytes. Los marcos y el montón quedan como al principio. El driver, parado a mitad de su 20.ª lectura con el dispositivo ya avisado (fallo de página `0x4`), lo vuelve a arrancar el guardián del núcleo. `fs` toma la ventana nueva y repite la petición, y `sha256sum` de los 8 MiB da lo mismo que antes. Los marcos libres, iguales antes y después |
| N5.6 | ✓ Leer 8 MiB del disco en crudo, en lecturas de 128 KiB: **142-148 millones de ciclos el driver de Hélix en el anillo 3, y 244 millones el de Linux** (`/dev/vda` con `O_DIRECT`). `busybox sha256sum` del fichero de 8 MiB: 685-700 millones de ciclos en Hélix, desde su disco, y 441 millones en Linux, desde memoria |

El núcleo tiene ya **6308 líneas** de Rust, 1125 de ellas pruebas de arranque (4670 en N4). En el
anillo 3 están el driver (350 líneas) y `fs` (512), y los protocolos que comparten con el
núcleo ocupan 318. En el anillo 0 siguen solo los 4 paquetes del repositorio.

**Cómo hay que leer N5.6**:

- **La máquina es emulada**, como en N2 a N4. QEMU hace la lectura de verdad en un hilo
  suyo, igual para los dos.
- **El driver de Hélix lee más deprisa porque hace menos.** Sondea su cola sin
  interrupciones, una petición cada vez. Linux pasa por su capa de bloques y por una
  interrupción en cada petición, que bajo emulación cuesta.
- **`sha256sum` no compara lo mismo, y se dice.** En Hélix, cada lectura de BusyBox hace el
  viaje completo: núcleo, `fs`, driver y dispositivo, y vuelta. `fs` aún no tiene caché, así
  que cada lectura va al disco. En Linux el fichero está en memoria, en el initramfs. La
  diferencia es lo que cuesta ese viaje.

**Lo que destapó**:

1. **Una regresión en N2.6, N3.6 y N4.6, por capas, encontrada y arreglada antes de dar N5
   por bueno.** Para comparar, el núcleo de `main` se arrancó el mismo día en la misma
   máquina, siete veces: 583-716 ciclos la llamada vacía, 82 179-89 491 la ida y vuelta de un
   mensaje, y 727-745 `getppid` desde Linux (los brutos, en `baseline-main.txt`). En un solo
   arranque, esta máquina varía hasta un 20 %; por eso se compara con varios.
   - **Primera capa: el compilador.** La primera versión que pasaba daba 93 547 ciclos por ida
     y vuelta. Había sacado de línea `ipc::peek` (y con ella `without_interrupts`) y la nueva
     `deliver`, y había metido en `dispatch` las llamadas nuevas, que son frías. `dispatch`
     pasó de 2722 a 5977 bytes. Ahora `peek`, `deliver` y `without_interrupts` van siempre en
     línea, y las llamadas nuevas y el reparto de páginas recibidas siempre fuera
     (`#[inline(never)]`). `dispatch` vuelve a 2960 bytes.
   - **Segunda capa: dónde cae `trap_common`.** Con `dispatch` más corto, `trap_common` (130
     bytes, el camino de toda interrupción y toda llamada) quedó a caballo entre dos páginas.
     Bajo emulación, QEMU no encadena directamente un bloque con otro de otra página. La
     llamada vacía subió a 715-751 ciclos en una pasada de 3 arranques. Ahora `trap_common`
     se alinea a 256 bytes, y así no puede cruzar nunca una página.
   - **Tercera capa, que no era: el tamaño de `linux::dispatch`.** Con las llamadas de
     ficheros en línea había crecido de 2127 a 3471 bytes, y `getppid` daba 967-1049 ciclos.
     Ahora entran todas por una sola función fuera de línea (`files`), y `linux::dispatch`
     ocupa 1857 bytes, menos que en N4. Pero `getppid` siguió en 950-974.
   - **Cuarta capa, la que era: los datos.** Las tablas nuevas (`GRANT_TABLE`, `DISK`)
     separaron los estáticos que toca toda llamada (`SCHED`, `MODES`, las pilas de las
     llamadas), que quedaron en tres páginas. En `main`, los dos primeros compartían página.
     Ahora van todos juntos en `.data.hot`, al principio de `.data` y en una sola página, como
     el código caliente en `.text.hot`. `storage::listens`, que mira cada `send`, lee un número
     en esa página y no la estructura del disco entera.
   - **Con todo**, la pasada final da 592-609 ciclos la llamada vacía, 85 425-87 674 la ida y
     vuelta (171 911-177 177 con el sistema inmune) y 725-759 `getppid`: lo mismo que `main`
     ese día. La vida de `busybox true` (2,52-2,62 millones) no cambió en ningún momento.
2. **Un fallo de mi prueba, no del núcleo.** En el primer arranque, N5.5 dio 80 bytes de
   montón de menos. Eran la línea que escribe `linux-check`, todavía viva en la prueba al
   medir. Ahora se copia a la pila antes de medir.
3. **La BAR del disco está por encima de 4 GiB.** Queda fuera del mapa directo de la memoria
   física del núcleo. El driver la recibe mapeada en su espacio, que es lo que pide el
   diseño, y el núcleo no la toca nunca.

**Lo que N5 aún no tiene**:

- **Escritura.** helixfs 0 es de solo lectura, y abrir para escribir en `/disk` da `EROFS`.
- **Caché de bloques en `fs`.** Cada lectura va al disco.
- **Interrupciones en el driver**, y más de una petición a la vez.
- **IOMMU.** El dispositivo puede escribir en cualquier memoria (arriba).
- **Volver a arrancar `fs`.** El guardián solo vigila al driver.
- **Algunas llamadas.** `mmap` de un fichero da `ENODEV`, y no hay `sendfile`: BusyBox lo pide
  y, con `ENOSYS`, lee como siempre.
- **Rutas con `..` que pasan por carpetas que no existen.** `..` se resuelve sobre el texto,
  y en Linux esas rutas fallan.
- **Cargar programas del disco y programas dinámicos.** Es N6.

## Hito N6 · programas de Linux dinámicos, desde el disco (fijado el 2026-11-02, antes de construirlo)

Casi ningún programa de Linux es estático. Se enlazan con la glibc al arrancar, y lo hace el
cargador de la propia glibc, `ld-linux-x86-64.so.2`: un programa de Linux más, que el núcleo
no escribe. En N6, el núcleo arranca programas dinámicos de Ubuntu que están en su disco, con
el cargador y la glibc de Ubuntu sin tocar, y dan lo mismo que en Linux.

**Cambia antes de construir: el disco es la raíz.**
- En N5, el disco aparecía en `/disk`. El cargador busca la glibc por rutas absolutas
  (`/lib64`, `/lib/x86_64-linux-gnu`), así que desde N6 la raíz de las tareas de Linux es el
  disco.
- El árbol de N5 pasa a `/disk` dentro de la imagen. Sus casos y sus rutas no cambian.
- Antes de que arranque el disco (N1 a N4), abrir cualquier cosa sigue dando `ENOENT`.

**Diseño**:

- **Programas desde el disco.** El núcleo arranca un programa de Linux por su ruta en el
  disco: le pide el fichero a `fs` y lo carga como en N4. Hace falta el permiso de ejecución
  del dueño. Ningún programa de N6 viaja en la partición de arranque. Los arranca el núcleo,
  porque aún no hay `execve`.
- **El cargador de la glibc, sin tocar.** Si el programa pide intérprete (`PT_INTERP`), el
  núcleo carga también ese fichero del disco, en otra dirección, y empieza por él.
  - Le da el vector auxiliar que espera: dónde está el programa (`AT_PHDR`, `AT_ENTRY`) y
    dónde está él (`AT_BASE`).
  - El cargador hace el resto solo: abre la glibc, la lee, la mapea y la enlaza.
- **`mmap` de ficheros.** Es lo nuevo que pide el cargador.
  - **Una copia privada** (`MAP_PRIVATE`). El núcleo reserva páginas nuevas y se las presta
    a `fs`, con la memoria compartida por capacidades de N5. `fs` escribe en ellas los bytes
    del fichero, de una vez. Después del final del fichero, ceros.
  - **El disco es de solo lectura.** `MAP_SHARED` con escritura da `EACCES`. `MAP_SHARED` de
    solo lectura es una copia más, porque nada puede cambiar el fichero.
  - **W^X sigue**: nunca escribible y ejecutable a la vez.
  - **Sin caché todavía**: cada `mmap` lee del disco.
- **Los ficheros**, de dos paquetes de Ubuntu 24.04, con sus SHA-256 fijados:
  - `libc6_2.39-0ubuntu8.9_amd64.deb`
    (`ff5557d99b51f761c4b7c92368b9cc45565eda17df9bf9eb4b134d09825008be`):
    - `ld-linux-x86-64.so.2`
      (`c20a2dc8917c755f02b94049356320fe1f62ac7d9f8994731f807d9df39302da`), en
      `/lib64/ld-linux-x86-64.so.2`. En Ubuntu esa ruta es un enlace; helixfs no tiene
      enlaces, así que es el mismo fichero.
    - `libc.so.6` (`3a15d66867d83762c7f2f1e37359cb8f6c5743edb369c65285cb0b1c4f7498bf`), en
      `/lib/x86_64-linux-gnu/libc.so.6`.
  - `coreutils_9.4-3ubuntu6.3_amd64.deb`
    (`e1e9a17892be0cc83b7cea747edf331ffeb6d6c010b4db296e60d888e8e9274c`): `cat`, `echo`,
    `wc`, `head`, `seq`, `tr`, `basename` y `true`, en `/usr/bin`. Son los suyos que solo
    necesitan la glibc. Sus SHA-256 los comprueba `kernel/run.sh`.
  - Sin `/etc/ld.so.cache`: el cargador busca la glibc en sus directorios de siempre.
  - Los ficheros, con permisos `0755`, y el resto como en N5: dueño 1000 y la misma fecha.
- **Linux, como vara de medir**, recibe el mismo árbol en su initramfs, en la raíz.

**Los casos**, fijados ahora, los mismos en Hélix y en Linux. Cada programa se arranca desde
`/usr/bin`, con `argv[0]` igual a su nombre y el entorno de N4.

| Caso | Programa y argumentos | Entrada estándar |
|---|---|---|
| 1 | `echo hola, Hélix` | — |
| 2 | `cat /disk/etc/os-release` | — |
| 3 | `cat /disk/dir/a.txt /disk/dir/sub/señal.txt` | — |
| 4 | `cat` | 200 líneas, de `línea 1` a `línea 200`, como en N4 |
| 5 | `wc /disk/etc/os-release /disk/dir/a.txt` | — |
| 6 | `wc -c /disk/data/random.bin` | — |
| 7 | `head -n 3 /disk/etc/os-release` | — |
| 8 | `seq -s , 1 3 30` | — |
| 9 | `tr a-z A-Z` | `helix` y salto de línea |
| 10 | `basename /usr/lib/helix/start.sh .sh` | — |
| 11 | `cat /disk/no/such/file` (error y código 1) | — |
| 12 | `true` | — |

En QEMU con OVMF, **en 3 arranques seguidos**, y N1 a N5 se siguen cumpliendo:

| # | Criterio |
|---|---|
| N6.1 | **Programas del disco, que no son nuestros.** El núcleo arranca los 8 programas desde `/usr/bin` del disco, leídos por `fs`, sin nada en la partición de arranque. El cargador de Ubuntu, sin tocar, carga la glibc de Ubuntu desde el disco |
| N6.2 | **Lo mismo que Linux.** En los 12 casos, la misma salida estándar, el mismo error y el mismo código, byte a byte, que en Linux 6.8 con el mismo árbol |
| N6.3 | **`mmap` de ficheros** (`linux-check map`, estático). (a) Los 8 MiB de `/disk/data/random.bin`, mapeados, dan el mismo SHA-256 que leídos. (b) Escribir en la copia privada no cambia el fichero. (c) Escribible y ejecutable a la vez da `EACCES`, y `MAP_SHARED` con escritura también. (d) Pasado el final del fichero, ceros hasta el final de la página |
| N6.4 | **La ley mira lo que abre el cargador.** Con «cat cannot read /lib/x86_64-linux-gnu/libc.so.6», `cat /disk/etc/os-release` no llega a arrancar. El propio cargador dice que no puede cargar `libc.so.6` y sale con código 127, y el bloqueo queda anotado. Sin la regla, vuelve a funcionar |
| N6.5 | **Salud.** 100 ejecuciones seguidas de `/usr/bin/true` dejan los marcos y el montón libres como al principio |
| N6.6 | **Medido**, en la misma máquina emulada: arrancar y terminar `/usr/bin/true`. En Hélix, leerlo del disco, cargarlo, que el cargador cargue la glibc, ejecutarlo y recogerlo (media de 20). En Linux, `fork`, `execve` y `wait4` (media de 100). Y cuánto lee del disco cada arranque |

N1.6 sigue: en el anillo 0 no entra código de fuera ni código de disco o de ficheros. El
cargador, la glibc y los programas se ejecutan en el anillo 3.

**Lo que N6 no cubre, y se dice**:
- Que un programa de Linux lance otro: sigue sin haber `fork`, `execve` ni `clone`.
- Otras bibliotecas (`sha256sum`, `sort` y `ls` de Ubuntu piden `libcrypto` o `libselinux`).
- Compartir entre programas las páginas de la glibc: cada arranque la lee y la copia entera.

**Cómo se construyó**:

- **El cargador de ELF del núcleo** carga una imagen dentro de un espacio de direcciones ya
  hecho (`task::load_into`), así que el programa y su intérprete van al mismo. El programa va
  a `0x5555_5555_4000`, como en Linux cuando nada lo mueve. El cargador de la glibc va a
  `0x7f00_0000_0000`, por encima de donde `mmap` da direcciones.
- **Programas desde el disco** (`task::spawn_from_disk`). El núcleo pide a `fs` el programa y
  su intérprete enteros (`storage::read_file`). `fs` llena las páginas que el núcleo le
  presta con una petición nueva (`READ_INTO`), y el núcleo las ve seguidas en una ventana
  suya para cargarlas.
- **El `mmap` de un fichero** (`linux::map_file`) también son páginas nuevas, prestadas a
  `fs` en su área de préstamo.
  - Van sujetas (`memory::hold`) hasta la respuesta: si la tarea termina antes, no se
    liberan mientras `fs` escribe en ellas.
  - Hasta 16 MiB por petición. Si hace falta más, va en varias: la tarea repite la llamada y
    sigue donde iba.
- **Un marco sin entrada en `HOLDERS` tiene un solo dueño.** Las entradas existen solo
  mientras lo sujetan dos o más.
- **El disco es la raíz** de las tareas de Linux (`linux::on_disk`), y el árbol de N5 está en
  `/disk` dentro de la imagen.

**Resultado (2026-11-02): cumplido**, los seis criterios en **3 de 3 arranques**, y N1 a
N5 se siguen cumpliendo en los tres. Lo comprueba `bash kernel/run.sh`. Los brutos están en
[`evidence/nucleo-n6/`](evidence/nucleo-n6/): las 12 líneas de Linux en
`dynamic-linux.txt`, idénticas byte a byte a las de cada arranque de Hélix, y en
`packages.txt` cada fichero de los paquetes con su SHA-256.

| # | Resultado |
|---|---|
| N6.1 | ✓ Los 8 programas de coreutils de Ubuntu, dinámicos, arrancan desde `/usr/bin` del disco. El cargador de Ubuntu, también del disco, carga la glibc desde `/lib/x86_64-linux-gnu`. Nada de eso viaja en la partición de arranque, y los 12 casos terminan |
| N6.2 | ✓ **Los 12 casos dan en Hélix lo mismo que en Linux 6.8, byte a byte, en los 3 arranques.** Entre ellos: `echo` con UTF-8; `cat` de un fichero, de dos y de 200 líneas por la entrada estándar; `wc` con sus columnas; `wc -c` de los 8 MiB; `head`, `seq -s`, `tr` y `basename`; un fichero que no existe (código 1) y `true` |
| N6.3 | ✓ Los 8 MiB de `random.bin`, mapeados, son byte a byte los leídos. Escribir en la copia privada no cambia el fichero. Escribible y ejecutable a la vez, y `MAP_SHARED` con escritura, dan `EACCES`. Pasado el final de `os-release` (400 bytes), ceros hasta el final de la página |
| N6.4 | ✓ Con «cat cannot read /lib/x86_64-linux-gnu/libc.so.6», `cat` no llega a arrancar. El cargador dice «cat: error while loading shared libraries: libc.so.6: cannot open shared object file: No such file or directory» y sale con código 127, y el bloqueo queda anotado. Sin la regla, `cat` da lo mismo que antes |
| N6.5 | ✓ 100 ejecuciones de `/usr/bin/true` terminan con 0. Marcos libres 254 771 → 254 771, montón 16 741 584 → 16 741 584 bytes |
| N6.6 | ✓ Arrancar y terminar `/usr/bin/true` cuesta **266-268 millones de ciclos en Hélix** (leerlo del disco, cargarlo, que el cargador cargue la glibc, ejecutarlo y recogerlo; media de 20) y **87-93 millones en Linux** (`fork`, `execve` y `wait4`; media de 100). Cada arranque en Hélix lee 4 350 864 bytes del disco |

El núcleo tiene ya **6862 líneas** de Rust, 1286 de ellas pruebas de arranque (6308 en N5).
`fs` tiene 523. En el anillo 0 siguen solo los 4 paquetes del repositorio, y el cargador, la
glibc y los programas de Ubuntu se ejecutan en el anillo 3.

**Cómo hay que leer N6.6**:

- **Aquí Hélix es 3 veces más lento que Linux, y se sabe por qué.** Lee del disco y copia
  4,35 MB en cada arranque:
  - el programa (27 KB) y el cargador (237 KB);
  - la glibc, dos veces: el cargador la mapea entera y después mapea encima cada segmento, y
    cada `mmap` es una copia nueva leída del disco.

  Linux tiene la glibc en memoria (el initramfs, en su caché de páginas) y la mapea sin
  copiarla, compartida entre todos los procesos.
- **Para bajarlo faltan dos cosas**: una caché de bloques en `fs`, y que los procesos que
  mapean un fichero compartan sus páginas de solo lectura, como ya hace el núcleo con los
  ficheros de arranque. Con lo segundo, la glibc se leería una sola vez por arranque de la
  máquina.
- **En N4, un programa estático arrancaba más deprisa en Hélix** (2,5 millones de ciclos,
  frente a 16-18 en Linux) porque no copiaba lo que solo se lee. Con los ficheros del disco,
  N6 todavía no lo hace.

**Lo que destapó**:

1. **El primer arranque ya pasó los seis criterios**, y los 12 casos dieron lo mismo que
   Linux. No hubo que corregir nada después.
2. **El mensaje del cargador en N6.4 dice «No such file or directory», no «Permission
   denied».** Tras el `EACCES` de la ley, el cargador sigue buscando la glibc en sus otros
   directorios, donde no está, y el último error que ve es ese. El bloqueo sí queda anotado, y
   el criterio no fijaba el texto.
3. **Lo que la glibc y coreutils piden y falta**: `rseq` (la glibc vive sin él) y
   `fadvise64` (coreutils lo usa como consejo y sigue). Las dos dan `ENOSYS` y quedan
   anotadas.
4. **El camino de las llamadas no cambió.** La llamada vacía da 585-597 ciclos, la ida y
   vuelta de un mensaje 88 619-89 641 y `getppid` 688-721: lo mismo que en N5 (592-609,
   85 425-87 674 y 725-759).

**Lo que N6 aún no tiene**:

- **Que un programa de Linux lance otro**: no hay `fork`, `execve` ni `clone`, así que
  tampoco hilos. Los programas los arranca el núcleo.
- **Caché y páginas compartidas** para los ficheros del disco (arriba).
- **Otras bibliotecas**: `sha256sum`, `sort` y `ls` de Ubuntu piden `libcrypto` o
  `libselinux`, que no están en el disco.
- **vDSO** (`AT_SYSINFO_EHDR`): la glibc hace llamadas al sistema para la hora.
- **`/etc/ld.so.cache`**: el cargador busca la glibc directorio por directorio.

## Mejora 6 · las páginas de los ficheros, en la memoria y compartidas (fijada el 2026-11-02, antes de escribir el código)

En N6, arrancar `/usr/bin/true` cuesta unos 267 millones de ciclos, frente a unos 90 en
Linux, porque cada arranque lee del disco y copia 4,35 MB: la glibc dos veces, el cargador y
el programa. Linux los tiene en memoria y comparte las páginas de solo lectura entre todos los
procesos.

**Qué se construye**:

- **Las páginas de los ficheros, guardadas en el núcleo**, como los objetos de memoria de
  Zircon. `fs` las llena una vez (`READ_INTO`) y el núcleo las guarda por fichero (el número
  de inodo que da `fs`) y por página. El núcleo no sabe nada del formato del disco: solo
  guarda páginas que `fs` llenó.
  - El disco es de solo lectura, así que una página guardada nunca deja de valer.
  - Como mucho, se guarda una vez cada página del disco: lo que ocupa tiene como techo el
    tamaño del disco. Vaciarla cuando falte memoria queda para cuando haga falta.
- **`mmap` de solo lectura de un fichero**: las páginas guardadas, mapeadas tal cual,
  compartidas entre todos los procesos y sin copia.
- **`mmap` escribible** (privado): una copia de las páginas guardadas, de la tarea.
- **`mprotect` a escribible sobre una página compartida**: primero, una copia de la tarea.
  Nadie escribe nunca en una página guardada.
- **Los programas que el núcleo carga del disco** también salen de lo guardado.

**Línea base**, de la pasada final de N6 (hoy): arrancar y terminar `/usr/bin/true` cuesta
265 971 072, 267 525 639 y 267 614 064 ciclos, y lee 4 350 864 bytes del disco en cada
arranque. En Linux, 87-93 millones.

**Criterios**, en QEMU con OVMF y en 3 arranques seguidos:

| # | Criterio | Umbral |
|---|---|---|
| C1 | **Del disco, una vez**: con lo guardado ya lleno (después de los casos de N6), un arranque de `/usr/bin/true` no lee nada del disco | 0 bytes |
| C2 | **Compartidas**: de las páginas de ficheros que mapea un arranque de `/usr/bin/true`, se mapean compartidas y sin copia al menos el 90 % (solo se copian las escribibles) | ≥ 90 % |
| C3 | **Nadie escribe en lo compartido** (`linux-check cow`): una página de un fichero mapeada para leer, pasada a escribible con `mprotect` y escrita, no cambia ni el fichero ni lo que ve otro `mmap` del mismo fichero. N6.3 se sigue cumpliendo | sí |
| C4 | **Lo mismo que antes**: N1 a N6, en 3 de 3 arranques, con los casos de N4, N5 y N6 idénticos a Linux | 3 de 3 |
| C5 | **Más barato**: arrancar y terminar `/usr/bin/true` (N6.6) cuesta como mucho la mitad que la línea base | ≤ 133 millones de ciclos |
| C6 | **Salud**: 100 ejecuciones de `/usr/bin/true` dejan los marcos y el montón libres como al principio (N6.5), y lo guardado no pasa del tamaño del disco | sí |

Se dice además cuánto ocupa lo guardado al final de cada arranque.

**Cómo se construyó**:

- **Lo guardado** (`storage::pages`, `fill` y `take_page`): un mapa de (inodo, página) a
  marco, en el núcleo.
  - Una página se pide a `fs` una sola vez, con `READ_INTO`, y queda guardada como «llenándose»
    hasta que llega la respuesta.
  - Quien la necesita mientras tanto espera (repite la llamada), así que nadie ve una página
    a medio llenar.
  - Lo guardado es un dueño más de cada marco (`memory::hold`); cada mapeo y cada lector, otro.
- **`mmap` de solo lectura** mapea esos marcos con `SHARED | BORROWED`: compartidos y que
  nunca se escriben. `mprotect` a escribible hace antes una copia de la tarea, como ya hacía
  con las páginas de los ficheros de arranque.
- **`mmap` escribible**: una copia de lo guardado.
- **Las páginas enteras después del final del fichero** son páginas nuevas a cero y no se
  guardan. Así lo guardado nunca pasa del tamaño de los ficheros.
- **`read_file`**, con el que el núcleo carga los programas del disco, también sale de lo
  guardado.

**Resultado (2026-11-02): cumplida**, los seis criterios en **3 de 3 arranques**. Los brutos
están en [`evidence/mejora6/`](evidence/mejora6/).

| # | Resultado |
|---|---|
| C1 | ✓ Con lo guardado ya lleno, un arranque de `/usr/bin/true` lee **0 bytes** del disco (antes, 4 350 864) |
| C2 | ✓ De las 998 páginas de ficheros que mapea un arranque, **992 son las guardadas, compartidas y sin copia (99 %)**. Se copian 6: las escribibles de la glibc |
| C3 | ✓ `linux-check cow` mapea dos veces una página de `os-release` para leer, pasa una a escribible y la escribe. La otra, un `mmap` nuevo y el fichero siguen como estaban. N6.3 se sigue cumpliendo |
| C4 | ✓ N1 a N6 en 3 de 3 arranques, y los casos de N4, N5 y N6, idénticos a Linux en los tres |
| C5 | ✓ Arrancar y terminar `/usr/bin/true` cuesta **90,5-96,1 millones de ciclos** (antes, 266-268): un 65 % menos. **Linux, en la misma máquina, 89,6 millones** |
| C6 | ✓ N6.5 se sigue cumpliendo con lo guardado lleno. El núcleo guarda 2712 páginas (11 108 352 bytes), y el disco tiene 11 169 792 |

Con lo guardado, el núcleo tiene **7099 líneas** de Rust, 1345 de ellas pruebas de arranque.
La llamada vacía da 580-603 ciclos, la ida y vuelta de un mensaje 85 462-94 304 y `getppid`
729-754: lo mismo que antes, dentro del ruido de esta máquina (el núcleo de `main`, arrancado
siete veces el mismo día, dio 82 179-89 491 en la ida y vuelta).

**Cómo hay que leerlo**:

- **Un programa dinámico arranca ya como en Linux**, en la misma máquina emulada. Lo que
  queda es trabajo del propio cargador y de la glibc, que hacen lo mismo en los dos.
- **Lo guardado no se vacía nunca.** Hoy no hace falta: el disco es de solo lectura y cabe en
  memoria. Con un disco mayor que la memoria, o con escritura, hará falta soltar páginas.
- **El primer arranque de cada programa sigue leyendo del disco**: solo una vez por arranque
  de la máquina.

## Hito N7 · procesos de Linux: fork, execve, wait, tuberías y señales (fijado el 2026-11-02, antes de construirlo)

Hasta N6, cada programa de Linux lo arranca el núcleo, y ninguno puede lanzar otro. Un sistema
de verdad se apoya en lo contrario: un shell que crea procesos, los une con tuberías, espera a
que terminen y se comunica con ellos por señales. Wine también lo necesita, para lanzar su
`wineserver`. En N7, el `sh` de BusyBox ejecuta tuberías de programas dinámicos del disco y da
lo mismo que en Linux. Los hilos y los sockets locales son N8.

Antes de fijar esto se trazó el `sh` de BusyBox en Linux con los casos de abajo. Usa `clone`
(como `fork`), `execve`, `wait4`, `pipe2`, `dup2`, `kill`, `rt_sigprocmask` y `rt_sigsuspend`,
y recibe señales con manejador (`SIGCHLD`, también en una tubería simple) que vuelven con
`rt_sigreturn`.

**Diseño**:

- **Procesos.** `fork`, `vfork` y `clone` sin `CLONE_VM` crean un proceso hijo con una copia
  del espacio de direcciones del padre.
  - Lo propio se copia entero (copia en escritura, más adelante).
  - Lo prestado (los ficheros de arranque) y lo guardado (las páginas de ficheros de la
    mejora 6) se comparte.
  - El hijo hereda los descriptores. Padre e hijo comparten cada fichero abierto, con su
    posición, como en Linux.
- **`execve`** cambia el programa del proceso por uno del disco, con su intérprete si es
  dinámico, y conserva su número y sus descriptores (menos los `O_CLOEXEC`). Sin permiso de
  ejecución, `EACCES`.
- **`wait4`**: el padre recoge a sus hijos y su estado (código o señal). `getppid` da el padre
  de verdad. A los huérfanos los recoge el núcleo.
- **Tuberías** (`pipe`, `pipe2`) de 64 KiB, que bloquean al leer vacías y al escribir llenas.
  Escribir sin lectores da `EPIPE` y `SIGPIPE`. Y `dup`, `dup2`, `dup3` y `fcntl`
  (`F_DUPFD`, `F_GETFD`, `F_SETFD`).
- **Señales.**
  - `kill`, `rt_sigaction` (los manejadores, que se ejecutan de verdad), `rt_sigprocmask`,
    `rt_sigsuspend` y `rt_sigreturn`.
  - Las acciones por defecto: terminar, o ignorar (`SIGCHLD`).
  - El marco de la señal es el de Linux x86_64, con los registros y la coma flotante de la
    tarea, que vuelven intactos.
  - Una llamada bloqueada (leer una tubería, `wait4`, dormir) que recibe una señal con
    manejador devuelve `EINTR`, o vuelve a empezar con `SA_RESTART`.
  - `SIGCHLD` llega al padre cuando un hijo termina.
- **Ningún permiso de más**: `kill` solo llega a tareas de Linux, nunca a las de Hélix (`fs`,
  el driver).
- **El disco** añade `sleep`, `yes` y `false` del mismo paquete de coreutils, con sus
  SHA-256: `8ac215ec4c1ce4a9c23a10cd3e5898d60419bdfab1ac7444d6bdd1690701de24`,
  `f7bee5c97e510592cc16f088ecfb6a2af84d61ad5821abfb2628b43850e9551e` y
  `e51fc98d1215569a555c03c991835c234d6f05ded01a23ae99a33b8854270e86`.

**Los casos**, fijados ahora: `sh -c GUION`, con el BusyBox de N4 (en Linux, `/busybox`),
`argv[0]` igual a `sh`, el entorno de N4 y sin entrada estándar.

| Caso | Guion |
|---|---|
| 1 | `echo hola \| /usr/bin/tr a-z A-Z` |
| 2 | `/usr/bin/cat /disk/etc/os-release \| /usr/bin/head -n 2 \| /usr/bin/tr a-z A-Z` |
| 3 | `x=$(/usr/bin/echo dentro); echo "fuera: $x"` |
| 4 | `/usr/bin/yes \| /usr/bin/head -n 3` |
| 5 | `/usr/bin/sleep 5 & kill $!; wait $!; echo $?` |
| 6 | `trap "echo atrapada" USR1; kill -USR1 $$; echo después` |
| 7 | `exec /usr/bin/echo reemplazado` |
| 8 | `/usr/bin/cat /disk/no/such/file 2>&1 \| /usr/bin/tr a-z A-Z` |
| 9 | `/disk/etc/os-release; echo $?` |
| 10 | `/usr/bin/false \|\| echo no; /usr/bin/true && echo sí` |
| 11 | `for i in 1 2 3; do /usr/bin/seq -s , 1 $i; done` |
| 12 | `/usr/bin/cat /disk/data/random.bin \| /usr/bin/wc -c` |

En QEMU con OVMF, **en 3 arranques seguidos**, y N1 a N6 (y la mejora 6) se siguen cumpliendo:

| # | Criterio |
|---|---|
| N7.1 | **Procesos** (`linux-check fork`, estático). Lo que escribe el hijo en su memoria no lo ve el padre. `wait4` da al padre el código del hijo, y el `getppid` del hijo es el padre |
| N7.2 | **Lo mismo que Linux.** En los 12 casos, la misma salida estándar, el mismo error y el mismo código, byte a byte, que en Linux 6.8 con el mismo árbol |
| N7.3 | **Señales.** (a) En los casos: `SIGPIPE` termina `yes` (4), `SIGTERM` termina `sleep` con 143 (5) y un manejador se ejecuta y vuelve (6). (b) `linux-check signal`: un manejador interrumpe un bucle con los 16 registros XMM llenos, y tras `rt_sigreturn` el bucle sigue con ellos intactos; una señal bloqueada espera hasta que se desbloquea |
| N7.4 | **Ningún permiso de más.** Una tarea de Linux que manda una señal a `fs` o al driver recibe `ESRCH`, y ellos siguen. `execve` de un fichero sin permiso de ejecución da `EACCES` (caso 9) |
| N7.5 | **Salud.** 100 ejecuciones seguidas del caso 1 (dos `fork`, un `execve` y una tubería cada una) dejan los marcos y el montón libres como al principio, y ninguna tarea de Linux viva ni sin recoger |
| N7.6 | **Medido**, en la misma máquina emulada: `fork`, `execve` y `wait4` de `/usr/bin/true` desde `sh` (un bucle de 100), por vuelta, en Hélix y en Linux. Y los 8 MiB del caso 12 por una tubería |

N1.6 sigue: en el anillo 0 no entra código de fuera ni código de disco o de ficheros.

**Lo que N7 no cubre, y se dice**:
- Hilos (`clone` con `CLONE_VM`), `futex` y sockets locales: N8.
- Copia en escritura: `fork` copia lo propio entero.
- Terminales, grupos de procesos y control de trabajos (`fg`, `bg`, Ctrl+Z).
- Escribir en el disco: las redirecciones a ficheros siguen sin poder crear nada.

**Resultado (2026-11-02): cumplido**, los seis criterios en **3 de 3 arranques**, y N1 a N6 (y la
mejora 6) se siguen cumpliendo en los tres. Lo comprueba `bash kernel/run.sh`. Los brutos están en
[`evidence/nucleo-n7/`](evidence/nucleo-n7/). Las 12 líneas de Linux están en `sh-linux.txt`,
idénticas byte a byte a las de cada arranque de Hélix. `case5-linux.txt` recoge lo que dio Linux
en el caso 5 en cada arranque del día (abajo), y `same-day.txt`, el camino de las llamadas del
núcleo de `main` y de una pasada anterior, el mismo día.

| # | Resultado |
|---|---|
| N7.1 | ✓ `linux-check fork`: el hijo escribe en su copia de la memoria (una variable y el montón), y la del padre sigue como estaba. `wait4` da al padre el código del hijo, 42. El `getppid` del hijo es el padre, y después `wait4` da `ECHILD` |
| N7.2 | ✓ **Los 12 casos dan en Hélix lo mismo que en Linux 6.8, byte a byte, en los 3 arranques.** Tuberías de dos y tres programas, `$(…)`, `&`, `kill` y `wait`, `trap`, `exec`, `2>&1`, `\|\|` y `&&`, un `for` y los 8 MiB de `random.bin` por una tubería |
| N7.3 | ✓ (a) En el caso 4, `SIGPIPE` termina `yes` (una vez) y la tubería da `y`, `y`, `y`. En el 5, `SIGTERM` termina `sleep` y `sh` dice 143. En el 6, el manejador se ejecuta y vuelve: «atrapada», «después». (b) `linux-check signal`: el hijo manda `SIGUSR1` al padre, que da vueltas a un bucle con los 16 registros XMM, `rcx` y `r11` llenos. El manejador se ejecuta (y los cambia), y tras `rt_sigreturn` el bucle sigue con todos como estaban. `SIGUSR2` bloqueada espera pendiente, y se ejecuta al desbloquearla |
| N7.4 | ✓ `kill` de una tarea de Linux a `fs` y al driver, con `SIGTERM`, `SIGKILL` y 0: `ESRCH` las 6 veces. Los dos siguen, y el driver no vuelve a arrancar. En el caso 9, `sh` dice «sh: /disk/etc/os-release: Permission denied» y `$?` es 126 |
| N7.5 | ✓ 100 ejecuciones del caso 1 dan lo mismo. Marcos libres 251 995 → 251 995 (251 986 → 251 986 en los otros dos arranques), montón 16 566 752 → 16 566 752 bytes (16 566 368 → 16 566 368). Ninguna tarea de Linux viva ni sin recoger |
| N7.6 | ✓ `fork`, `execve` y `wait4` de `/usr/bin/true` desde `sh`: **94,98-97,55 millones de ciclos por vuelta en Hélix y 93,43 millones en Linux.** Los 8 MiB del caso 12 por una tubería, `sh` entero: **505,7-549,7 millones en Hélix y 647,3 millones en Linux** |

El núcleo tiene ya **9091 líneas** de Rust, 1516 de ellas pruebas de arranque (7099 en la mejora
6). Lo nuevo:
- `processes.rs`: `fork`, `execve` y `wait4`, y el guardián de la personalidad, un hilo del
  núcleo que carga del disco los programas de `execve` y recoge a los huérfanos.
- `signals.rs`: las señales y el marco de Linux.
- `pipes.rs`: las tuberías.

En el anillo 0 siguen solo los 4 paquetes del repositorio.

**Cómo hay que leer N7.6**:

- **Lanzar un programa desde `sh` cuesta casi lo mismo que en Linux** (un 2-4 % más). Casi
  todo es arrancar un programa dinámico, que ya costaba lo mismo (N6.6: 91-94 millones).
- **`fork` copia entera la memoria propia del proceso**, sin copia en escritura. Aquí se nota
  poco, porque `sh` es pequeño. Con un proceso grande se notará.
- **Los 8 MiB por la tubería cuestan menos que en Linux**, aunque Hélix lee el fichero del disco,
  a través de `fs` y del driver, y Linux de la memoria (el initramfs). No se ha mirado por qué.

**Lo que destapó**:

1. **El caso 5 no da siempre lo mismo ni en Linux.** El `sh` de BusyBox recoge sin decir nada al
   hijo que ya terminó cuando vuelve una orden suya: tras cada orden interna llama a
   `waitforjob(NULL)` (`shell/ash.c` de BusyBox 1.36.1). A uno que termina después lo recoge el
   `wait`, que lo anuncia con «Terminated» en el error. Con una CPU, Linux casi siempre le da la CPU
   al hijo al que despierta la señal, y el hijo termina antes de que vuelva el `kill`. **De 16
   arranques de Linux en la misma máquina, 13 dieron el error vacío y 3 «Terminated».** Hélix pasó
   por varios intentos antes de dar siempre lo mismo que Linux casi siempre:

   | Intento | Hélix | Linux en esa pasada |
   |---|---|---|
   | La señal mata en el acto | vacío | «Terminated» |
   | Mata cuando el hijo toma la CPU | «Terminated» | vacío |
   | Además, `kill` da la CPU al hijo | vacío | «Terminated» |
   | Lo mismo, 3 arranques | «Terminated» en los 3: el hijo esperaba el programa de su `execve`, y esa espera no la cortaba la señal | vacío |
   | Una señal que mata corta también las esperas que las demás no cortan (el disco y `execve`), como las esperas «killable» de Linux | vacío | vacío |
   | Lo mismo, 3 arranques | «Terminated» en 1 de 3 | vacío |
   | Diagnóstico: el caso 5, 200 veces en un arranque | 3 «Terminated» y 1 «can't open '/dev/null'» | — |
   | La señal mata en el acto otra vez, y `/dev/null` | 200 de 200 vacío | vacío |
   | La pasada final, 3 arranques | vacío en los 3 | vacío |

   Los dos fallos del diagnóstico eran de Hélix:
   - **Un tic del reloj.** Si llegaba justo al darle la CPU al hijo, la ronda se la devolvía a
     `sh` antes de que el hijo hiciera nada. Linux habría seguido con el hijo.
   - **No había `/dev/null`.** `sh` se lo da como entrada a lo que corre en segundo plano, y un
     hijo que llegaba a ejecutarse antes del `kill` no lo encontraba.

   Ahora una señal que mata termina a otra tarea en el acto (salvo a una que el sistema inmune
   congeló, que guarda la evidencia), y `/dev/null` es de la personalidad. **Como Linux da
   «Terminated» en uno de cada cinco arranques, una pasada de `kernel/run.sh` puede no coincidir
   en el caso 5 por Linux**, y se diría.
2. **`rt_sigreturn` no puede volver por `sysretq`**, que pierde `rcx` y `r11`. El código que la
   señal interrumpió sí los tenía (`linux-check signal` lo comprueba). Vuelve por `iretq`.
3. **Los handles de `fs` eran de la tarea que abría**, y se cerraban cuando terminaba. Con `fork`,
   un hijo que comparte el fichero lo perdería. Ahora todos son del núcleo, y uno se cierra al
   soltarlo el último descriptor de cualquier proceso, sin esperar la respuesta.
4. **Lo que piden `sh` y los programas y falta, nada nuevo**: `prctl`, `setuid` y `setgid` (BusyBox,
   desde N4), `rseq` (la glibc) y `fadvise64` (coreutils). Todos dan `ENOSYS`, y cada programa sigue.
5. **El camino de las llamadas no cambió**, dentro del ruido de esta máquina. El núcleo de `main`
   (la mejora 6), arrancado tres veces el mismo día y en la misma máquina, da:

   | | N7, pasada final | N7, una pasada anterior del día | `main` |
   |---|---|---|---|
   | Llamada vacía (N2.6) | 598-620 | 556-572 | 587-591 |
   | Ida y vuelta de un mensaje (N3.6) | 88 052-93 526 | 90 984-91 627 | 85 151-89 022 |
   | `getppid` (N4.6) | 732-741 | 722-757 | 724-738 |
   | Vida de `busybox true` (N4.6) | 2,71-2,89 M | 2,56-2,61 M | 2,54-2,57 M |

   La pasada anterior tenía casi el mismo código: le faltaban los dos arreglos del caso 5, que no
   tocan esos caminos. La vida de `busybox true` sube en la pasada final, y en la anterior no.

**Lo que N7 aún no tiene**:

- **Hilos**: `clone` con `CLONE_VM` da `ENOSYS`. Con `futex` y los sockets locales, es N8.
- **Copia en escritura** para `fork` (arriba). `vfork` es un `fork` que copia.
- **Grupos de procesos y control de trabajos**: un `kill` a 0 o a un grupo da `ESRCH`, y las
  señales de parar (`SIGSTOP`, `SIGTSTP`…) no paran.
- **Pila alternativa para las señales** (`sigaltstack`): el manejador va siempre en la pila del
  programa.
- **Los fallos de la CPU no son señales para el programa**: un acceso indebido no ejecuta su
  manejador de `SIGSEGV`. El núcleo para la tarea, como antes, y `wait4` dice `SIGSEGV`.
- **`poll` que espera**: responde al momento.
- **Escribir en el disco**: las redirecciones a ficheros no pueden crear nada.

## Hito N8 · hilos y sockets locales de Linux (fijado el 2026-11-02, antes de construirlo)

Hasta N7, un proceso de Linux en Hélix tiene un solo hilo, y dos procesos solo se hablan por
tuberías. Casi todo programa de hoy usa hilos, y los servidores locales (y Wine, con su
`wineserver`) se hablan por sockets `AF_UNIX`, pasándose descriptores. En N8, un proceso puede
tener varios hilos, que comparten su memoria, sus descriptores y sus señales, y los procesos se
hablan por sockets locales. Wine es N9.

Antes de fijar esto se trazó en Linux, con una sola CPU, el `sort` de coreutils de Ubuntu con
`--parallel=4` sobre 400 000 líneas (y los casos 1 a 3 de abajo: crean 3, 3 y 2 hilos, y en el 2
y el 3 `SIGPIPE` termina `sort` con todos sus hilos cuando `head` ya tiene bastante). Crea 3 hilos con la glibc: `clone3` (que allí da `ENOSYS`,
y la glibc pasa a `clone`), `clone` con `CLONE_VM | CLONE_THREAD | CLONE_SETTLS |
CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID…`, pilas con `MAP_STACK`, `futex` (`WAIT_PRIVATE`,
`WAKE_PRIVATE`, `WAIT_BITSET` con `CLOCK_REALTIME`), `set_robust_list`, `rseq` y `exit` en cada
hilo. Ese `sort` pide además `libcrypto.so.3`, que solo depende de la glibc.

**Diseño**:

- **Hilos.** `clone` con `CLONE_VM` y `CLONE_THREAD` (más `CLONE_FS`, `CLONE_FILES`,
  `CLONE_SIGHAND`, `CLONE_SYSVSEM`, `CLONE_SETTLS`, `CLONE_PARENT_SETTID`, `CLONE_CHILD_SETTID` y
  `CLONE_CHILD_CLEARTID`) crea un hilo del mismo proceso. Cada hilo es una tarea de Hélix con su
  número (`gettid`), su pila, sus registros, su puntero de hilo y su máscara de señales.
  Comparten el espacio de direcciones, los descriptores, las acciones de las señales y el número
  del proceso (`getpid`).
- **Cómo termina un hilo.** `exit` termina un hilo; `exit_group`, o una señal que mata, todos.
  Al terminar un hilo con `CLONE_CHILD_CLEARTID` (o `set_tid_address`), el núcleo escribe 0 en
  esa dirección y despierta a quien espera en ella con `futex`, como hace `pthread_join`. El
  proceso termina cuando termina su último hilo, y solo entonces lo sabe el padre.
- **Procesos con hilos.** `fork` desde un hilo hace un hijo con un solo hilo, una copia de ese.
  `execve` termina antes los demás hilos.
- **Señales.** `kill` va al proceso: la toma un hilo que no la bloquee. `tgkill` y `tkill` van a
  un hilo.
- **`futex`**: `FUTEX_WAIT`, `FUTEX_WAKE`, `FUTEX_WAIT_BITSET`, `FUTEX_WAKE_BITSET`,
  `FUTEX_REQUEUE` y `FUTEX_CMP_REQUEUE`, privados o no, con tiempo límite (relativo, o absoluto
  con `CLOCK_REALTIME` o `CLOCK_MONOTONIC`). Una espera la corta una señal (`EINTR`).
- **Sockets `AF_UNIX`**, de la personalidad:
  - `socketpair`, y `SOCK_STREAM` y `SOCK_DGRAM`;
  - nombres abstractos (los que empiezan por un 0): `bind`, `listen`, `connect`, `accept`,
    `accept4`, `getsockname` y `getpeername`;
  - `send`, `recv`, `sendto`, `recvfrom`, `sendmsg` y `recvmsg`, con `SCM_RIGHTS` para pasar
    descriptores;
  - `shutdown`, y `setsockopt`/`getsockopt` en lo básico;
  - escribir a un socket cerrado da `EPIPE` y `SIGPIPE` (salvo con `MSG_NOSIGNAL`).
- **`poll` y `ppoll` esperan**, sobre tuberías y sockets, con tiempo límite. Una señal las corta.
- **Ningún permiso de más.** Un socket de otra familia (`AF_INET`, `AF_INET6`, `AF_NETLINK`…) da
  `EAFNOSUPPORT`: no hay red hasta N11. Por un socket de Linux no se llega a nada de Hélix. Los
  hilos de un proceso son tareas de su programa para la ley y para el sistema inmune: limitar o
  congelar un proceso limita o congela todos sus hilos, también los que cree después.
- **El disco** añade la `libcrypto.so.3` de Ubuntu (paquete `libssl3t64_3.0.13-0ubuntu3.16`, SHA-256
  `219f43b1cd836a4da550938db5fda93160d269d39a4edcf1f1ce698a470db797`; el fichero,
  `6866ed711dab8927e1bf82bf1cd30e828bdfc34f3cc1e83b1c9eb01ce6c37d9a`), `sort`
  (`0052ad741146f4c344e61a9606b37209df7113ae9d569c620d1640e176d982d3`) y `sha256sum`
  (`4d2db56c867e5324e0084c9e897f6360d37517de77ac96f2bd31494223d69a60`) del mismo paquete de
  coreutils de N6; `linux-check`, el mismo fichero de N4, en `/usr/bin`; y
  `/usr/share/helix/lines.txt`, fijo, con las 400 000 líneas de la traza: los números del 1 al
  400 000, cada uno con su primera cifra pasada al final (SHA-256
  `7c9d2033fb1ce8786ba8d0f571843e5a49dafe45003e46d64683a4f49d29c175`).

**Los casos**, fijados ahora: `sh -c GUION`, como en N7 (el BusyBox de N4, `argv[0]` igual a `sh`,
el entorno de N4 y sin entrada estándar). En los casos 4 y 5, `linux-check` (musl y la biblioteca
estándar de Rust) dice en una línea por prueba lo que hizo, sin números de proceso ni tiempos.

| Caso | Guion |
|---|---|
| 1 | `/usr/bin/sort --parallel=4 -S 64M /usr/share/helix/lines.txt \| /usr/bin/sha256sum` |
| 2 | `/usr/bin/sort -n --parallel=4 -S 64M /usr/share/helix/lines.txt \| /usr/bin/head -n 4` |
| 3 | `/usr/bin/sort -r --parallel=3 -S 64M /usr/share/helix/lines.txt \| /usr/bin/head -n 3` |
| 4 | `/usr/bin/linux-check threads` |
| 5 | `/usr/bin/linux-check sockets` |

`linux-check threads` prueba: 8 hilos que suman sus partes; un `Mutex` que cuentan 8 hilos;
un testigo que se pasan 8 hilos con un `Condvar`; una `Barrier`; un canal; variables propias de
cada hilo; `futex` con tiempo límite (`ETIMEDOUT`); `tgkill` a un hilo, cuyo manejador se ejecuta
en ese hilo; `fork` desde un hilo (el hijo va solo); `exit_group` desde un hilo, que termina el
proceso con su código; y `SIGTERM` a un proceso con 4 hilos, que los termina todos.

`linux-check sockets` prueba: `socketpair` de flujo (1 MiB entre dos hilos) y de datagramas (los
mensajes no se mezclan); un servidor con nombre abstracto que acepta a 3 clientes (procesos de
`fork`) y les devuelve lo que mandan; `getsockname`; `SCM_RIGHTS` (el extremo de lectura de una
tubería, pasado a otro proceso, que lee de él); `poll` que espera a que el otro escriba;
`shutdown`; `EPIPE`; `ECONNREFUSED` sin nadie que escuche; y `EADDRINUSE` con el nombre ya
cogido.

En QEMU con OVMF, **en 3 arranques seguidos**, y N1 a N7 (y la mejora 6) se siguen cumpliendo:

| # | Criterio |
|---|---|
| N8.1 | **Hilos.** Los casos 1 a 3 crean hilos con la glibc de Ubuntu: el núcleo cuenta al menos uno en cada uno. El caso 4 los crea con musl. Ningún hilo queda vivo ni sin recoger al terminar cada caso |
| N8.2 | **Lo mismo que Linux.** En los 5 casos, la misma salida estándar, el mismo error y el mismo código, byte a byte, que en Linux 6.8 con el mismo árbol |
| N8.3 | **Sockets locales.** El caso 5 termina con 0 y dice que cada prueba salió |
| N8.4 | **Ningún permiso de más.** (a) Congelar un proceso de 5 hilos que no paran de hacer llamadas los para a todos: en 50 tics no hace ninguno ni una llamada más. (b) Con «linux-check cannot read /disk/etc/os-release», un hilo que no es el principal recibe `EACCES`, y el bloqueo queda anotado. (c) `linux-check inet`, solo en Hélix: `socket` con `AF_INET`, `AF_INET6` y `AF_NETLINK` da `EAFNOSUPPORT` |
| N8.5 | **Salud.** 100 ejecuciones seguidas del caso 4 dejan los marcos y el montón libres como al principio, y ninguna tarea de Linux viva ni sin recoger |
| N8.6 | **Medido**, en la misma máquina emulada, en Hélix y en Linux: crear un hilo y esperarlo (musl, media de 1000); una ida y vuelta entre dos hilos por `futex` (10 000); una ida y vuelta de 8 bytes entre dos procesos por un `socketpair` (10 000, como la de tuberías de N2.6); y el caso 1 entero |

N1.6 sigue: en el anillo 0 no entra código de fuera, ni de disco o ficheros, ni de red.

**Cambio antes de medir (2026-11-02).** Los criterios de arriba pedían que el caso 5 comprobara que
`AF_INET` da `EAFNOSUPPORT` y, a la vez, que diera lo mismo que Linux. Linux sí tiene red: allí
`AF_INET` funciona, y las dos cosas no podían cumplirse a la vez. Se vio al escribir `linux-check`,
antes de medir nada de N8. `AF_INET` sale del caso 5 y lo comprueba aparte `linux-check inet`, solo
en Hélix (N8.4 c), con `AF_INET6` y `AF_NETLINK` además.

**Lo que N8 no cubre, y se dice**:
- `epoll`, `eventfd`, `signalfd` y `timerfd`.
- Sockets con nombre en el disco (`/tmp/...`): hace falta un sistema de ficheros escribible. Wine
  (N9) lo necesita para su prefijo y para el socket de `wineserver`, así que N9 lo tendrá que
  traer.
- `clone3`: da `ENOSYS`, y la glibc pasa a `clone` (lo mismo que hace cuando un contenedor lo
  prohíbe).
- `futex` entre procesos sobre memoria compartida: `fork` copia la memoria y no hay `mmap`
  compartido anónimo.
- Pila alternativa para las señales (`sigaltstack`), que Wine también usa: N9.
- La red: N11.

**Resultado (2026-11-02): cumplido**, los seis criterios en **3 de 3 arranques**, y N1 a N7 (y la
mejora 6) se siguen cumpliendo en los tres. Lo comprueba `bash kernel/run.sh`. Los brutos están en
[`evidence/nucleo-n8/`](evidence/nucleo-n8/). Las 5 líneas de Linux están en `mt-linux.txt`,
idénticas byte a byte a las de cada arranque de Hélix, y en `packages.txt` cada fichero de los
paquetes con su SHA-256.

| # | Resultado |
|---|---|
| N8.1 | ✓ El núcleo cuenta los hilos de cada caso: 3, 3 y 2 en los `sort` (los mismos que en la traza de Linux), 48 en `linux-check threads` y 1 en `linux-check sockets`. Tras cada caso no queda ninguna tarea de Linux viva ni sin recoger |
| N8.2 | ✓ **Los 5 casos dan en Hélix lo mismo que en Linux 6.8, byte a byte, en los 3 arranques.** Los tres `sort` con 4 y 3 hilos de la glibc, también cuando `head` corta la salida y `SIGPIPE` termina `sort` con todos sus hilos. Y las 11 pruebas de hilos y las 10 de sockets de `linux-check` |
| N8.3 | ✓ `linux-check sockets` termina con 0, y sus 10 pruebas salen |
| N8.4 | ✓ (a) Un proceso de 5 hilos que no paran de hacer llamadas, congelado: en 50 tics, ni una llamada más en ninguno. (b) Con «linux-check cannot read /disk/etc/os-release», el hilo que abre el fichero (no el principal) recibe `EACCES` (-13), y el bloqueo queda anotado. (c) `linux-check inet`: `AF_INET`, `AF_INET6` y `AF_NETLINK` dan `EAFNOSUPPORT` (-97) |
| N8.5 | ✓ 100 ejecuciones del caso 4 dan lo mismo. Marcos libres 250 366 → 250 366 y montón 16 466 368 → 16 466 368 bytes en los tres arranques. Ninguna tarea de Linux viva ni sin recoger, y ningún hilo esperando en un `futex` |
| N8.6 | ✓ En la misma máquina emulada (abajo) |

| Medido | Hélix (3 arranques) | Linux 6.8 |
|---|---|---|
| Crear un hilo y esperarlo (musl, media de 1000) | 707 611 – 727 902 ciclos | 2 485 917 |
| Ida y vuelta entre dos hilos por `futex` (10 000) | 32 086 – 34 871 | 108 656 |
| Ida y vuelta de 8 bytes entre dos procesos por un `socketpair` (10 000) | 131 231 – 133 696 | 828 908 |
| El caso 1 entero: `sort --parallel=4` de 400 000 líneas y su SHA-256 | 2 419 – 2 452 millones | 4 028 millones |

El núcleo tiene ya **11 294 líneas** de Rust, 1713 de ellas pruebas de arranque (9091 en N7). Lo
nuevo:
- `futex.rs`: las colas de los `futex`.
- `sockets.rs`: los sockets `AF_UNIX`.
- En `processes.rs`, los hilos.
- En `linux.rs`, el proceso, que comparten sus hilos, y la memoria anónima, que se da al
  tocarla.

En el anillo 0 siguen solo los 4 paquetes del repositorio, y nada de red.

**Cómo hay que leer N8.6**:

- **En esta máquina emulada, Hélix hace las cuatro cosas con menos ciclos que Linux.** Un `futex` o
  un `socketpair` en Hélix es un mensaje y poco más. En Linux pasa por mucho más código, y bajo
  emulación cada instrucción cuesta igual. **La proporción no tiene por qué ser la misma en una
  máquina de verdad**, y no se ha medido allí.
- **Crear un hilo cuesta sobre todo la pila**: la de musl, 2 MiB de Rust, que Hélix da página a
  página según se toca, como Linux.
- **El caso 1 es casi todo `sort`**: leer 2,7 MB, ordenar con 4 hilos y escribirlos por una
  tubería.

**Lo que destapó**:

1. **Los criterios pedían dos cosas que no podían cumplirse a la vez** (`AF_INET` en el caso 5,
   que tenía que dar lo mismo que Linux, que sí tiene red). Se vio al escribir `linux-check`, antes
   de medir, y se cambió con su commit (201ecf9).
2. **`linux-check` se probó primero en Linux**, y allí salieron dos fallos suyos, no de Hélix:
   instalaba mal un manejador (le faltaba el tamaño de la máscara), y en la medida del
   `socketpair` el hijo guardaba su copia del otro extremo y no veía nunca el final.
3. **El camino de las llamadas se movió, y volvió**. Con las llamadas nuevas dentro de
   `linux::dispatch` (2199 bytes), `getppid` pasó de ~735 a 816 ciclos. Sacarlas a una función
   aparte lo subió a 989: la llamada saltaba ahora cuatro veces de página de código. Se arregló
   con dos cambios:
   - `trap_entry` manda las llamadas de Linux directas a su `dispatch`;
   - el camino caliente va en un orden fijo por nombre de sección.

   Así la llamada cabe en una página, y `getppid` queda en **650-662 ciclos, menos que con el
   núcleo de `main` (724-738)**. La llamada vacía de Hélix da 597-614 (`main`, 587-591) y la ida y
   vuelta de un mensaje 91 299-93 622 (`main`, 85 151-89 022; en la mejora 6, 85 462-94 304).
4. **La primera pasada completa ya cumplió los seis criterios**, y los 5 casos dieron lo mismo
   que Linux.

**Lo que N8 aún no tiene**:

- `epoll`, `eventfd`, `signalfd` y `timerfd`.
- **Sockets con nombre en el disco**. Y un sistema de ficheros escribible, que Wine (N9) necesita
  para su prefijo y para el socket de `wineserver`.
- `clone3`: da `ENOSYS`, y la glibc pasa a `clone`.
- `futex` entre procesos sobre memoria compartida, y `mmap` compartido anónimo.
- `sigaltstack`, que Wine usa.
- Un `execve` desde un hilo que no es el principal deja el número del proceso como estaba, pero
  el hilo sigue con el suyo (en Linux, el hilo toma el del proceso).
- Hilos que no compartan los descriptores (`clone` con `CLONE_THREAD` y sin `CLONE_FILES`), y
  procesos que compartan la memoria con su padre (`CLONE_VM` sin `CLONE_THREAD`, como hace
  `posix_spawn`): `ENOSYS`.

**Nota (2026-11-21): el plazo de un socket, `SO_RCVTIMEO` y `SO_SNDTIMEO`** (diseño y prueba
fijados antes de escribir el código). Hasta hoy `setsockopt` los tomaba y no hacía nada con ellos;
`helix-get` (A3, `docs/ampliacion.md`) se quedó así 900 s en una lectura de TCP, y Rust
(`set_read_timeout`) y muchos programas de C cuentan con ellos.

- **Diseño.** Cada socket guarda sus dos plazos como se los dan, en microsegundos (0: para
  siempre), y los pasa a ticks, hacia arriba, al esperar. `setsockopt` lee el
  `struct timeval` (16 bytes; menos: `EINVAL`; `tv_usec` fuera de 0 a 999 999: `EDOM`; segundos
  negativos: no espera, como Linux) y `getsockopt` lo devuelve. Una recepción (`recv`, `recvfrom`,
  `recvmsg`, `read`, local o de red) que esperaría, con plazo, espera como mucho hasta ese tick y
  después da `EAGAIN`; un envío que no ha podido mandar nada, igual con el suyo. La hora límite se
  guarda por hilo y socket, como la de `VTIME` de `tty.rs`: la llamada vuelve a hacerse cuando la
  despiertan, y la que acaba la olvida. Una hora límite más vieja que un plazo entero es la de una
  llamada que cortó una señal: la nueva empieza de cero. Un envío que ya mandó parte y espera sitio
  sigue sin plazo (Linux daría lo mandado): queda dicho.
- **Prueba.** `linux-check sockets` (N8.3) suma una línea: con `SO_RCVTIMEO` de 200 ms, una lectura
  de un socketpair sin nada da `EAGAIN` (`WouldBlock`) a los 0,2 s o más y antes de 2 s, y
  `getsockopt` da los mismos 200 ms. La línea es la misma en Linux y en Hélix, y N8.3 pide, como
  siempre, que todas digan «(yes)».
- **Probado (2026-11-21, c2262ef)**, un arranque de `ONLY=BOTH` con `linux-check sockets`: en Hélix
  acaba con 0 y sus 11 líneas, la nueva también, dicen «(yes)», byte a byte las mismas que en Linux
  (comparadas a mano: `both.py` solo compara las líneas que empiezan por el nombre de la pieza).
  Falta N8.3 dentro de la pasada completa.

## Hito N9 · lo que Wine pide a Linux (fijado el 2026-11-02, antes de construirlo)

**Antes de fijarlo se trazó Wine en Linux.** Se usó el `wine64` de Ubuntu 24.04
(9.0~repack-4build3) en un contenedor, con dos programas de consola de Windows: busybox-w32 y un
programa de Rust para Windows. Los dos dieron en Wine lo mismo que en el Windows 10 de este
equipo. En una ejecución:

- **El volumen**: 25 procesos e hilos, 45 000 llamadas de 80 clases distintas, y 580 ficheros
  que pesan 206 MB. Arrancar un programa lanza también `wineserver` y, al empezar cada sesión,
  `wineboot --init`.
- **Lo que Hélix ya tiene** (N5 a N8): hilos, `futex`, `poll`, sockets con `SCM_RIGHTS`,
  señales con el `ucontext` de Linux y procesos.
- **Lo que le falta**:
  - escribir ficheros: el registro, y una carpeta para `wineserver`;
  - enlaces simbólicos, con `readlink` (el prefijo tiene `c:` → `../drive_c` y `z:` → `/`);
  - cambiar de carpeta (`chdir`, `fchdir`);
  - sockets `AF_UNIX` con nombre en una carpeta;
  - `MAP_SHARED` de ficheros;
  - pila alternativa para las señales (`sigaltstack`, `SA_ONSTACK`);
  - el registro GS de cada hilo (`ARCH_SET_GS`), donde Wine pone el bloque de hilo de Windows;
  - `/proc/self/exe`, para encontrarse a sí mismo;
  - un cerrojo de escritura (`F_SETLK`);
  - `clone` con `CLONE_VFORK`.
- **Lo que Wine lleva bien sin tener** (comprobado haciéndolo fallar a propósito): `epoll`, la
  afinidad de CPU, los atributos extendidos y `sysinfo`.
- **Choca con una regla de Hélix**: Wine pide 349 veces memoria escribible y ejecutable a la
  vez, al cargar cada DLL. Después pone a cada sección sus permisos, y solo una llamada deja
  algo así.

Wine va entero en N10. N9 trae lo que le falta, y lo comprueba contra Linux.

**Diseño**:

- **Ficheros escribibles**, en una capa en memoria del servidor `fs`, encima de helixfs (en el
  anillo 3, como N5):
  - crear, escribir (`write`, `pwrite`), truncar, renombrar y borrar;
  - carpetas, enlaces simbólicos (las rutas los siguen), permisos y `umask`;
  - un cerrojo de escritura por fichero.

  Lo escrito vive en memoria hasta apagar; guardarlo en el disco es de un hito posterior.
  helixfs pasa a la versión 1, que guarda enlaces simbólicos. Escribir obedece a la ley igual
  que leer.
- **La carpeta de cada proceso**: `chdir`, `fchdir` y `getcwd`. Las rutas relativas, y las de
  las llamadas `*at` con descriptor, parten de ella.
- **Sockets `AF_UNIX` con nombre** en la capa escribible, como un fichero más.
- **`MAP_SHARED` de un fichero**: los procesos que lo mapean ven las mismas páginas, y lo que
  uno escribe lo ve el otro, y `read`.
- **Señales**: `sigaltstack`, y `SA_ONSTACK` usa esa pila. Un manejador que cambia los
  registros del `ucontext` hace que el programa siga por donde le dicen.
- **GS**: `arch_prctl` con `ARCH_SET_GS` y `ARCH_GET_GS`, uno por hilo.
- **`/proc/self/exe` y `/proc/<pid>/exe`**: `readlink` da la ruta del programa.
- **`clone` con `CLONE_VM | CLONE_VFORK`**: lo usa `posix_spawn`.
- **W^X, también aquí, con permiso explícito para alternar.**
  - Ninguna página es escribible y ejecutable a la vez. Pedirlo sigue dando `EACCES`, como en
    N4.
  - La excepción es un programa al que el sistema le da explícitamente el permiso de
    alternar. A ese, la página se le da escribible. Al primer intento de ejecutarla pasa a
    ejecutable y deja de ser escribible, y al primer intento de escribirla, al revés.
  - Cada cambio se cuenta y lo ve el sistema inmune.
  - El permiso lo da una lista fija del núcleo, por ruta de programa. En N9 solo está
    `/usr/bin/linux-check-wx`, una copia de `linux-check` con otro nombre. En N10 se añade
    Wine.

**Los casos**, fijados ahora, como en N7: `sh -c GUION`, con el BusyBox de N4, `argv[0]` igual
a `sh`, el entorno de N4 y sin entrada estándar. Cada guion empieza en `/tmp`, vacía. En
Linux, `/tmp` es un `tmpfs`.

| Caso | Guion |
|---|---|
| 1 | `echo hola > a; echo adiós >> a; cat a; wc -c a` |
| 2 | `mkdir -p d/e/f; touch d/e/f/x d/y; ls -R d` |
| 3 | `seq 1 20000 > n; sha256sum n; mv n m; ls; rm m; ls; echo fin` |
| 4 | `ln -s ../a d/l 2>&1; echo uno > a; mkdir d; ln -s ../a d/l; readlink d/l; cat d/l; ls d; test -L d/l && echo enlace` |
| 5 | `mkdir w; cd w; pwd; echo dentro > f; cd ..; cat w/f; cd /tmp/w && pwd` |
| 6 | `cp /disk/etc/os-release o; sha256sum o /disk/etc/os-release; cmp o /disk/etc/os-release && echo iguales` |
| 7 | `echo 1 > p; chmod 600 p; stat -c '%a %s' p; truncate -s 3 p 2>&1; stat -c '%s' p; rm p; cat p 2>&1; echo $?` |
| 8 | `/usr/bin/linux-check shared` |
| 9 | `/usr/bin/linux-check altstack` |
| 10 | `/usr/bin/linux-check gs` |
| 11 | `/usr/bin/linux-check unixpath` |
| 12 | `/usr/bin/linux-check spawn` |

Los modos nuevos de `linux-check` dicen, en una línea por prueba, lo que hicieron, sin números
de proceso, direcciones ni tiempos:

- `shared`: dos procesos mapean el mismo fichero con `MAP_SHARED`. Uno escribe y el otro lo
  ve, en el mapa y con `read`.
- `altstack`: un `SIGSEGV` atendido en la pila alternativa (el manejador comprueba que está en
  ella). El manejador cambia el `rip` del `ucontext` para saltarse la instrucción que falló, y
  el programa sigue.
- `gs`: `ARCH_SET_GS` en dos hilos, cada uno con su valor. Cada uno lee el suyo con `%gs:0` y
  con `ARCH_GET_GS`.
- `unixpath`: un servidor `AF_UNIX` con nombre en `/tmp` atiende a 3 clientes. Un segundo
  `bind` da `EADDRINUSE`, y borrado el nombre, `connect` da `ENOENT`.
- `spawn`: `std::process::Command` (con `posix_spawn` y `CLONE_VFORK` en musl) lanza
  `/usr/bin/linux-check` con argumentos y recoge su salida y su código.
- `procexe` (solo en Hélix, porque las rutas difieren): `readlink("/proc/self/exe")` da
  `/usr/bin/linux-check`.
- `lock` (en el caso 8): `F_SETLK` de escritura sobre un fichero. Otro proceso que lo pide
  recibe `EAGAIN`.

En QEMU con OVMF, **en 3 arranques seguidos**, y N1 a N8 (y las mejoras 5 y 6) se siguen
cumpliendo:

| # | Criterio |
|---|---|
| N9.1 | **Lo mismo que Linux.** En los 12 casos, la misma salida estándar, el mismo error y el mismo código, byte a byte, que en Linux 6.8 con el mismo árbol |
| N9.2 | **Ficheros fuera del núcleo.** Lo que se escribe lo guarda el servidor `fs`, en el anillo 3: el núcleo no tiene código de ficheros (N1.6). `linux-check procexe` da su propia ruta |
| N9.3 | **Ningún permiso de más.** (a) Con «sh cannot write /tmp/secreto», `echo x > /tmp/secreto` recibe `EACCES` y el bloqueo queda anotado, mientras `/tmp/otro` sí se escribe. (b) `linux-check wx` sigue dando `EACCES`, como en N4. (c) `linux-check-wx wxflip`, con permiso de alternar: escribe código en una página pedida escribible y ejecutable, la ejecuta, vuelve a escribirla y la ejecuta otra vez. En cada momento, la página es escribible o ejecutable, nunca las dos: el núcleo lo comprueba en cada cambio, y cuenta 3. (d) El mismo `wxflip` desde `linux-check`, sin permiso: `EACCES` |
| N9.4 | **Salud.** 1000 veces crear, escribir 64 KiB, leer y borrar un fichero en `/tmp` dejan los marcos y el montón libres como al principio, también los del servidor `fs` |
| N9.5 | **Medido**, en la misma máquina emulada, en Hélix y en Linux: crear, escribir 1 MiB, leer y borrar un fichero en `/tmp` (media de 100); y una señal con su manejador, ida y vuelta (`kill` a sí mismo, 10 000) |

N1.6 sigue: en el anillo 0 no entra código de fuera, ni de disco o ficheros, ni de red.

**Lo que N9 no cubre, y se dice**:
- Guardar en el disco lo escrito: se pierde al apagar.
- `epoll`, `eventfd`, `signalfd` y `timerfd`. Wine sigue sin ellos.
- Copia en escritura de los ficheros `MAP_PRIVATE` escribibles: se copian enteros al mapearlos.
- La red: N12.

**Resultado (2026-11-02): cumplido**, los cinco criterios en **3 de 3 arranques**, y N1 a N8 (y
las mejoras 5 y 6) se siguen cumpliendo en los tres. Lo comprueba `bash kernel/run.sh`. Los brutos
están en [`evidence/nucleo-n9/`](evidence/nucleo-n9/). Las 12 líneas de Linux están en
`files-linux.txt`, idénticas byte a byte a las de cada arranque de Hélix.

| # | Resultado |
|---|---|
| N9.1 | ✓ **Los 12 casos dan en Hélix lo mismo que en Linux 6.8, byte a byte, en los 3 arranques**: crear, añadir, copiar, renombrar, truncar y borrar ficheros en `/tmp`, carpetas anidadas, `ls -R`, enlaces simbólicos (y el `ENOENT` de uno en una carpeta que no existe), `cd` y `pwd`, permisos con `chmod` y `stat`. Y las 26 pruebas de `linux-check`: `MAP_SHARED` entre dos procesos y el cerrojo de `F_SETLK`, la pila alternativa, GS en dos hilos, el servidor `AF_UNIX` con nombre en `/tmp` y `posix_spawn` (que hizo 3 `clone` con `CLONE_VM \| CLONE_VFORK`) |
| N9.2 | ✓ Tras `echo hola > /tmp/fuera`, el núcleo pide el fichero al servidor `fs` y le llega `hola\n`, con el inodo 0x100000004: de la capa escribible, que vive en la memoria del servidor, en el anillo 3. La capa pasa de 0 nodos y 0 páginas a 1 y 1. En el anillo 0 no hay código de ficheros (N1.6). `linux-check procexe` da `/usr/bin/linux-check` |
| N9.3 | ✓ (a) Con «sh cannot write /tmp/secreto», `sh` dice «can't create /tmp/secreto: Permission denied» (`EACCES`), `$?` es 1, el bloqueo queda anotado (1), y `/tmp/otro` se escribe y se lee. (b) `linux-check wx` termina con 0, como en N4. (c) `linux-check-wx wxflip` escribe código, lo ejecuta (da 1), lo reescribe y lo ejecuta otra vez (da 2). El núcleo cambió la página **3 veces**, y tras **ninguna** quedó escribible y ejecutable a la vez. (d) `linux-check wxflip`, sin permiso: `EACCES`, y termina con 2 |
| N9.4 | ✓ `linux-check churn 1000`: las 1000 veces leen lo mismo que escribieron. Marcos libres 249 554 → 249 554 y montón 16 415 680 → 16 415 680 bytes en los tres arranques. La memoria del servidor `fs`, su montón incluido, sale de esos marcos: si creciera, bajarían. Su capa (páginas, nodos, handles abiertos, nombres y *whiteouts*) queda en [0, 0, 0, 0, 0], como antes. Ninguna tarea de Linux viva ni sin recoger |
| N9.5 | ✓ En la misma máquina emulada (abajo) |

| Medido | Hélix (3 arranques) | Linux 6.8 |
|---|---|---|
| Crear, escribir 1 MiB, leer y borrar un fichero en `/tmp` (media de 100) | 102 – 112 millones de ciclos | 60,5 millones |
| Una señal a sí mismo y su manejador, ida y vuelta (`kill`, 10 000) | 27 893 – 28 835 ciclos | 198 144 |

El núcleo tiene ya **12 599 líneas** de Rust, 1942 de ellas pruebas de arranque (11 294 en N8).
El servidor de ficheros pasa de 529 a 1350 líneas, y los programas de Hélix tienen un montón
propio (`helix-user/src/heap.rs`, 121 líneas), sobre una llamada nueva, `memory`, que da páginas
a cero. Lo nuevo del núcleo:
- en `linux.rs`, escribir, los nombres del árbol, `umask`, `MAP_SHARED` de la capa y W^X con
  permiso de alternar;
- en `signals.rs`, la pila alternativa y los fallos que llegan como señal;
- en `sockets.rs`, los nombres en una carpeta;
- en `processes.rs`, `CLONE_VFORK` y `/proc/self/exe`.

En el anillo 0 siguen solo los 4 paquetes del repositorio, y nada de red.

**Cómo hay que leer N9.5**:

- **Escribir y leer un fichero cuesta en Hélix 1,7-1,8 veces lo que en Linux.** Cada `write` lleva
  como mucho 64 KiB al servidor (una ranura), así que un MiB son 16 peticiones de ida y 16 de
  vuelta, y cada byte se copia tres veces: del programa al núcleo, a la ranura y a las páginas del
  servidor. Linux escribe en su caché de páginas en el sitio. **Es lo primero que mejorar** cuando
  haga falta: prestar las páginas del programa al servidor, como ya hace `READ_INTO`.
- **Una señal cuesta en Hélix 7 veces menos.** En Linux pasa por mucho más código, y bajo
  emulación cada instrucción cuesta igual. **La proporción no tiene por qué ser la misma en una
  máquina de verdad**, y no se ha medido allí.
- El camino de las llamadas no cambió: la llamada vacía de Hélix da 620-636 ciclos (N8, 597-614) y
  `getppid` en `linux-check` 641-752 (N8, 650-662). El arranque 3, el de 752, fue más lento en
  todo: lanzar `busybox true` le costó 3,3 millones de ciclos, frente a 2,8 y 2,9 en los otros dos.

**Lo que destapó**:

1. **El `sh` de BusyBox ejecuta casi todos sus comandos volviéndose a ejecutar** (`execve` de
   `/proc/self/exe`, con el nombre del comando en `argv[0]`). Se vio trazándolo en Linux antes de
   escribir el código. El núcleo cambia esa ruta por la del programa del proceso, y un fichero de
   arranque no tiene ruta. Por eso los casos corren `/bin/sh` del disco: un enlace al mismo
   BusyBox de N4, que el disco lleva también en `/usr/bin/busybox` (con el mismo SHA-256 que el
   fichero de arranque). Así la ley ve el programa como `sh`, que es lo que dice N9.3 (a). En Linux,
   BusyBox necesita `/proc` montado: `linux-bench` lo monta antes de los casos de N9.
2. **`linux-check` se probó primero en Linux**, y allí salió un fallo suyo: contaba 6 líneas en la
   salida de su modo normal, que tiene 7.
3. **La primera pasada dio 10 de 12 casos iguales a Linux**, y los otros dos destaparon dos huecos
   de la personalidad:
   - Un fallo de página paraba el programa aunque tuviera manejador de `SIGSEGV`: los fallos no
     llegaban como señal. Ahora llegan (#PF, #GP, #UD y #DE), con `si_addr` y con `err`, `trapno` y
     `cr2` en el `ucontext`, como en Linux. Wine lo necesitará en N10. La biblioteca de Rust pone su
     propio manejador de `SIGSEGV`: un fallo de un programa de Rust pasa primero por él, que vuelve a
     poner la acción por defecto y repite la instrucción. Los casos de N2 y N4 que se paran a
     propósito se siguen parando igual.
   - El `Command` de Rust pone sus tuberías en modo no bloqueante con `ioctl(FIONBIO)`, y el núcleo
     daba `ENOTTY` a todo `ioctl`. Ahora tiene `FIONBIO`, `FIOCLEX` y `FIONCLEX`.
4. **N9.4 falló en esa pasada por 80 bytes, y el fallo era de la prueba.** Medía el montón con la
   salida del programa aún guardada (76 bytes, en un bloque de 80). Ahora la copia a la pila antes
   de medir. El criterio no cambió.
5. **En esa misma pasada, el caso 5 de N7 no dio lo mismo**: Linux escribió «Terminated» y Hélix
   no. Es la carrera que ya se describe en N7, la del lado de Linux, y en las dos pasadas siguientes
   no volvió.
6. Un comentario nuevo de `kernel/run.sh` con un apóstrofo («N4's») cortaba el guion entre comillas
   simples que corre en el contenedor.

**Lo que N9 aún no tiene**:

- Además de lo que ya no cubría: un datagrama a un socket con nombre en una carpeta (`sendto` a una
  ruta) da `ENOENT`.
- `renameat2` con opciones (`RENAME_NOREPLACE` y las demás) da `EINVAL`.
- Las fechas: todo lleva la del disco (2026-11-02), y `utimensat` no cambia nada.
- Los permisos se guardan y se leen, pero solo `access` los mira: todo proceso es el dueño (1000).
- `F_SETLKW` no espera (da `EAGAIN`), y los cerrojos son de fichero entero.
- Un `MAP_SHARED` de más de 32 MiB de una vez da `ENOMEM`.
- `sendfile` sigue dando `ENOSYS`, y BusyBox lee y escribe.
- El núcleo quita `..` de las rutas sin mirar los enlaces, y el servidor los sigue después. Con una
  carpeta que es un enlace, `enlace/..` no da lo mismo que en Linux.


## Hito N10 · Windows: programas de consola de Windows, sin tocar, sobre Wine (fijado el 2026-11-02, antes de construirlo)

En N10 corren en el núcleo de Hélix programas de Windows que no son nuestros, sin tocar. La capa de
Windows es Wine 9.0, el de Ubuntu 24.04. Wine no es de Hélix, igual que no lo es BusyBox: es la forma
de que los programas de Windows corran ya sobre el núcleo propio, como programas de Linux sobre su
personalidad (N4 a N9). Una capa de Windows propia, sin Wine, es de un hito posterior. **Linux no
entra en esto más que de dos formas, y se dice**: es la vara de medir (Wine en Linux 6.8, en la
misma máquina emulada) y la herramienta del ordenador de desarrollo que hace el prefijo de Wine una
vez (abajo).

**Antes de fijarlo se probó todo en Linux** (`lab/wine/n10.sh`, en un contenedor; los brutos en
[`evidence/nucleo-n10/research/`](evidence/nucleo-n10/research/)):

- **Los 12 casos de abajo dan lo mismo en el Windows 10 de esta máquina** (Windows 10 Pro, compilación
  19045; Intel Core i7-8700) **y en Wine en Linux**, byte a byte. La salida de Windows 10 queda fijada
  ya en [`kernel/windows10.txt`](../kernel/windows10.txt).
- Wine en Linux se trazó con `strace` en los 12 casos, y con eso se hizo **el árbol más pequeño en el
  que encuentra todo lo que encontró** (`lab/wine/mintree.py`): 331 ficheros y enlaces, 231 MiB, con
  el prefijo de Wine (su unidad `C:`) dentro.
- **En ese árbol, como en el disco de Hélix**, sin `/proc` (salvo `/proc/self/exe`, que Hélix sí da),
  sin `/sys` y sin `/dev` (salvo `/dev/null`), **los 12 casos siguen dando lo mismo que en Windows
  10**.
- **También haciendo fallar con `ENOSYS` 26 llamadas que Hélix no tiene**: `epoll`, `eventfd`,
  `timerfd`, `signalfd`, `statfs`, `fstatfs`, `prctl`, `memfd_create`, `sendfile`, `statx`, `clone3`,
  `inotify`, los atributos extendidos y otras.
- Los ficheros de ese árbol salen de **45 paquetes de Ubuntu 24.04**: `wine64` y `libwine`
  (9.0~repack-4build3), la glibc de N6 (`libc6` 2.39-0ubuntu8.9, la misma) y las bibliotecas que
  Wine carga (`freetype`, `fontconfig`, `gnutls`, `unwind`…), y las fuentes y la configuración de
  `fontconfig` que lee.
- Salieron dos cosas que el núcleo no tiene:
  - `/usr/lib/wine/wineserver` es **un guion** (`#!/bin/sh`), y `wine64` lo ejecuta para arrancar el
    servidor;
  - el `wine64` de Ubuntu pide primero `wine64-preloader`, que el paquete no trae (`ENOENT`), y sigue
    sin él.

**Diseño**:

- **El árbol de Wine, en el disco.**
  - Los ficheros que usan los casos (`evidence/nucleo-n10/research/tree.txt`), sacados de sus 45
    paquetes, fijados con su SHA-256 como en N6.
  - El prefijo (`/wine/pfx`) lo hace una vez el `wineboot` de ese mismo Wine en el ordenador de
    desarrollo, y va igual al disco de Hélix y al initramfs de Linux.
  - El usuario es `helix`, el 1000, con su casa en `/wine` (`/etc/passwd` del árbol).
- **helixfs guarda una sola vez lo que es igual**: dos inodos con el mismo SHA-256 comparten sus
  bloques. Los DLL del prefijo son copias de los de Wine.
- **Guiones**: `execve` de un fichero que empieza por `#!` ejecuta su intérprete con el guion, como
  `binfmt_script` en Linux (un nivel).
- **W^X**: `/usr/lib/wine/wine64` entra en la lista de los programas que pueden alternar
  (`linux::MAY_ALTERNATE`, N9). Ninguno más.
- Lo que Wine pida y la personalidad no tenga se añade a la personalidad, y se dice en el resultado.
- **Una sesión de Wine**: `wineserver -p` (el servidor, que se queda), un calentamiento
  (`windows-check.exe child`, que arranca los servicios de la sesión), los casos uno tras otro, y
  `wineserver -k`.

**Los casos**, fijados ahora (`kernel/windows-cases.rs`):
- cada uno, `wine64 PROGRAMA ARGUMENTOS`;
- como el usuario 1000, en `/w/run` (en el disco, con `f.txt`: «hola Hélix» y un salto de línea, 12
  bytes);
- con el entorno `HOME=/wine`, `PATH=/bin`, `WINEPREFIX=/wine/pfx`, `WINEDEBUG=-all` y
  `HELIX_CASO=nueve`;
- y sin entrada estándar, salvo el caso 1 («uno dos tres», salto, «cuatro», salto).

`windows-check` es un programa de Rust para Windows (`kernel/windows-check`,
`x86_64-pc-windows-gnu`, sin nada de Hélix ni de Wine). BusyBox es busybox-w32 FRP-6354 (de
frippery.org, con su SHA-256 fijado).

| Caso | Programa y argumentos | Lo que hace |
|---|---|---|
| 1 | `windows-check.exe uno "dos tres"` | Argumentos, entorno, entrada, 4 hilos, coma flotante, crear, leer, renombrar y borrar un fichero, una carpeta, un fichero que no existe, y un proceso hijo (`CreateProcess`) |
| 2 | `busybox.exe sha256sum f.txt` | |
| 3 | `busybox.exe sh -c "echo hola \| tr a-z A-Z"` | Una tubería entre dos procesos de Windows |
| 4 | `busybox.exe sh -c "seq 1 5 \| wc -l"` | |
| 5 | `busybox.exe ls` | |
| 6 | `busybox.exe printf "%s %d %x\n" texto 42 255` | |
| 7 | `busybox.exe sh -c "mkdir d; echo uno > d/a; cat d/a; rm -r d; echo $?"` | |
| 8 | `busybox.exe expr 6 + 36` | |
| 9 | `busybox.exe sh -c "x=$(echo dentro); echo fuera: $x"` | |
| 10 | `busybox.exe wc -c f.txt` | |
| 11 | `busybox.exe sh -c "for i in 1 2 3; do echo $i; done \| sort -r"` | |
| 12 | `busybox.exe cat nada` | Un error, y su código |

En QEMU con OVMF, **en 3 arranques seguidos**, y N1 a N9 (y las mejoras 5 y 6) se siguen
cumpliendo:

| # | Criterio |
|---|---|
| N10.1 | **Lo mismo que Windows.** En los 12 casos, la misma salida estándar, el mismo error y el mismo código, byte a byte, que en Windows 10 (`kernel/windows10.txt`) y que Wine en Linux 6.8 con el mismo árbol |
| N10.2 | **Windows, fuera del núcleo y sin tocar.** Los ficheros de Wine y de sus bibliotecas son los de sus paquetes (SHA-256 comprobados), y corren en el anillo 3 como programas de Linux. En el núcleo no entra código de Windows ni de Wine (N1.6) |
| N10.3 | **Ningún permiso de más.** (a) Con «wineserver64 cannot read /disk/etc/os-release», `busybox.exe cat /disk/etc/os-release` no puede leerlo, y el bloqueo queda anotado. (b) Wine pide memoria escribible y ejecutable a la vez y la recibe con el permiso de alternar (N9): el núcleo cuenta cuántas veces, y en ningún momento queda una página escribible y ejecutable a la vez. `linux-check wx` sigue dando `EACCES`. (c) Un programa de Windows que no para (`busybox.exe sh -c "while true; do echo x; done"`), congelado, no hace ni una llamada más en 50 tics |
| N10.4 | **Salud.** Dos sesiones enteras (el servidor, el calentamiento, los 12 casos y `wineserver -k`): tras la segunda, los marcos libres, el montón y la capa del servidor `fs` están como tras la primera, y no queda ninguna tarea de Linux |
| N10.5 | **Medido**, en la misma máquina emulada, en Hélix y en Linux: empezar la sesión (el servidor y el calentamiento) y cada caso. Y, de verdad, cada caso en el Windows 10 de esta máquina (no se compara: es otra máquina) |

N1.6 sigue: en el anillo 0 no entra código de fuera, ni de Windows, ni de Wine, ni de disco o
ficheros, ni de red.

**N10.3 cambió el 2026-11-02, antes de la medición final**, con el permiso de Marcos y en un commit
aparte. Se vio en los arranques de desarrollo, cuando los 12 casos ya daban lo mismo que Windows 10.
Antes decía: «(a) Con "wine64 cannot read /disk/etc/os-release" […]. (b) Las páginas de Wine alternan
entre escribibles y ejecutables (N9): el núcleo cuenta los cambios, y tras ninguno queda una página
escribible y ejecutable a la vez». Fallaba por dos supuestos equivocados sobre Wine:

- **(a)** En Wine no abre los ficheros el programa de Windows (el proceso `wine64`), sino
  `wineserver64` en su nombre, que le pasa el descriptor por un socket. La regla sobre `wine64` no
  bloqueaba nada. Ahora apunta a quien abre: la ley alcanza a todos los programas de Windows a la
  vez, no a uno solo (se dice en lo que no cubre).
- **(b)** Wine pide memoria escribible y ejecutable al cargar cada DLL, pero después pone a cada
  sección sus permisos y nunca ejecuta una página mientras es escribible. El núcleo contó 0 cambios:
  W^X se cumple sin que haga falta alternar. Ahora se exige lo que de verdad protege: que lo pida y
  se le dé con el permiso, y que ninguna página sea nunca las dos cosas.

**Lo que N10 no cubre, y se dice**:
- Una ley para un solo programa de Windows: en Wine, los ficheros los abre `wineserver64` para
  todos.
- Programas con ventanas: necesitan pantalla (N12).
- Programas de Windows de 32 bits (WoW64), .NET y los instaladores (`msiexec`).
- Hacer el prefijo en Hélix: `wineboot --init` escribe 690 MB, y la capa escribible vive en memoria
  (N9).
- La red: N12.

**Resultado (2026-11-02): cumplido**, los cinco criterios en **3 de 3 arranques**, y N1 a N9 (y
las mejoras 5 y 6) se siguen cumpliendo en los tres. Lo comprueba `bash kernel/run.sh`. Los brutos
están en [`evidence/nucleo-n10/`](evidence/nucleo-n10/). Las 12 líneas de Wine en Linux están en
`windows-linux.txt`, y las de Windows 10 en `kernel/windows10.txt`: las tres fuentes dan lo mismo,
byte a byte, en cada arranque.

| # | Resultado |
|---|---|
| N10.1 | ✓ **Los 12 programas de Windows dan en Hélix lo mismo que en Windows 10 y que Wine en Linux 6.8, byte a byte, en los 3 arranques**: `windows-check.exe` (argumentos, entorno, entrada, 4 hilos, coma flotante, ficheros, carpetas, un error de fichero y un proceso hijo con `CreateProcess`) y once usos de busybox-w32, con tuberías entre procesos de Windows, una carpeta que se crea y se borra, y un error con su código |
| N10.2 | ✓ Tras el calentamiento, la sesión son 25-30 tareas de Linux en el anillo 3: un `wineserver64` y 24-29 `wine64` (los servicios de la sesión, que Wine arranca él solo). Los 183 ficheros de Wine y de sus bibliotecas son los de sus 44 paquetes, cada uno con su SHA-256 comprobado (`kernel/wine-files.txt`); el prefijo, el que hizo `wineboot` (`kernel/wine-prefix.txt`). En el anillo 0 siguen solo los 4 paquetes del repositorio (N1.6) |
| N10.3 | ✓ (a) Con «wineserver64 cannot read /disk/etc/os-release», `busybox.exe cat` dice «can't open '/disk/etc/os-release': Permission denied», termina con 1 y el bloqueo queda anotado (1). (b) Wine pidió **1204-1206 veces** memoria escribible y ejecutable a la vez, y la recibió con el permiso de alternar. El núcleo no tuvo que cambiar ninguna página, y **ninguna** fue nunca las dos cosas. `linux-check wx` sigue dando `EACCES` (termina con 0). (c) El `sh` de busybox-w32 en un bucle sin fin, congelado: 3756-3808 llamadas antes, las mismas 50 tics después |
| N10.4 | ✓ Tras la segunda sesión entera, todo está como tras la primera: los marcos libres (217 783-217 784, igual en cada arranque), el montón (14 431 424 bytes) y la capa del servidor `fs` (439 páginas, 19 nodos, 0 handles, 19 nombres y 3 *whiteouts*: lo que el prefijo escribe en cada sesión). No queda ninguna tarea de Linux tras ninguna de las dos |
| N10.5 | ✓ En la misma máquina emulada, y en el Windows 10 de esta máquina (abajo) |

| Medido, en millones de ciclos | Hélix (3 arranques, las dos sesiones) | Linux 6.8 | Windows 10, de verdad (mediana de 20) |
|---|---|---|---|
| Empezar la sesión, la primera vez | 142 347 – 159 930 | 35 953 | |
| Empezar la sesión, la segunda vez | 102 181 – 114 156 | | |
| Caso 1, `windows-check.exe` | 9 604 – 10 501 | 4 799 | 31,1 ms |
| Caso 2, `sha256sum` | 11 803 – 13 126 | 3 333 | 94,8 ms |
| Caso 3, `sh` con una tubería | 39 994 – 43 015 | 10 353 | 62,5 ms |
| Caso 4, `sh` con una tubería | 40 173 – 44 414 | 10 347 | 62,8 ms |
| Caso 5, `ls` | 12 019 – 12 646 | 3 128 | 14,8 ms |
| Caso 6, `printf` | 11 695 – 13 140 | 3 002 | 12,8 ms |
| Caso 7, `sh` con cinco comandos | 45 861 – 50 730 | 11 039 | 75,7 ms |
| Caso 8, `expr` | 11 655 – 13 255 | 3 114 | 12,7 ms |
| Caso 9, `sh` con `$( )` | 23 128 – 25 151 | 6 089 | 55,7 ms |
| Caso 10, `wc` | 11 394 – 12 935 | 3 108 | 12,9 ms |
| Caso 11, `sh` con una tubería | 39 243 – 45 519 | 11 053 | 62,1 ms |
| Caso 12, `cat` de un fichero que no existe | 11 442 – 12 870 | 3 080 | 12,8 ms |

El núcleo tiene ya **13 257 líneas** de Rust, 2218 de ellas pruebas de arranque (12 599 en N9). El
servidor de ficheros sigue en 1360. Lo nuevo del núcleo:
- en `linux.rs`, lecturas y escrituras enteras, `mincore`, los enlaces de `/proc`, `mmap`,
  `mprotect` y `munmap` por rangos, y la ley sobre la ruta resuelta;
- en `task.rs`, los guiones (`#!`);
- `trace.rs`, solo para el desarrollo (la *feature* `trace`, que ningún arranque que cuenta lleva):
  cada llamada que le falla a Wine y cada fallo suyo, por el puerto serie.

**Cómo hay que leer N10.5**:

- **Un programa de Windows cuesta en Hélix unas 4 veces lo que en Linux** (de 3,5 a 4,6 veces; el
  caso 1, 2 veces), y empezar la sesión, de 2,8 a 4,5 veces. Los programas de Linux de N6 y N7
  cuestan lo mismo que en Linux (`/usr/bin/true`, 98 millones de ciclos en Hélix y 91 en Linux), así
  que se va en algo que Wine hace mucho y los demás no. **No se ha medido en qué.** Lo que se sabe:
  Wine lee las secciones de cada DLL con `pread`, y leer un fichero cuesta en Hélix 1,9 veces lo que
  en Linux (N9.5); y cada proceso de Windows habla con `wineserver64` por un socket en cada paso. Es
  lo primero que mirar cuando haga falta.
- **La primera sesión es más cara** porque la mejora 6 guarda las páginas de los ficheros que se
  leen: en la segunda ya están en la memoria. En Linux todo el árbol está en el initramfs, en la
  memoria, desde el principio.
- **Windows 10 no se compara**: es otra máquina (Intel Core i7-8700 de verdad, sin emular), y cada
  caso es un proceso nativo de Windows, sin Wine. Se midió para tener la cifra, mientras el
  ordenador emulaba Hélix en QEMU.
- El Linux de la vara de medir arranca ahora sin SMAP (abajo), y sus cifras de los hitos anteriores
  se movieron un poco: un fichero de 1 MiB, 55,5 millones de ciclos (60,5 en N9); una señal, 173 866
  (198 144 en N9). Las de Hélix no cambiaron: el fichero 104-107 millones, la señal 28 572-29 232, la
  llamada vacía 593-674 ciclos.

**Lo que destapó**:

1. **Wine lee cada sección de un DLL con un solo `pread`, y lo que le llega lo toma por todo.**
   Hélix daba como mucho 64 KiB por lectura (una ranura): el resto del código se quedaba a cero, y el
   manejador de Wine caía al escribir en `0x6db0`. Ahora una lectura o escritura de un fichero del
   disco va en peticiones de 64 KiB, una tras otra, hasta acabar, como en Linux.
2. **Wine se busca a sí mismo** con `realpath` de `/proc/self/exe` para encontrar `ntdll.so`, y
   `realpath` lee cada enlace del camino. La personalidad da ahora `/proc/self`,
   `/proc/thread-self` y `/proc/<pid>/exe` como enlaces, y `/proc` y `/proc/<pid>` como carpetas.
3. **`wineserver` es un guion** (`#!/bin/sh`), como se vio en Linux: `execve` ejecuta su intérprete.
   La primera versión miraba la primera línea por la ventana de carga del núcleo y no la cerraba
   antes de seguir: el núcleo se paraba con «already mapped».
4. **`wineserver64` vigila más de 64 descriptores** con `poll`, y Hélix daba `EINVAL` a partir de 64:
   el servidor giraba sin fin. Ahora, hasta 1024.
5. Wine mira con `mincore` qué páginas de su espacio existen, reserva zonas grandes y luego mapea,
   protege y libera trozos que cruzan varias. `mmap`, `mprotect` y `munmap` trabajan ahora por
   rangos, como Linux (`MAP_FIXED_NOREPLACE` encima de la pila da `EEXIST`).
6. **La ley miraba la ruta tal como se pedía**, y Wine abre los ficheros por `dosdevices/z:`, un
   enlace a `/`. Ahora `fs` devuelve, tras los atributos de OPEN y CREATE, la ruta con los enlaces
   seguidos, y la ley mira también esa. Y quien abre no es `wine64` sino `wineserver64`, en nombre
   del programa: por eso cambió N10.3 (arriba).
7. **N6.4 dejó de cumplirse** en un arranque de desarrollo: el árbol de Wine traía otra copia de la
   glibc, y la regla «cat cannot read /lib/x86_64-linux-gnu/libc.so.6» ya no tapaba la que el
   cargador abría. La glibc y su cargador están ahora una sola vez en el disco, los de N6.
8. **`zlib1.dll` no está en ningún paquete**: lo hace el `postinst` de `libwine` con el de
   `libz-mingw-w64`. `kernel/wine-tree.sh` lo repite.
9. **El Linux de la vara de medir mataba los procesos de Wine** con un oops («supervisor read access
   in user mode») en el `iretq` con el que Wine vuelve de sus llamadas en el anillo 3. QEMU (TCG)
   toma esas lecturas de pila por del núcleo, y con SMAP Linux las mata. Linux 6.8 ya no acepta
   `nosmap` en x86: lo ignora sin decir nada, y el primer arreglo no sirvió. Ahora la CPU emulada de
   Linux va sin SMAP (`-cpu max,-smap`). Hélix no activa SMAP.
10. **Dos fallos de las pruebas, no de Hélix.** N10.4 falló por 128 bytes: la lista de los casos de
    la segunda sesión crecía mientras se medía el montón. Ahora se reserva antes. Y dos
    `kernel/run.sh` a la vez en la misma copia mezclaron sus registros y su disco: un error de uso,
    que queda en `AGENTS.md`.

**Nota** (2026-11-21, en la pasada final de la cuarta y la quinta tanda, `docs/ampliacion.md`; los
criterios no cambian). N10.1 dijo que no por el lado de Linux: Wine falló allí en los 12 casos
(«wine: error closing wineserver tmpdir file»), y Hélix dio los 12 de Windows 10. Con W2, el árbol
de Wine del disco creció, y su archivo (`disk.cpio`) pasó a 440 MB: el Linux de la vara de medir,
con 1 GiB, no pudo desempaquetarlo («Initramfs unpacking failed: write error», al principio de
`kernel/out/linux.log») y le faltaban ficheros. `kernel/linux-bench/boot.sh` le da ahora 2 GiB. En
la segunda pasada (`addff10`), los 12 casos, iguales a Linux 6.8 y a Windows 10.

**Lo que N10 aún no tiene**:

- Además de lo que ya no cubría: lo que Wine escribe en su prefijo (439 páginas por sesión) vive en
  la capa de la memoria y se pierde al apagar, como todo lo escrito hasta la mejora 7.
- Las 26 llamadas que Hélix no tiene siguen dando `ENOSYS` (`epoll`, `eventfd`, `statx` y las
  demás). Wine se las arregla sin ellas, pero no es el mismo camino que en Linux.
- Se ha medido cuánto cuesta un programa de Windows, no en qué se va.


## Hito N11 · lo mejor de macOS (1): el sistema sellado (fijado el 2026-11-02, antes de construirlo)

De macOS, Hélix toma sus ideas, no sus programas (decidido el 2026-11-02, en la sección de la
unificación). La primera, la de macOS 11 en adelante, es **el sistema sellado**. Son tres piezas:

- **El volumen del sistema, sellado** (*signed system volume*). Cada fichero del sistema tiene su
  hash en un árbol de Merkle, y la raíz (el sello) va firmada. El arranque comprueba el sello, y el
  núcleo comprueba cada fichero al leerlo: un byte cambiado da un error, no un dato.
- **El sistema no se cambia** (SIP). El volumen del sistema es de solo lectura, también para root.
  Lo que se escribe va a sitios de datos (`/Users`, `/private/var`…), que lista el propio sistema
  (`/usr/share/firmlinks`).
- **Solo corre lo de confianza** (Gatekeeper y la caché de confianza). Los programas del sistema
  van en una lista de hashes que lleva el núcleo; lo que llega de fuera no corre sin más.

**helixfs ya es un árbol de Merkle.** Cada inodo guarda el SHA-256 de su contenido, las carpetas
también son contenido, y el superbloque guarda el SHA-256 de la tabla de inodos. Ese último
SHA-256 es la raíz del disco entero: cualquier cambio la cambia, aunque se rehagan los SHA-256 de
debajo. Es el sello.

**Diseño**:

- **El sello va dentro del núcleo.** `kernel/run.sh` hace antes el disco y compila el núcleo con
  su sello (`HELIX_SEAL`). El cargador lleva el núcleo dentro: cuando se firme el cargador (Secure
  Boot, más adelante), el sello irá firmado con él.
- **Un núcleo sin sello arranca cualquier disco**, como hasta N10. Es el de la cadena de la mejora
  7, cuyo disco cambia en cada arranque.
- **`fs` comprueba el sello al empezar.** El núcleo se lo da, y si la tabla del disco no es la del
  sello, `fs` no sirve el disco y dice por qué: no corre ningún programa del disco.
- **Y cada fichero al leerlo.** La primera vez que lee un fichero, una carpeta o un enlace del
  disco, `fs` lo lee entero y lo compara con el SHA-256 de su inodo. Si no cuadra, ese inodo da
  `EIO` desde entonces, y el núcleo lo anota, con la ruta. Lo que cuadra no se vuelve a
  comprobar.
- **El sistema no se cambia.** Con sello, solo se escribe en los sitios de datos, que lista el
  propio disco sellado en `/etc/helix/data`: `/tmp`, `/w` y `/wine`. Crear, escribir, truncar,
  borrar, renombrar, enlazar o cambiar permisos en cualquier otro sitio da `EROFS`, a todos los
  programas. Lo escrito en los sitios de datos va a la capa de la memoria, como en N9.
- **Solo corren los programas sellados.** Con sello, el núcleo no carga un programa que no está en
  el disco sellado (un fichero de la capa escribible): `execve` da `EACCES`, igual que su intérprete
  (`ld-linux`), y queda anotado. Lo mismo un `mmap` ejecutable de un fichero de la capa (una
  biblioteca), o un `mprotect` que lo haría ejecutable. Un guion de la capa sí corre: se ejecuta su
  intérprete, sellado, y el guion son datos, como con `sh guion`.
- Todo sigue en el anillo 3 salvo lo que ya estaba en el núcleo: `fs` comprueba el sello y los
  ficheros, y el núcleo solo mira de dónde viene el programa que carga (N1.6).

**Cómo se prueba**:

- **Los arranques normales**, 3 seguidos, con el disco sellado: N11.1, N11.4, N11.5 y N11.6, y N1
  a N10 (y las mejoras 5 y 6).
- **Dos arranques más**, cada uno con una copia del disco que el host cambia (`kernel/n11.sh`,
  después de los normales). Un fichero de arranque, `n11.boot`, dice cuál, y en ellos el núcleo
  solo hace la prueba de N11. Los ficheros cambiados no comparten bloques con ningún otro.
  - **T1**: un byte cambiado en medio de `/usr/bin/sort` y otro en `/disk/etc/os-release`, sin
    tocar nada más: sus SHA-256 ya no cuadran.
  - **T2**: un byte cambiado en medio de `/usr/bin/sort`, y rehechos hacia arriba el SHA-256 de
    su inodo, el de la tabla y el superbloque. Es un disco que cuadra por dentro, pero que no es
    el sellado.
- **La cadena de la mejora 7**, con un núcleo sin sello.

| # | Criterio |
|---|---|
| N11.1 | **El sello.** El núcleo lleva el sello de su disco, y es el SHA-256 de la tabla de inodos que calcula el host (`helixfs.py --check`, con su propio código). `fs` dice que el disco cuadra con él, y `VERIFY` da por buenos todos los ficheros |
| N11.2 | **Lo cambiado no se lee (T1).** `busybox cat /disk/etc/os-release` dice «Input/output error» (`EIO`) y termina con 1, y `/usr/bin/sort` no arranca: `execve` da `EIO`. `cat /disk/dir/a.txt` sigue dando lo de siempre. El núcleo anota los 2 ficheros, con su ruta |
| N11.3 | **Un disco que no es el sellado no arranca (T2).** `fs` no lo sirve y dice que no cuadra con el sello, y ningún programa del disco corre (`/usr/bin/true` no arranca). El núcleo sigue, y el arranque termina diciéndolo |
| N11.4 | **Solo corren los programas sellados.** (a) Con una copia de `/usr/bin/busybox` en `/tmp/bb` (`chmod 755`), `/tmp/bb echo hola` desde `sh` da «Permission denied» y 126, y queda anotado; `/usr/bin/busybox echo hola` da «hola». (b) Con una copia de la glibc en `/tmp/lib`, `LD_LIBRARY_PATH=/tmp/lib /usr/bin/true` no arranca (el cargador no puede mapear su código: 127), y queda anotado; sin `LD_LIBRARY_PATH`, termina con 0. (c) Un guion en `/tmp` (`#!/bin/sh`, `echo guion`) corre y dice «guion» |
| N11.5 | **El sistema no se cambia.** `echo x > /etc/passwd`, `rm /usr/bin/sort`, `mkdir /usr/nuevo`, `mv /disk/etc/os-release /disk/x`, `chmod 777 /usr/bin/sort` y `ln -s a /usr/l` dan «Read-only file system» (`EROFS`). Después, `/usr/bin/sort` y `/etc/passwd` tienen el SHA-256 de siempre, y nada de eso está en la capa. `echo x > /tmp/y` sí se escribe |
| N11.6 | **Medido**, en la misma máquina emulada: lo que cuesta comprobar (`VERIFY` del disco entero, en ciclos por MiB), y N6.6 (lanzar `/usr/bin/true`) y N10.5 (empezar la sesión de Wine, en frío) con sello, frente a N10 |

N1.6 sigue: en el anillo 0 no entra código de fuera, ni de disco o ficheros, ni de red.

**Lo que N11 no cubre, y se dice**:
- **La firma del sello.** Hasta que el cargador se firme (Secure Boot, con claves propias), el sello
  vale lo que vale la partición de arranque.
- **Aprobar un programa que no está sellado** (Gatekeeper, con el permiso de una persona): pide el
  canal de control y la pantalla (N12).
- **El disco de datos junto al sellado, a la vez** (el volumen de datos de macOS). La mejora 7
  escribe su disco con un núcleo sin sello.
- **Comprobar por partes.** `fs` lee y comprueba un fichero entero la primera vez, aunque se pida
  un trozo.
- **Poner al día el sistema.** Un disco nuevo pide un núcleo con su sello.
- **Un programa de Windows de la capa.** Wine lo carga como datos, así que corre (tampoco hay ley
  por programa de Windows, N10).
- **La ley.** Sigue siendo de prohibiciones: el sello no la cambia.

**Resultado (2026-11-03): cumplido**, los seis criterios: N11.1, N11.4, N11.5 y N11.6 en **3 de 3
arranques**, N11.2 y N11.3 en sus arranques T1 y T2, y N1 a N10 (y las mejoras 5 y 6) se siguen
cumpliendo en los tres, como la cadena de la mejora 7 con el núcleo sin sello. Lo comprueba `bash
kernel/run.sh`. Los brutos están en [`evidence/nucleo-n11/`](evidence/nucleo-n11/).

Una vez, N7.2 no dio lo mismo: Linux escribió «Terminated» en el caso 5 (`linux.log`), la carrera
del lado de Linux que ya describe N7. Los tres arranques de Hélix no lo escribieron. Se repitió solo
el arranque de Linux (`linux-otra-vez.log`), y todas sus líneas son las de los tres arranques de
Hélix, también las de Wine, iguales a las de Windows 10. Es la segunda vez en cuatro arranques de
Linux desde que su CPU emulada va sin SMAP y lleva un segundo disco (mejora 7): antes era en 3 de
16. No se ha medido si la carrera se volvió más probable.

| # | Resultado |
|---|---|
| N11.1 | ✓ El núcleo lleva el sello `af5021c1…fcaf7663`, y `helixfs.py --check`, leyendo la imagen con su propio código, da el mismo. `fs` dice «the disk matches the seal the kernel carries; data places: /tmp /w /wine», y `VERIFY` da por buenos los 273 ficheros |
| N11.2 | ✓ T1: `cat /disk/etc/os-release` dice «read error: Input/output error» y termina con 1, y `sh` dice «/usr/bin/sort: Input/output error» (126). `/disk/dir/a.txt` se lee como siempre. El núcleo anota los dos, con su ruta |
| N11.3 | ✓ T2: `fs` dice «this disk does not match the seal the kernel carries: it is not the sealed system» y termina. `/usr/bin/true` no arranca («the file server is not running»), y el núcleo sigue hasta el final del arranque |
| N11.4 | ✓ (a) `/tmp/bb echo hola`: «sh: /tmp/bb: Permission denied» y 126, 1 anotado; `/usr/bin/busybox echo hola`: «hola». (b) `LD_LIBRARY_PATH=/tmp/lib /usr/bin/true`: «error while loading shared libraries: libc.so.6: failed to map segment from shared object» y 127, 1 anotado; sin él, 0. (c) El guion de `/tmp` dice «guion» |
| N11.5 | ✓ Los 6 cambios del sistema dicen «Read-only file system». La capa queda como estaba, [439, 19, 0, 19, 3] (lo que escribió Wine en N10), y `/usr/bin/sort` y `/etc/passwd` tienen el SHA-256 del host. `/tmp/y` se escribe y se lee |
| N11.6 | ✓ En la misma máquina emulada (abajo) |

| Medido, en la misma máquina emulada | N11, con sello (3 arranques) | N10, sin sello |
|---|---|---|
| `VERIFY` del disco entero (cada fichero, carpeta y enlace, 250,8 MiB) | 102,1 – 103,2 millones de ciclos por MiB | |
| Lo comprobado al leerlo, en un arranque | 395 – 396 contenidos, 250,4 – 250,5 MiB | |
| N6.6, lanzar `/usr/bin/true` (media de 20) | 98,6 – 101,3 millones de ciclos | 98,0 – 98,6 |
| N10.5, empezar la sesión de Wine, en frío | 147 098 – 158 880 millones | 142 347 – 159 930 |
| N10.5, empezar la sesión, la segunda vez | 109 736 – 110 550 millones | 102 181 – 114 156 |
| N10.5, los 12 casos de la segunda sesión, sumados | 300 882 – 304 231 millones | 270 466 – 287 778 |

El núcleo tiene ya **14 267 líneas** de Rust, 2995 de ellas pruebas de arranque (13 810 con la
mejora 7), y el servidor de ficheros 2535 (2393). Lo nuevo: `seal.rs` (81 líneas), la carga de
programas en `task.rs`, y `mmap` y `mprotect` en `linux.rs`. En `fs`, el sello, la comprobación al
leer y los sitios de datos.

**Cómo hay que leer N11.6**:

- **Comprobar cuesta unos 100 ciclos por byte** en esta máquina emulada: `fs` lee el contenido por
  el driver y hace el SHA-256 en software, sin instrucciones de la CPU para ello. Solo la primera
  vez: en un arranque se lee casi todo el disco (Wine, sobre todo), y cada contenido se comprueba
  una vez.
- **Empezar la sesión en frío cuesta lo mismo que sin sello**, dentro de lo que varía de un
  arranque a otro (142 000 – 160 000 millones), aunque esa primera sesión lee y comprueba casi todo
  Wine. La sesión de Wine pasaba antes por más trabajo que el de comprobar.
- **Los 12 casos de la segunda sesión cuestan entre un 5 y un 12 % más**, y ahí ya no se comprueba
  nada: todo se comprobó en la primera. **No se ha medido en qué se va.** Pueden ser los 4 mapas
  que Wine ya no consigue (abajo) o lo que el núcleo mira en cada `mprotect`. También el ordenador:
  en estos arranques todo fue algo más lento, también lo que el sello no toca (un fichero de 1 MiB
  en `/tmp`, 108 – 109,5 millones de ciclos, frente a 104 – 107 en N10).

**Lo que destapó**:

1. **Wine mapea código de ficheros suyos de la capa.** En cada arranque, 4 veces: ficheros
   temporales que crea él mismo (`/tmp/wine-…/server-…/tmpmap-…` y `/wine/pfx/tmpmap-…`), que mapea
   ejecutables. Con el sello, el núcleo no lo deja y lo anota, y Wine sigue sin ellos: los 12 casos
   dan lo mismo que en Windows 10. No se sabe aún para qué los quiere.
2. **Un `EIO` no siempre es de un fichero.** En T2, la primera versión anotaba `/usr/bin/true` como
   cambiado, pero el `EIO` venía de que `fs` ya no corría. Ahora se anota solo si `fs` está vivo.
3. **`kernel/run.sh` hace ahora el disco antes que el núcleo**, en un contenedor aparte, porque el
   núcleo lleva su sello. Y compila dos núcleos: el sellado y uno sin sello, para la cadena de la
   mejora 7.

**Lo que N11 aún no tiene**, además de lo que no cubría:

- Wine no puede mapear código de sus ficheros temporales, y no se sabe qué deja de hacer por eso.
- Comprobar es lento: no hay SHA-256 con instrucciones de la CPU (SHA-NI), y cada fichero se lee
  dos veces la primera vez (para comprobarlo, y para dar lo pedido).


## Mejora 9 · servicios que arrancan cuando se les llama, lo mejor de macOS (3) (fijada el 2026-11-03, antes de escribir el código)

De macOS, lo tercero: **`launchd`**. En macOS ningún servicio se arranca «por si acaso». Cada uno
se declara en un fichero, y `launchd` tiene abierto su socket desde el principio: el servicio
arranca con la primera conexión, puede irse cuando no tiene trabajo, y la conexión siguiente lo
vuelve a arrancar. Los que tienen que estar siempre vivos (`KeepAlive`) se vuelven a arrancar si
caen, pero no más de una vez por intervalo (`ThrottleInterval`), para que uno que falla nada más
arrancar no se coma la máquina.

**Diseño**:

- **El gestor, `helix-launch`**: un programa de Hélix, en Rust (`kernel/helix-launch`), sin nada
  de fuera, que corre sobre la personalidad Linux y va en el disco sellado
  (`/usr/bin/helix-launch`). Es lo que `launchd` es en macOS: un programa del espacio de usuario,
  no el núcleo.
- **Los servicios, en `/etc/helix/services`**, en el disco sellado: uno por línea, con su nombre,
  cómo arranca y su programa con sus argumentos.
  - `on-demand RUTA`: el gestor hace el socket `AF_UNIX` en RUTA, escucha, y arranca el programa
    con la primera conexión que espera.
  - `keep-alive`: arranca con el gestor y, cada vez que termina, otra vez.
- **El socket, como lo esperan los programas de Linux**: el servicio lo recibe como con la
  activación por socket de systemd, que es el contrato que ya hablan los demonios de Linux:
  `LISTEN_FDS=1`, `LISTEN_PID` (su número de proceso) y el descriptor 3. Mientras corre, el gestor
  no mira su socket; cuando termina, vuelve a mirarlo. Lo que llegue entretanto espera en la cola
  del socket.
- **El intervalo mínimo es de 1 s**: ningún servicio arranca dos veces en menos de 1 s (en macOS,
  10 s por omisión).
- **El estado**, en `/tmp/servicios/estado`, que el gestor reescribe con cada cambio: cada
  servicio, si espera o corre, su número de proceso, cuántas veces arrancó y su último código.
- **Con `SIGTERM`**, el gestor manda `SIGTERM` a sus servicios, espera a que terminen (1 s, y
  después `SIGKILL`), borra sus sockets y termina con 0.
- **Los servicios de prueba son modos nuevos de `linux-check`**: `eco`, que recibe el socket,
  contesta cada línea con su número de proceso y se va tras 2 s sin conexiones; `mira`, igual,
  pero contesta lo que pasa al leer `/disk/etc/os-release`; `latido`, que escribe una línea cada
  100 ms y no termina nunca; `cae`, que termina con 1 nada más arrancar; y el cliente, `pide`.

**Cómo se prueba**: en los 3 arranques normales, con el disco sellado (N11). El núcleo lanza el
gestor, y `sh` hace de cliente con `linux-check pide`. El fichero de servicios queda fijado en
`kernel/services.txt`:

| Servicio | Cómo | Programa |
|---|---|---|
| `eco` | `on-demand /tmp/servicios/eco.sock` | `linux-check eco` |
| `mira` | `on-demand /tmp/servicios/mira.sock` | `linux-check mira` |
| `latido` | `keep-alive` | `linux-check latido /tmp/servicios/latido.log` |
| `cae` | `keep-alive` | `linux-check cae` |

| # | Criterio |
|---|---|
| L1 | **Bajo demanda.** Con el gestor en marcha, `eco` no corre: su socket existe, y no hay ningún proceso de `eco`. La primera conexión lo arranca y recibe «eco PID hola». Una segunda, mientras sigue en marcha, la atiende el mismo proceso. `eco` dice que recibió el socket como en systemd: `LISTEN_FDS=1`, su `LISTEN_PID` y el descriptor 3 |
| L2 | **Se va, y vuelve cuando se le llama.** Tras 2 s sin conexiones, `eco` termina solo, el gestor lo anota (código 0) y vuelve a esperar en su socket. La conexión siguiente lo arranca otra vez, con otro número de proceso, y recibe su respuesta: no se pierde ninguna |
| L3 | **Siempre vivo.** `latido` corre desde que arranca el gestor. Muerto con `kill -9`, el gestor lo vuelve a arrancar, no antes de 1 s desde su arranque anterior, y su fichero sigue creciendo, con el número de proceso nuevo |
| L4 | **Sin tormentas.** `cae`, que termina con 1 nada más arrancar, arranca como mucho 6 veces en 5 s, y el estado dice que su último código fue 1 |
| L5 | **Ningún permiso de más, y se para entero.** (a) Con «linux-check cannot read /disk/etc/os-release», `mira`, arrancado por el gestor, contesta «Permission denied», y el bloqueo queda anotado: un servicio no tiene más permisos que cualquier programa. (b) Con `SIGTERM`, el gestor para sus servicios, borra sus sockets y termina con 0, y no queda ninguna tarea de Linux. (c) Dos rondas enteras (el gestor, las pruebas y pararlo) dejan los marcos libres, el montón y la capa de `fs` como tras la primera |
| L6 | **Medido**, en la misma máquina emulada, en Hélix y en Linux 6.8 (el mismo gestor y los mismos servicios): la primera conexión a `eco`, que lo arranca, y otra con `eco` ya en marcha |

Y N1 a N11 (y las mejoras 5 a 8) se siguen cumpliendo.

**Lo que la mejora 9 no cubre, y se dice**:
- **El gestor no es aún el primer proceso**: lo lanza la prueba de arranque, no el núcleo al
  empezar.
- **Los servicios propios de Hélix** (el driver del disco y `fs`) siguen arrancándolos el núcleo y
  su guardián, no el gestor.
- **Lo demás de `launchd`**: arrancar a una hora (`StartCalendarInterval`), al cambiar un fichero
  (`WatchPaths`), los puertos de Mach y XPC, y un usuario o un perfil por servicio (los perfiles
  son la mejora 10).
- **Pedirle cosas al gestor** (cargar o parar un servicio, como `launchctl`): solo lee su fichero al
  empezar.

**Resultado (2026-11-03): cumplida**, los seis criterios. Lo comprueba `bash kernel/run.sh`: los 3
arranques normales (N1 a N11 y la mejora 9) pasan, y también los de N11 (T1 y T2), la cadena de la
mejora 7, la de la mejora 8 y Linux con el mismo gestor. Los casos de N4 a N10 dan lo mismo que en
Linux, y los de N10 lo mismo que en Windows 10, en 3 de 3 arranques. Los brutos están en
[`evidence/mejora9/`](evidence/mejora9/).

| # | Resultado |
|---|---|
| L1 | ✓ En los 3 arranques, y en las dos rondas de cada uno, el socket de `eco` estaba antes de ninguna conexión y `eco` no corría. La primera conexión lo arrancó y recibió, por ejemplo, «eco 9528 hola; socket: LISTEN_FDS=1, LISTEN_PID=9528 (ok), fd 3». La segunda la atendió el mismo proceso |
| L2 | ✓ 3 s después, `eco` había terminado solo, con 0, y el gestor esperaba otra vez en su socket. La conexión siguiente la atendió otro proceso (9535 en el primer arranque), y no se perdió ninguna |
| L3 | ✓ `latido` corría desde el principio. Muerto dos veces seguidas con `kill -9` (el estado dice 137), volvió a arrancar las dos. Sus arranques, en ms desde el del gestor: 49, 3513 y 4531; 40, 3485 y 4505; y 40, 3487 y 4506. El tercero llegó siempre a los 1018–1020 ms del segundo: lo retuvo el intervalo, y no antes. Su fichero siguió con el proceso nuevo |
| L4 | ✓ `cae` arrancó 6 veces en 5113, 5139 y 5173 ms del gestor (como mucho 6), y su último código fue 1 |
| L5 | ✓ (a) Con «linux-check cannot read /disk/etc/os-release», `mira` contestó «Permission denied (os error 13)», con 1 bloqueo anotado. (b) Tras `SIGTERM`, el gestor terminó con 0, sin sus sockets, y no quedó ninguna tarea de Linux. (c) La segunda ronda dejó los marcos libres, el montón y la capa de `fs` exactamente como la primera (en el primer arranque, 217 485 marcos y 14 419 696 bytes antes y después) |
| L6 | ✓ Abajo |

| Medido, en la misma máquina emulada | Hélix (3 arranques, 2 rondas) | Linux 6.8 |
|---|---|---|
| La primera conexión a `eco`, que lo arranca | de 63 a 119 millones de ciclos (119, 67; 63, 103; 119, 66) | 114 millones |
| Una conexión con `eco` ya en marcha | de 9,4 a 15,4 millones (9,4, 10,7; 15,4, 9,5; 11,8, 12,8) | 15,9 millones |

Todo, medido por `linux-check pide` desde que conecta hasta que tiene la respuesta, y con el mismo
`helix-launch`, los mismos servicios y el mismo fichero en los dos sistemas.

**Cómo hay que leerlo**: arrancar un servicio con la primera conexión cuesta en Hélix lo mismo que
en Linux: un `fork` y un `execve` de un programa de Rust, y que el servicio reciba su socket. Una
conexión a un servicio en marcha también. Entre arranques hay casi el doble de diferencia (de 63 a
119 millones), y no está explicado. De Linux hay una sola medida.

**Lo que destapó**, en los arranques de prueba, antes del que cuenta (commit `ef9540e`):

1. **`dup2(3, 3)` no hace nada.** La biblioteca estándar abre el socket con `SOCK_CLOEXEC`, y el
   de `eco` era ya el descriptor 3, así que `dup2` lo dejaba como estaba, para cerrarse en
   `execve`. `eco` se quedaba dando vueltas sobre un descriptor cerrado, y el cliente esperaba para
   siempre. Linux hace lo mismo: era un fallo del gestor, no de la personalidad. Ahora el hijo
   quita `FD_CLOEXEC` con `fcntl`, como systemd.
2. **Un arranque colgado tuvo a QEMU una hora entera** (el `timeout` de `run.sh`). `pide` se rinde
   ahora a los 10 s, la prueba manda `SIGKILL` a un gestor que no para en 5 s, y `BOOT_TIMEOUT`
   acorta los arranques de prueba.
3. **La salud medía lo que guardaba la propia prueba**: el informe de la segunda ronda (1600 bytes
   de texto) seguía en el montón al medirlo. Era un fallo de la prueba, como en N10.4: ahora se
   suelta antes de medir.

**Lo que la mejora 9 aún no tiene**, además de lo que no cubría:
- **El gestor se despierta cada 50 ms aunque no pase nada**, para recoger a sus hijos y volver a
  arrancar los `keep-alive`. Con `SIGCHLD` no le haría falta.
- **El estado se reescribe entero** con cada cambio: con muchos servicios que caen, es mucho
  escribir en `/tmp`.

## Mejora 10 · perfiles de lo que cada programa puede hacer, lo mejor de macOS (4) (fijada el 2026-11-03, antes de escribir el código)

De macOS, lo cuarto y último antes de N12: **el *sandbox***. En macOS una app no puede hacer todo
lo que puede su usuario. Su perfil dice qué puede hacer, y lo demás se le niega: *deny by
default*. El perfil va con la app (en su firma, como *entitlements*), lo aplica el núcleo, lo
heredan sus hijos y no hay forma de quitárselo. La ley de Hélix (N3) es lo contrario: reglas que
niegan algo concreto a cualquiera. El perfil es una lista de lo que un programa puede hacer, y
todo lo demás le queda negado.

**Diseño**:

- **Los perfiles, en `/etc/helix/profiles`**, en el disco sellado (N11), desde
  `kernel/profiles.txt`: cambiar un perfil es cambiar el sello. El núcleo los lee al arrancar el
  disco. Cada perfil es la ruta de un programa del disco, y debajo, sangrado, un permiso por
  línea:
  - `read RUTA`: abrir para leer, listar una carpeta, `stat` y `readlink`;
  - `write RUTA`: todo eso, y crear, escribir, truncar, borrar, renombrar (los dos extremos),
    hacer carpetas, enlaces y sockets, y `chmod`;
  - `exec RUTA`: ejecutar ese programa (`execve`);
  - `connect RUTA`: conectar a un socket `AF_UNIX` con nombre.

  Una RUTA vale por sí misma y por todo lo que tiene debajo. Se compara con la ruta que resolvió
  `fs`, con los enlaces seguidos, como la ley desde N10: un enlace dentro de lo permitido que
  apunta fuera no deja pasar.
- **Lo que siempre puede**: `/dev/null`, su propio `/proc/self` y los descriptores que ya tiene.
  Un descriptor abierto (heredado o recibido por un socket, `SCM_RIGHTS`) sirve, como en macOS.
- **Lo aplica el núcleo** al cargar un programa con perfil, en `execve` o al lanzarlo la prueba de
  arranque. Desde ese momento, el proceso y todo lo que salga de él (`fork`, `clone`, `execve`)
  lo llevan. Si ejecuta otro programa con perfil, suma el segundo: cada acto tiene que permitirlo
  cada uno. Nada quita un perfil.
- **Señales**: un proceso con perfil solo puede mandar señales a procesos que llevan todos sus
  perfiles (él y lo que salió de él). A cualquier otro, `EPERM`.
- **Lo negado** da `EACCES` (`EPERM` en una señal), se anota por el puerto serie y se cuenta. La
  ley sigue encima: un acto tiene que permitirlo el perfil y la ley.
- **Un fichero de perfiles que no se entiende** no se aplica a medias. El núcleo lo dice al
  arrancar y no arranca ningún programa con perfil: falla cerrado.
- **El programa de prueba es `/usr/bin/caja`**, una copia de `linux-check` con otro nombre (como
  `linux-check-wx` en N9). Su perfil, en `kernel/profiles.txt`:

```text
/usr/bin/caja
    read /disk/dir
    write /tmp/caja
    exec /usr/bin/busybox
    exec /usr/bin/caja
    connect /tmp/caja
```

  `linux-check` tiene un modo nuevo, `caja`, que intenta cada acto de los criterios y dice qué le
  dio cada uno. Corre como `/usr/bin/caja`, con perfil, y como `/usr/bin/linux-check`, sin él.

**Cómo se prueba**: en los 3 arranques normales, con el disco sellado (N11).

| # | Criterio |
|---|---|
| P1 | **Negado por defecto, en los ficheros.** Como `caja`, leer `/disk/dir/a.txt` y listar `/disk/dir` funcionan. Crear, escribir, renombrar y borrar dentro de `/tmp/caja` también. Leer `/disk/etc/os-release`, hacer `stat` de él, listar `/disk` y crear algo en `/tmp` (fuera de `/tmp/caja`) dan `EACCES`. Un enlace en `/tmp/caja` a `/disk/etc/os-release` no deja leerlo. Los mismos actos, como `linux-check` (sin perfil), funcionan todos: lo que niega es el perfil |
| P2 | **Se hereda, y no hay salida.** Un hijo de `caja` (`fork`) tiene lo mismo negado. `caja` ejecuta `/bin/sh` (BusyBox, en su perfil), y `cat /disk/etc/os-release` desde ese `sh` da «Permission denied». Ejecutar `/usr/bin/sort` (fuera de su perfil) da `EACCES`. Volver a ejecutarse a sí mismo no le quita el perfil |
| P3 | **Sockets y señales.** `caja` conecta a un socket suyo en `/tmp/caja`, pero conectar a uno de `/tmp`, de un `linux-check` sin perfil que escucha, da `EACCES`. Puede mandar una señal a un hijo suyo, pero mandársela a un proceso sin su perfil (`sleep`, lanzado por la prueba) da `EPERM`, y ese proceso sigue vivo |
| P4 | **En el sistema sellado, y bajo la ley.** (a) `/etc/helix/profiles` está en el disco sellado: el núcleo dice al arrancar qué perfiles leyó (1, `/usr/bin/caja`), y escribirlo da `EROFS`. (b) Con «caja cannot read /disk/dir/a.txt», `caja` no puede leer lo que su perfil le deja: manda también la ley. (c) Con un texto de perfiles mal escrito, puesto por la prueba, `caja` no arranca y `linux-check` sí; con el texto bueno otra vez, vuelve a arrancar |
| P5 | **Los demás, como antes, y sin fugas.** Los programas sin perfil no cambian: todos los casos de N4 a N11 siguen dando lo mismo. Dos rondas enteras de P1 a P3 dejan los marcos libres, el montón y la capa de `fs` como tras la primera |
| P6 | **Medido**, en la misma máquina emulada: lo que cuesta abrir y cerrar `/disk/dir/a.txt`, con perfil y sin él, en Hélix; y en Linux 6.8, el mismo `linux-check` sin restricciones y restringido con Landlock (el *sandbox* de Linux) a leer `/disk/dir` |

Y N1 a N11 (y las mejoras 5 a 9) se siguen cumpliendo.

**Lo que la mejora 10 no cubre, y se dice**:
- **Un perfil por programa de Windows**: los programas de Windows corren dentro del proceso de
  Wine (`wine64`), así que un perfil de Wine sería el de todos a la vez.
- **Que un programa se encierre a sí mismo**, como con Landlock en Linux o `sandbox_init` en macOS:
  los perfiles los pone el disco sellado, no el programa.
- **La red** (aún no hay, N12), la cámara, el micrófono y los demás *entitlements* de macOS, y los
  contenedores de datos de cada app.
- **Un perfil por servicio** en `/etc/helix/services`: un servicio lleva el perfil de su programa,
  como cualquier otro.

**Resultado (2026-11-03): cumplida**, los seis criterios. Lo comprueba `bash kernel/run.sh`: los 3
arranques normales (N1 a N11 y las mejoras 9 y 10) pasan, y también los de N11 (T1 y T2), la cadena
de la mejora 7, la de la mejora 8 y Linux con Landlock. Los casos de N4 a N10 dan lo mismo que en
Linux, y los de N10 lo mismo que en Windows 10, en 3 de 3 arranques. Los brutos están en
[`evidence/mejora10/`](evidence/mejora10/).

| # | Resultado |
|---|---|
| P1 | ✓ En los 3 arranques y en las dos rondas, `caja` leyó `/disk/dir/a.txt`, listó `/disk/dir`, e hizo, escribió, renombró y borró dentro de `/tmp/caja`. Leer `/disk/etc/os-release`, su `stat`, listar `/disk` y crear `/tmp/fuera` dieron `EACCES`. El enlace que hizo en `/tmp/caja` a `/disk/etc/os-release` no le dejó leerlo. Se anotaron 5 denegaciones. Como `linux-check`, sin perfil, los doce actos dieron `ok` |
| P2 | ✓ Su hijo de `fork` recibió `EACCES` al leer `/disk/etc/os-release`. Desde el `/bin/sh` que ejecutó `caja`, `cat` dijo «cat: can't open '/disk/etc/os-release': Permission denied». `/usr/bin/sort` dio `EACCES`, y `caja`, ejecutada otra vez por sí misma, siguió sin poder leerlo |
| P3 | ✓ `caja` escuchó en `/tmp/caja/s` y conectó a ese socket. Conectar a `/tmp/fuera.sock`, donde escuchaba un `linux-check` sin perfil, dio `EACCES`; desde `linux-check`, esa misma conexión funcionó. La señal a su hijo llegó, y la que mandó a un `sleep` lanzado por la prueba dio `EPERM`: el `sleep` siguió vivo |
| P4 | ✓ (a) Cada arranque dijo «profiles: 1 read from /etc/helix/profiles: /usr/bin/caja», y escribir el fichero dio «Read-only file system». (b) Con «caja cannot read /disk/dir/a.txt», `caja` no pudo leer lo que su perfil le deja, con 1 bloqueo anotado. (c) Con un texto mal escrito («line 2: expected `read`, `write`, `exec` or `connect`»), `sh` dijo «/usr/bin/caja: Permission denied» (código 126) y `linux-check` sí arrancó. Con el texto bueno, `caja` volvió a arrancar |
| P5 | ✓ Todo lo anterior a la mejora 10 pasó en cada arranque, y los casos de N4 a N10 dieron lo mismo que Linux y Windows 10. La segunda ronda dejó los marcos libres, el montón y la capa de `fs` como la primera (en el primer arranque, 217 210 marcos y 14 405 472 bytes antes y después), sin tareas de Linux |
| P6 | ✓ Abajo |

| Medido, en la misma máquina emulada | Hélix (3 arranques, 2 rondas) | Linux 6.8 |
|---|---|---|
| Abrir, leer 1 byte y cerrar `/disk/dir/a.txt` (`linux-check abre`), sin restricciones | de 4,45 a 4,62 millones de ciclos; dos primeras rondas, 8,5 y 8,8 millones | 122 431 ciclos |
| Lo mismo con el perfil de `caja` (Hélix) o con Landlock leyendo solo en `/disk/dir` (Linux) | de 4,41 a 4,76 millones | 128 068 ciclos |

**Cómo hay que leerlo**:
- **El perfil no se nota en Hélix**: con él y sin él, lo mismo, dentro de lo que varía la máquina.
  Comprobarlo es comparar unas rutas en `fs`, que ya está resolviendo la ruta. Landlock le cuesta a
  Linux un 4,6 %.
- **Hay dos primeras rondas sin perfil que costaron casi el doble** (arranques 1 y 3). No está
  explicado.
- **Lo que sí se nota es abrir un fichero en Hélix**: unas 37 veces lo de Linux. No es de los
  perfiles: sin ellos cuesta lo mismo. Cada apertura, lectura o cierre es un mensaje a `fs` y su
  respuesta. Los 4,5 millones se parecen mucho a tres tics del reloj del núcleo (524 288 ns cada
  uno), como si cada petición esperara al tic siguiente. Eso no está medido: es lo siguiente que
  hay que mirar.

**Lo que destapó**:

1. **Leer los perfiles al arrancar el disco habría cambiado N5 y N6.** Por eso se leen antes del
   primer programa del disco, por la ranura de `fs`, sin las páginas que el núcleo guarda de los
   programas. Se cambió antes de medir (commit `1c2a256`), y es lo único que difiere del diseño
   fijado.
2. **Quién mira la ruta es `fs`.** Si la mirara el núcleo antes de preguntar, un enlace se podría
   cambiar entre la comprobación y el acto. `fs` mira la ruta que alcanza, con los enlaces
   seguidos, en el mismo momento. El núcleo le da a `fs` la confinación de cada proceso con un
   número, y cada petición lo lleva.
3. **Un `sh` con perfil no puede mirar su carpeta de trabajo** si el perfil no la nombra: el
   BusyBox que ejecutó `caja` intentó leer `/`, se le negó, y siguió.

**Lo que la mejora 10 aún no tiene**, además de lo que no cubría:
- **Los nombres del espacio abstracto** se niegan siempre a un proceso con perfil: no hay forma de
  permitir uno.
- **Un descriptor recibido o heredado vale para lo que se abrió**, como en macOS: un perfil no
  limita lo que otro proceso le pase.

## Mejora 11 · una caché de bloques en `fs`: abrir un fichero sin ir al disco (fijada el 2026-11-03, antes de escribir el código)

La mejora 10 vio que abrir un fichero, leer un byte y cerrarlo cuesta en Hélix unas 37 veces lo
que en Linux: de 4,45 a 4,62 millones de ciclos, frente a 122 431. Supuso que cada petición a `fs`
esperaba al tic siguiente del reloj, sin medirlo.

**Antes de fijar esto se midió dónde se va el tiempo.** Se usaron contadores en el núcleo, en una
compilación aparte que no se guarda: `linux-check abre 1000 /disk/dir/a.txt`, en un arranque. Los
datos:

| Petición a `fs` | De que sale a que vuelve la respuesta | Bloques que `fs` pide al driver |
|---|---|---|
| `OPEN` | 3,06 millones de ciclos (1,9 tics) | unos 3, uno por carpeta de la ruta |
| `READ` | 1,04 millones (0,66 tics) | 1 |
| `CLOSE` | no espera respuesta | ninguno |

**No es el tic: es el disco.** Cada viaje al disco virtual cuesta alrededor de un millón de ciclos,
y `fs` lo hace cada vez, porque no guarda nada de lo que lee. Linux lo tiene en su caché de
páginas, y no va al disco.

(La primera ronda de esa medida salió 16 veces más cara: coincide con el autotest del driver, que
lee el disco entero al arrancar. En el arranque normal, el autotest termina antes de las pruebas.)

**Diseño**:

- **Una caché de bloques dentro de `fs`**, en el anillo 3. Guarda los bloques del disco que `fs`
  leyó o escribió:
  - 8 MiB (2048 bloques de 4 KiB), en memoria fija de `fs` desde que arranca, que no crece;
  - por conjuntos de 4, y en cada conjunto sale el que hace más que no se usa.
- **Lo que `fs` lee del disco pasa por ella.** Si todos los bloques que pide están, se copian de
  ella, sin el driver. Si no, se leen del disco como hasta ahora, y se guardan.
- **Lo que escribe la pone al día**, cuando el driver dice que el disco lo tiene.
- **Si una escritura falla, o el driver vuelve a arrancar, la caché se vacía**: lo que vale es lo
  que tiene el disco. Así, tras un commit cortado (mejora 7), `fs` mira el superbloque en el disco
  mismo, como ahora.
- **`CHECK`** (lo que encontraría un montaje nuevo) lee el disco sin la caché, como dice.
- **`fs` cuenta** lo que encuentra, lo que no y lo que pide al driver, y lo dice con una petición
  nueva (`CACHE`).
- **El núcleo no cambia.** En el anillo 0 no entra código de disco (N1.6).

En QEMU con OVMF, **en 3 arranques seguidos**. N1 a N11 y las mejoras 6 a 10 se siguen cumpliendo,
y sus casos dan lo mismo que en Linux y en Windows:

| # | Criterio |
|---|---|
| C1 | **Más barato.** Abrir, leer 1 byte y cerrar `/disk/dir/a.txt` (`linux-check abre 1000`) cuesta **a lo sumo 450 000 ciclos**: una décima parte, o menos, de lo que costaba en la mejora 10 |
| C2 | **Sin ir al disco.** Durante esas 1000 vueltas, `fs` no pide ningún bloque al driver |
| C3 | **Lo escrito, al día.** Se siguen cumpliendo las pruebas de las mejoras 7 y 8: lo escrito se guarda, un commit cortado deja el disco viejo o el nuevo, y las instantáneas. Y en el arranque de un disco que se puede escribir (`kernel/m11.sh`), `linux-check` escribe un fichero en `/tmp` (un sitio de datos), lo guarda en el disco (`fsync`), lo vuelve a abrir y lo lee; y lo mismo dos veces más, cambiándolo: cada vez lee lo último que escribió. Después, el host lee esa imagen con código suyo (`helixfs.py --check`): el disco está bien, y el fichero tiene lo último que se escribió |
| C4 | **El sello sigue.** N11 se sigue cumpliendo: un contenido cambiado en el disco da error al leerlo, también con la caché |
| C5 | **Salud.** Tras las 1000 vueltas de C1, y tras 100 arranques de `/usr/bin/true` del disco, los marcos y el montón libres del núcleo son los mismos que antes. La caché no pasa de sus 2048 bloques |
| C6 | **Medido**, en la misma máquina emulada: lo de C1 en Hélix y en Linux (el `abre` que mide la mejora 10), y cuántos bloques encontró la caché y cuántos no en todo el arranque |

**Cambio antes de medir (2026-11-03).** C3 decía «en este arranque». Pero el disco de los
arranques normales está sellado y QEMU lo da de solo lectura. Allí `fsync` deja lo escrito en
`/tmp` en la capa de memoria, como un tmpfs, y nada de eso pasa por la caché. Por eso C3 se mide
en un arranque aparte, `kernel/m11.sh`, con un disco de la versión 2 que `fs` escribe, como el de
la mejora 7. Y se añade que el host mire la imagen al acabar. Se vio al escribir la prueba de
arranque, antes de medir nada de la mejora 11.

Además, en el arranque normal se dejan dichas dos cosas que el texto no fijaba:
- **Lo de C1, C2 y C5 empieza tras una vuelta de calentamiento**: `abre 10` y un
  `/usr/bin/true`. En el arranque normal, la mejora 10 acaba de leer esos mismos bloques, y así
  `ONLY=M11` mide lo mismo. Los marcos y el montón de «antes» (C5) son los de después de esa
  vuelta.
- **C2 se cuenta en toda la orden**: `sh`, la carga de `linux-check` y las 1000 vueltas. Es más
  que las vueltas solas.

**Cambio de diseño antes de medir (2026-11-03).** El primer arranque de desarrollo (`ONLY=M11`,
que nunca cuenta) dio 488 675 ciclos: C2 se cumplía, C1 no. Una compilación de diagnóstico, que no
se guarda, midió dentro de `fs` lo que costaba cada vuelta (esa compilación tardó 496 778 ciclos
por vuelta):

| Dónde | Ciclos por vuelta |
|---|---|
| `fs` sirviendo `OPEN` | 100 314. De ellos, 85 575 en resolver la ruta, y de esos, unos 15 600 por cada una de las tres carpetas: leerla otra vez y sacar sus entradas |
| `fs` sirviendo `READ` | 33 645 |
| `fs` sirviendo `CLOSE` | 5 473 |
| Fuera de `fs`: el núcleo, los mensajes y los cambios de tarea | unos 357 000 |

El núcleo no cambia en esta mejora, así que lo que se podía bajar era `fs`. Se añadieron dos
cosas, y es lo que difiere del diseño fijado:
- **Un bloque que la caché tiene se copia de ella directamente** a lo que se lee, sin pasar por la
  ventana del driver.
- **`fs` recuerda las rutas que ya resolvió y que llevan a algo del disco**: hasta 1024 de cada
  clase, siguiendo el último enlace o no.
  - Las guarda solo mientras llegan peticiones que no cambian ni la capa ni el disco: abrir, leer,
    mirar, listar, cerrar un fichero del disco…
  - Cualquier otra petición las olvida todas antes de servirse, y no añade ninguna. También se
    olvidan si el driver vuelve a arrancar.

Con eso, el segundo arranque de desarrollo dio 386 140 ciclos. C1 sigue pidiendo lo mismo: a lo
sumo 450 000.

**Primera tanda medida (2026-11-03): no cumplida.** Se pasó `bash kernel/run.sh` con el código del
commit `202e76f`.
- **Lo que pasó**: los seis criterios de la mejora 11, en los 3 arranques (C1: 405 829, 393 472 y
  389 334 ciclos). También los arranques de N11, las cadenas de las mejoras 7 y 8, el de
  `kernel/m11.sh` y los casos que se comparan con Linux y con Windows 10.
- **Lo que falló: N5.5, en los 3 arranques normales.** Con él falló M10.5, que pide que todo lo
  anterior pase.
- **Por qué falló.** N5.5 para el driver a mitad de su lectura número 20 y mira que el núcleo lo
  vuelva a arrancar. Lo hace mientras `sha256sum` lee el fichero de 8 MiB, que se acababa de leer.
  Con la caché, `fs` lo tenía casi entero, y no llegó a pedir 20 lecturas. El fallo quedó armado y
  saltó después, en las medidas de N5.6. Allí el driver volvió a arrancar bien.
- **Por qué no se vio antes**: los arranques de desarrollo (`ONLY=M11`) no pasan por N5.

**Se cambió la prueba, no el criterio.** Antes de armar el fallo, el núcleo pide a `fs` que vacíe su
caché (`CACHE` con `length` 1). Lo mismo antes de la vuelta que mide N5.6, cuyo criterio dice «en
Hélix desde su disco». Después se repitió la tanda entera. Los brutos de la primera tanda están en
[`evidence/mejora11/primera-tanda/`](evidence/mejora11/primera-tanda/).

**Segunda tanda medida (2026-11-03): no cumplida.** Se pasó `bash kernel/run.sh` con el código del
commit `ccd83ad`.
- **Lo que pasó**: 2 de los 3 arranques normales, con C1 en 402 016 y 412 255 ciclos. N5.5 y N5.6,
  en los tres. También los arranques de N11, las cadenas de las mejoras 7 y 8, `kernel/m11.sh` (C3)
  y los casos que se comparan con Linux y con Windows 10. Linux, en esa tanda: 118 177 ciclos.
- **Lo que falló: C1, en el arranque 1: 3 945 379 ciclos por vuelta.** Fue sin ir al disco: el
  driver no recibió ninguna petición (C2), y la caché lo sirvió todo. Lo demás de ese arranque pasó.
- **Lo que se ve**: unos 2,4 tics de reloj de más en cada vuelta, durante toda la orden. Se parece
  a lo que la mejora 10 dejó sin explicar: «dos primeras rondas sin perfil que costaron casi el
  doble», unos 4 millones de ciclos de más por vuelta.

Los brutos están en [`evidence/mejora11/segunda-tanda/`](evidence/mejora11/segunda-tanda/).

**Qué fue lo del arranque 1.** Se diagnosticó después de la segunda tanda, con compilaciones que no
se guardan, en arranques completos que repiten `abre 1000` 8 o 16 veces:
1. **No es el planificador de Hélix.**
   - En una ronda lenta, la CPU va a la tarea ociosa las mismas veces que en una rápida: 4.
   - Ninguna otra tarea se queda la CPU. En cada tic del reloj corre la misma tarea que en una ronda
     rápida: `fs` o `linux-check`, en el anillo 3. Solo que necesitan unas seis veces más tics para lo
     mismo.
   - Ejemplo, en una ronda lenta frente a una rápida: `fs`, 792 tics frente a 121; `linux-check`, 852
     frente a 165.
2. **No es el anfitrión.** Durante dos rondas lentas, QEMU tuvo la CPU (98 % y 83 % de un núcleo), y
   el reloj del invitado fue con el del anfitrión: 1762 tics en 1,03 s.
3. **No es que se tradujera código otra vez, ni que se vaciara la TLB.** Las cuentas del traductor
   de QEMU (`info jit`, por su monitor) en dos rondas lentas son las de una rápida:
   - unos 287 bloques traducidos;
   - ninguno invalidado;
   - los mismos vaciados de TLB.
4. **Lo que queda.** QEMU, a pleno, hace el mismo trabajo de 3 a 6 veces más despacio durante la vida
   de un proceso, y el siguiente va bien.
   - Pasó en 12 de 240 medidas de `abre 1000` en Hélix, un 5 %. Ninguna de Linux.
   - Con 3 arranques por tanda, alrededor de una tanda de cada siete se topa con una.
   - Una hipótesis, sin comprobar: los fallos de la TLB que emula QEMU, que es de correspondencia
     directa, según dónde caen las direcciones de cada proceso. Comprobarlo pide perfilar QEMU por
     dentro.

**Estado (2026-11-03): no cumplida.** Ni la primera tanda ni la segunda cumplieron. No se ha vuelto a
pasar otra tanda sin cambiar nada: con la causa sin entender, sería probar suerte. El código queda en
la rama `n5` y no en `main`, porque con él el arranque normal falla en C1 alrededor de una tanda de
cada siete, y eso afectaría a quien pase `kernel/run.sh` en `main`.

**QEMU, perfilado por dentro (2026-11-03, por la tarde).** Para comprobar la hipótesis del punto 4.
- **Cómo**:
  - Compilaciones que no se guardan, con 200 vueltas de `abre 1000` por arranque.
  - Junto a QEMU, en otro contenedor, `perf`, una herramienta de Linux usada como herramienta de
    desarrollo, con los símbolos de depuración del mismo QEMU (8.2.2+ds-0ubuntu1.18). Toma muestras
    de dónde está cada hilo de QEMU y los contadores del procesador real.
  - Desde Windows, la frecuencia y la carga de cada CPU.
- **Lo que pasó: ninguna vuelta lenta.**
  - 7 arranques con `perf` (1400 vueltas): medianas de 425 797 a 445 770 ciclos (`perf` cuesta
    alrededor de un 8 %), y la peor, 675 223.
  - 6 arranques sin `perf` (1200 vueltas): medianas de 393 446 a 402 380, y la peor, 510 849. C1, en
    esos 6 arranques, de 388 441 a 415 743.
  - Por la mañana, con el mismo código, se toparon con ella el arranque 1 de la segunda tanda
    (hacia las 11:05) y 12 de las 240 medidas de las 12:10 a las 13:01.
- **Lo que cambia.** Depende de algo que cambia con la hora y que está fuera del código de Hélix y
  de QEMU: por la tarde, los mismos binarios no se toparon con ella ni una vez.
  - El punto 2 («no es el anfitrión») solo miró dentro de la máquina virtual de WSL2 en la que
    Docker corre QEMU. Lo que hacen Windows y Hyper-V por debajo no se ve desde ahí: si Hyper-V le
    quita la CPU a esa máquina, o la memoria que tiene debajo va lenta, dentro se ve a QEMU
    corriendo.
  - Lo más probable es el anfitrión, por debajo de esa máquina, pero no está confirmado: no se ha
    visto ninguna vuelta lenta con Windows vigilado.
  - La hipótesis del punto 4, la TLB que emula QEMU, se queda sin base: su código se comportó igual
    en las 2600 vueltas.
  - Lo que la mejora 10 dejó sin explicar puede ser lo mismo.
- **Una vuelta rápida, por dentro**, para que quede:
  - Un tercio del tiempo del hilo de la CPU emulada está en el código traducido.
  - Lo demás va sobre todo a llenar y buscar en esa TLB (`tlb_set_page_full` 6 %, `mmu_translate`
    4 %) y a buscar bloques traducidos (`qht_lookup_custom` 4 %, `helper_lookup_tb_ptr` 4 %,
    `tb_lookup` 3 %).
  - En el procesador real, 1,80 instrucciones por ciclo.

El estado no cambia: **no cumplida**, y los criterios no se mueven. Lo que podría cerrarla es una
tercera tanda medida, con la máquina sin otra carga y Windows vigilado a la vez, y pasarla es
decisión del usuario.

**Tercera tanda medida (2026-11-03, de 19:01 a 19:16): no cumplida.** Marcos pidió seguir. Se
pasó `bash kernel/run.sh` con el código de la segunda tanda (desde entonces solo cambió este
documento). Antes de empezar, el PC estaba al 6 % de CPU. Windows se vigiló a la vez, una vez por
segundo: la frecuencia y la carga de cada CPU y los procesos que más gastaban.
- **Lo que pasó**: 2 de los 3 arranques normales, con C1 en 417 179 y 407 956 ciclos. También los
  arranques de N11, las cadenas de las mejoras 7 y 8, `kernel/m11.sh` (C3) y los casos que se
  comparan con Linux y con Windows 10. Linux, en esa tanda: 114 727 ciclos.
- **Lo que falló: C1, en el arranque 3: 2 940 566 ciclos por vuelta**, otra vez sin ir al disco
  (C2).
- **Lo que vio Windows durante esa medida**:
  - Las CPU iban al 133 % de su frecuencia base, unos 4,25 GHz.
  - La máquina virtual de WSL2 (`vmmem`) tenía un núcleo entero.
  - Nada más estaba más cargado que en las medidas rápidas. El proceso `System` pasó del 50 % de
    una CPU en una muestra de esa ventana, pero eso ocurrió en 65 de las 693 muestras de la tanda,
    también durante la C1 rápida del arranque 2.

Los brutos están en [`evidence/mejora11/tercera-tanda/`](evidence/mejora11/tercera-tanda/), con lo
que vio Windows en `windows.log`.

**Lo que corrige.** La lectura de «QEMU, perfilado por dentro» no se sostiene.
- **No es la hora, es el tipo de arranque.** Las 2600 vueltas sin lentitud de la tarde se pasaron
  con `ONLY=M11D`, que se salta casi todas las pruebas de antes. Las lentas salieron siempre en
  arranques completos:
  - las 12 de la mañana, en arranques que repiten `abre 1000`;
  - las de la segunda tanda y la tercera: 2 de los 9 arranques normales de las tres tandas (la
    primera dio 405 829, 393 472 y 389 334).
- **El anfitrión no se ve**: la tercera tanda se topó con ella con el PC tranquilo y nada raro en
  Windows. Vuelve a estar dentro de lo que corre en la máquina emulada: Hélix o QEMU.
- **Una hipótesis nueva, sin comprobar.**
  - En un arranque completo ha corrido antes todo lo demás, y eso decide qué marcos de memoria
    quedan libres para cada proceso nuevo. Las direcciones virtuales de un programa son siempre las
    mismas (Hélix no las cambia al azar); sus marcos físicos, no.
  - QEMU recorre las tablas de páginas del invitado con otra TLB, de direcciones físicas, también
    de correspondencia directa. Si las tablas de un proceso caen en marcos que chocan ahí con los
    de `fs` o los del núcleo, cada llenado de la TLB va más lento durante toda la vida de ese
    proceso. Y hay un llenado tras cada cambio de proceso.
  - Se comprueba con `perf` en arranques completos, viendo el marco de la tabla raíz de cada
    proceso.

**Estado (2026-11-03, 19:16): no cumplida.** Ninguna de las tres tandas cumplió. El código sigue en
la rama `n5`, y los criterios no se mueven.

**Qué era (2026-11-03, por la noche): la pila del núcleo, sin poner a cero.** Se comprobó con
compilaciones de diagnóstico que no se guardan, en arranques completos, 200 vueltas de `abre 1000`
en cada uno, con `perf` junto a QEMU:
- **Pasa en arranques completos**: 11 de 200 vueltas lentas en el primero, de 2,1 a 7,6 millones
  de ciclos (la mediana, 474 517 con `perf`).
- **El perfil de QEMU en las vueltas lentas es otro.** Va al camino con el que QEMU detecta el
  código que se cambia a sí mismo:

  | Función de QEMU | Vueltas lentas | Rápidas |
  |---|---|---|
  | `tb_tc_cmp` | 8,4 % | 0,5 % |
  | `tb_invalidate_phys_page_range__locked` | 7,0 % | 0,3 % |
  | `page_trylock_add` | 6,3 % | 0,3 % |
  | `page_collection_lock` | 4,8 % | 0,3 % |
  | `notdirty_write` | 3,7 % | 0,1 % |

- **Por qué.**
  - QEMU recuerda qué marcos físicos tienen código que tradujo. Mientras un marco tenga algo
    traducido, cada escritura en él va por ese camino lento, para ver si hay que tirar algo.
  - El núcleo da los marcos uno tras otro, dando la vuelta a toda la memoria, y en un arranque
    completo muchos tuvieron antes el código de otros programas.
  - Las páginas de los procesos y las tablas de páginas se ponen a cero al darlas, y con eso QEMU
    tira lo traducido. Las 4 páginas de la pila del núcleo de cada hilo nuevo no se ponen a cero.
  - Si a una pila le tocan marcos con código traducido, su parte de abajo, que casi nunca se
    escribe, lo guarda durante toda la vida del hilo. Así, cada escritura del núcleo en esa pila va
    lenta: cada petición, cada interrupción y cada cambio de tarea.
- **Lo que explica.**
  - Que dure lo que vive un proceso, y que dependa de los marcos que le tocan.
  - Que salga en arranques completos y no en los `M11D`.
  - Que QEMU no invalide nada: las escrituras no caen donde está lo traducido.
  - Que los tics caigan en `fs` y en `linux-check` en el anillo 3: el núcleo trabaja con las
    interrupciones cerradas, y el tic llega al volver al anillo 3.
- **Comprobado.** La misma compilación, poniendo a cero los 4 marcos de cada pila del núcleo al
  darlos, en 3 arranques completos:
  - 0 vueltas lentas de 600, y la peor, 501 684 ciclos;
  - C1 de esos arranques, 390 078, 394 642 y 414 628.
  - Sin ese cambio, con un 5,5 % de vueltas lentas, que no salga ninguna en 600 tiene una
    probabilidad de alrededor de 2·10⁻¹⁵.

Es del núcleo, no de la caché de `fs`. En hardware real no costaría nada: es un efecto de la
emulación. Pero C1 se mide en QEMU. Por eso se arregla aparte, como la **mejora 12**, con sus
criterios fijados antes, y después se repite la tanda medida de la mejora 11.

**Resultado (2026-11-03, cuarta tanda medida): cumplida**, los seis criterios. Se pasó
`bash kernel/run.sh` con el código de la mejora 12 (commit `98ce8ec`), con Windows vigilado como en
la tercera. Los 3 arranques normales pasan, y también los de N11 (T1 y T2), las cadenas de las
mejoras 7 y 8, `kernel/m11.sh` y los casos que se comparan con Linux y con Windows 10. Los brutos
están en [`evidence/mejora12/`](evidence/mejora12/), porque la tanda es la misma.

| # | Resultado |
|---|---|
| C1 | ✓ 406 285, 407 562 y 423 365 ciclos por vuelta, tras el calentamiento, con 1000 de 1000 aperturas y lecturas; a lo sumo 450 000 |
| C2 | ✓ En toda la orden (`sh`, la carga de `linux-check` y sus 1000 vueltas), `fs` no pidió nada al driver: la caché encontró 1002 bloques y no le faltó ninguno, en los 3 arranques |
| C3 | ✓ En `kernel/m11.sh`, las tres lecturas dieron lo último escrito, y el host encontró en `/tmp/m11.txt` «tres» 3000 veces (15 000 bytes), con el disco bien |
| C4 | ✓ N11.1, N11.4, N11.5 y N11.6 pasaron en cada arranque, con la caché, y N11.2 y N11.3 en los de `kernel/n11.sh` |
| C5 | ✓ Los marcos y el montón libres, igual antes y después (en el primer arranque, 215 075 marcos y 14 408 928 bytes); la caché, en sus 2048 bloques; ninguna tarea de Linux quedó |
| C6 | ✓ Abajo |

| Medido, en la misma máquina emulada | Hélix (3 arranques) | Linux 6.8 |
|---|---|---|
| Abrir, leer 1 byte y cerrar `/disk/dir/a.txt` (`linux-check abre 1000`) | de 406 285 a 423 365 ciclos (en la mejora 10, sin la caché, de 4,45 a 4,62 millones) | 110 446 ciclos |
| Bloques que la caché encontró y no, en todo el arranque | unos 340 000 y unos 191 500 | — |

**Cómo hay que leerlo**: abrir un fichero en Hélix pasa de unas 37 veces lo de Linux a unas 3,7.
Lo que queda es sobre todo el viaje: en la medida de antes del cambio de diseño, unos 357 000
ciclos por vuelta estaban fuera de `fs`, en el núcleo, los mensajes y los cambios de tarea. Linux
lo resuelve dentro del núcleo.

**Lo que la mejora 11 no cubre, y se dice**:
- Que el núcleo sirva `read` de las páginas que ya guarda (mejora 6) sin preguntar a `fs`: sería
  más rápido, pero cambiaría quién sabe del disco.
- Escribir al disco más tarde (*write-back*): lo escrito va al disco como hasta ahora.
- Interrupciones del disco: el driver sigue sondeando su cola.

**Nota del 2026-11-22: C1 (M11.1) falla en los arranques completos de la cuarta y la quinta tanda, y
en `main` también con el PC cargado.** En la pasada final de las dos tandas (`docs/ampliacion.md`),
el arranque completo dio 625 608 ciclos por vuelta (`426cacc`) y 539 145 (`addff10`), con el límite
en 450 000; en la cadena 6 de la cuarta tanda, con la vista previa corriendo al lado, 565 040. Sus
tandas habían dado de 406 285 a 423 365, y la segunda de la mejora 12, de 395 210 a 421 893. En las
dos pasadas el PC estaba en uso (Discord, Steam, Epic y, en la segunda, un juego), y el resto de lo
medido salió más lento a la vez: N2.6, 785 y 651 ciclos (590 en la tanda de N15).

Para saber si es la máquina o el código, se midió el arranque de la mejora 11 solo
(`ONLY=M11 RUNS=1`) tres veces seguidas, en la misma copia y con el PC igual (de 01:24 a 02:08, CPU
del PC al 23 %):

| Código | C1 (M11.1), ciclos por vuelta |
|---|---|
| `tanda5` (`5b9c302`) | 599 184 |
| `main` (`07101b0`, sin la cuarta ni la quinta tanda) | 519 048 |
| `tanda5` (`5b9c302`), otra vez | 532 433 |

`main` falla también. Entre las dos de `tanda5` hay 66 751 ciclos; entre la segunda y `main`, 13 385.
Lo que la hace fallar ahora es la carga del PC, no la cuarta ni la quinta tanda. Si estas suben un
poco la vuelta (en `sched.rs`, la vuelta del planificador recorre `slots[..top]`, y `top` puede pasar
de 64 desde que caben 512 hilos), con este ruido no se ve: lo dirá la tanda medida, con el PC libre.
No se toca el criterio.

## Mejora 12 · las pilas del núcleo, a cero (fijada el 2026-11-03, antes de escribir el código)

La mejora 11 encontró por qué, en arranques completos, una de cada veinte órdenes iba de 4 a 17
veces más despacio. Cada hilo nuevo recibe una pila del núcleo de 4 páginas, y esos marcos no se
ponen a cero. Si tuvieron código que QEMU tradujo, QEMU lo sigue guardando, y cada escritura en esa
pila va por su camino lento durante toda la vida del hilo. Una compilación de diagnóstico que las
ponía a cero no tuvo ninguna orden lenta en 600 (sección de la mejora 11).

**Diseño**:
- **`alloc_kernel_stack` pone a cero cada uno de sus 4 marcos antes de darlo.** Lo mismo hacen ya
  las tablas de páginas y las páginas de los procesos.
- **Linux, como vara de medir, también da sus pilas a cero**: `THREADINFO_GFP` lleva `__GFP_ZERO`,
  y una pila que vuelve a usar se limpia con `memset`.
- **Lo que cuesta**: escribir 16 KiB por hilo nuevo.
- **En hardware real no cambia la velocidad**: lo que arregla es un efecto de la emulación (QEMU
  TCG). De paso, ninguna pila empieza con bytes de otra tarea.
- **Nada más cambia.**

En QEMU con OVMF, **en 3 arranques seguidos**. N1 a N11 y las mejoras 6 a 11 se siguen cumpliendo,
y sus casos dan lo mismo que en Linux y en Windows. Esa misma tanda es la que se repite de la
mejora 11:

| # | Criterio |
|---|---|
| K1 | **A cero, aunque hubiera datos.** El núcleo llena 4 marcos libres con `0xA5`, los suelta y toma una pila del núcleo. Le tocan esos 4 marcos, y sus 16 KiB son ceros. Se suelta otra vez |
| K2 | **Sin órdenes lentas.** `linux-check abre 1000 /disk/dir/a.txt` 50 veces seguidas, cada una un proceso nuevo: ninguna cuesta más de dos veces la mediana de las 50 |
| K3 | **Lo demás, igual.** Todo lo anterior a la mejora 12 pasa en cada arranque, también la mejora 11 |
| K4 | **Medido**, en la misma máquina emulada: los ciclos que tarda el núcleo en dar una pila, con la puesta a cero, y la mediana y la peor de las 50 de K2 |

Antes de medir se pasaron dos arranques de desarrollo (`ONLY=M12`, que nunca cuentan). Con el
cambio, los cuatro criterios pasaron. Sin la puesta a cero, en un arranque hecho a propósito, K1
falló como debía: «its 16 KiB are zeros (FAILED)».

**Resultado (2026-11-03): cumplida**, los cuatro criterios. Lo comprueba `bash kernel/run.sh` (la
misma tanda que cumple la mejora 11): los 3 arranques normales pasan, y también los de N11 (T1 y
T2), las cadenas de las mejoras 7 y 8, `kernel/m11.sh` y los casos que se comparan con Linux y con
Windows 10. Los brutos están en [`evidence/mejora12/`](evidence/mejora12/), con lo que vio Windows en
`windows.log`.

| # | Resultado |
|---|---|
| K1 | ✓ En los 3 arranques, a la pila le tocaron los 4 marcos llenos de `0xA5` al primer intento, y sus 16 KiB eran ceros |
| K2 | ✓ Las 50 órdenes, con 1000 de 1000 aperturas cada una. Medianas de 405 318, 399 128 y 399 337 ciclos; las peores, 439 872, 481 327 y 450 429: ninguna llegó a 1,21 veces su mediana |
| K3 | ✓ Todo lo anterior pasó en cada arranque, la mejora 11 también |
| K4 | ✓ Abajo |

| Medido, en la misma máquina emulada | Hélix (3 arranques) |
|---|---|
| Dar una pila del núcleo, con la puesta a cero (16 seguidas) | 501 948, 526 666 y 140 945 ciclos cada una; en el arranque de desarrollo, 46 364 (y 45 155 sin ponerla a cero) |
| `linux-check abre 1000`, 50 procesos nuevos (K2) | medianas de 399 128 a 405 318 ciclos; la peor, 481 327 |

**Cómo hay que leerlo**:
- **La lentitud de la mejora 11 no volvió**: en las tres tandas anteriores, 2 de 9 arranques se
  toparon con ella. Ahora, ninguna de las 150 órdenes de K2, ni C1.
- **Dar una pila cuesta más en un arranque completo** (de 141 000 a 527 000 ciclos) que en uno de
  desarrollo (46 000). Es lo esperado. Poner a cero un marco con código traducido es justo lo que
  hace a QEMU tirarlo, por el mismo camino lento, pero una vez, al dar la pila, y no durante toda la
  vida del hilo.
- **Sin código traducido de por medio, poner a cero 16 KiB cuesta poco**: en el arranque de
  desarrollo, unos 1200 ciclos de diferencia (46 364 frente a 45 155).

**Lo que la mejora 12 no cubre, y se dice**:
- **El montón del núcleo** se toma una sola vez al arrancar, y sus marcos no se ponen a cero. Si el
  firmware tuvo código en ellos, QEMU lo arrastra en todos los arranques por igual. No está medido.
- **Que el núcleo no dé la vuelta a toda la memoria** antes de volver a usar un marco: sigue
  haciéndolo.

## Hito N12 · pantalla, teclado y ratón, y un servidor de Wayland propio (fijado el 2026-11-03, antes de construirlo)

**El camino (decidido el 2026-11-03).** El escritorio de Hélix (`ui/`) es hoy una página web que
enseña WebKitGTK dentro de `cage`, sobre el Linux de Ubuntu. Para llevarlo al núcleo propio había
tres caminos:
1. Un servidor de pantalla propio, que hable Wayland (un protocolo público), y el WebKit de Ubuntu
   sin tocar sobre la personalidad Linux.
2. Reescribir el escritorio en Rust, dibujando directamente en la pantalla.
3. Primero la pantalla y la entrada, y decidir después.

Marcos dejó la decisión a esta sesión, y se tomó el camino 1:
- Es la tesis del proyecto: programas de Linux sin tocar sobre el núcleo propio, como Wine para
  Windows. Linux sigue siendo solo una personalidad.
- El escritorio sigue siendo uno, el de `ui/`, con sus pruebas (`ui/test/desktop_test.py`). El
  camino 2 lo partiría en dos, y pediría dibujar letras y gráficos desde cero.

Como el camino entero es mucho para un hito, se parte: N12 es la pantalla, la entrada y el
servidor, probado con programas de Wayland pequeños de Ubuntu; N13, el escritorio en WebKit.

**Antes de fijar esto se miró lo que piden los programas**, en Linux como herramienta de
desarrollo (Weston y sway sin pantalla, `WAYLAND_DEBUG` y `strace`):
- **`wev`** (el visor de eventos de Wayland, 1.0.0, solo con libc, `libwayland-client` y
  `libxkbcommon`): pinta su ventana con una trama fija, en franjas de 8 píxeles, y escribe por la
  salida una línea por cada evento de teclado y de ratón. Pide `wl_compositor` (con
  `damage_buffer`), `wl_shm`, `wl_seat`, `wl_data_device_manager` y `xdg_wm_base`. Sin un
  `wl_seat`, se cae.
- **`weston-simple-shm`** (Weston 13): una ventana animada que vuelve a pintar en cada cuadro.
  Pide `wl_compositor`, `wl_shm` y `xdg_wm_base`.
- **Llamadas al sistema**: las que ya tiene la personalidad Linux (`socket` y `connect` de
  `AF_UNIX`, `sendmsg` y `recvmsg` con descriptores, `poll`, `mmap` con `MAP_SHARED`), más
  `memfd_create` y `fallocate`, que aún no tiene. `wev` crea su memoria con `shm_open`, en
  `/dev/shm`.

**Diseño**:
- **La pantalla es el framebuffer que deja el firmware (GOP)**, el que hoy pinta el núcleo con sus
  barras.
  - La personalidad Linux lo da como `/dev/fb0`, con `mmap` y los `ioctl` que dicen su forma
    (`FBIOGET_VSCREENINFO` y `FBIOGET_FSCREENINFO`).
  - En cuanto un programa lo abre, el núcleo deja de pintar sus barras.
  - No hace falta driver: es memoria, como la de un BAR que el núcleo da al driver del disco.
- **El teclado y el ratón son los de virtio** (`virtio-keyboard-pci` y `virtio-tablet-pci` de
  QEMU).
  - Su driver es una tarea de Hélix en el anillo 3, como el del disco (N5), y no un código del
    núcleo.
  - El núcleo da lo que manda el driver como `/dev/input/event0` y `event1` (evdev):
    `struct input_event` por `read`, `poll`, y los `ioctl` que pida el servidor.
- **El servidor de pantalla, `helix-display`**, es un programa de Rust para la personalidad Linux
  (musl, solo la biblioteca estándar), en el disco sellado, como `helix-launch`.
  - Habla Wayland por un socket de `XDG_RUNTIME_DIR`. Da `wl_compositor`, `wl_shm`, `wl_seat`
    (teclado, con un mapa XKB «us» fijo, y ratón), `wl_data_device_manager` (sin portapapeles
    aún), `wl_output` y `xdg_wm_base`.
  - Compone en memoria y copia a `/dev/fb0`, y pinta su propio cursor.
  - Lee `/dev/fb0` y `/dev/input/event*` como en Linux, así que corre también en Linux. Ese es el
    Linux con el que se compara: **el mismo servidor y los mismos programas**, sobre el Linux 6.8
    de Ubuntu arrancado con OVMF (su `simpledrm` da `/dev/fb0` sobre el mismo framebuffer del
    firmware), con su módulo `virtio_input`.
- **En la personalidad Linux entran** `memfd_create` y `fallocate`, y `/dev/shm`. Van en la capa de
  `fs`, donde ya están los ficheros escribibles y `MAP_SHARED` (N9).
- **Los programas son los de Ubuntu, sin tocar**: `wev`, `weston-simple-shm` y sus bibliotecas
  (`libwayland-client`, `libxkbcommon`, `libffi`), cargados por el cargador de glibc (N6), en el
  disco sellado.
- **Se mide en un arranque aparte, `kernel/n12.sh`**, con los dispositivos de entrada y el monitor
  de QEMU. Cuando el arranque lo dice por el puerto serie, el host manda por el monitor la misma
  entrada a Hélix y a Linux:
  - el ratón a tres sitios de la ventana de `wev` y un clic izquierdo;
  - las teclas `h`, `o`, `l`, `a`, Mayúsculas con `a`, e Intro.

  Después toma la foto de la pantalla (`screendump`). Los arranques normales no cambian.

En QEMU con OVMF. N1 a N11 y las mejoras 6 a 12 se siguen cumpliendo en los 3 arranques normales, y
sus casos dan lo mismo que en Linux y en Windows:

| # | Criterio |
|---|---|
| Q1 | **La pantalla, del servidor.** Con `helix-display` y `wev` en marcha y la entrada mandada, la foto de la pantalla de Hélix es igual, byte a byte, a la de Linux. Y en ella, donde está la ventana de `wev`, está su trama, píxel a píxel (el host la calcula por su cuenta) |
| Q2 | **El teclado y el ratón, fuera del núcleo.** Su driver es una tarea del anillo 3. Con la misma entrada, `wev` escribe lo mismo en Hélix que en Linux, línea a línea, salvo los tiempos (`time:`): entradas en la ventana, movimientos, el clic, las teclas con sus caracteres («h», «o», «l», «a», «A»), las Mayúsculas en los modificadores e Intro |
| Q3 | **Programas de Wayland de Ubuntu, sin tocar.** `wev` y `weston-simple-shm`, con sus bibliotecas de Ubuntu, conectan y dibujan. `weston-simple-shm` hace al menos 10 cuadros, a la vez que `wev` |
| Q4 | **Aislado.** Si `weston-simple-shm` muere de golpe (`SIGKILL`), el servidor sigue, quita su ventana y atiende al siguiente: un segundo `wev` conecta y recibe su configuración |
| Q5 | **Lo demás, igual.** N1 a N11 y las mejoras 6 a 12 pasan en los 3 arranques normales |
| Q6 | **Medido**, en la misma máquina emulada, con el mismo servidor en Hélix y en Linux: los cuadros por segundo de `weston-simple-shm` y lo que tarda el servidor en componer y copiar la pantalla entera |

**Cómo quedó, y lo que difiere del diseño fijado (antes de medir).** Cinco arranques de desarrollo
(`ONLY=N12`, que nunca cuentan) llevaron a lo que se mide. En el último, Q1 a Q4 se cumplieron.
- **El núcleo.**
  - `/dev/fb0` y `/dev/input/eventN` son dos clases nuevas de descriptor de la personalidad Linux,
    como `/dev/null`.
  - `memfd_create` es abrir `/tmp` con `O_TMPFILE`: `fs` hace un fichero de la capa sin nombre,
    que dura mientras alguien lo tiene abierto. `fallocate` es un `TRUNCATE` que solo alarga.
  - `F_ADD_SEALS` se acepta y no se guarda.
  - `/dev/shm/X` es `/tmp/.shm-X`.
  - Los drivers de entrada duermen entre mirada y mirada con una llamada nativa nueva, `SLEEP`.
    Sin ella, un driver que sondea siempre se habría quedado la CPU.
- **Lo que no se esperaba.**
  - libxkbcommon 1.6 no arranca si no hay ninguna de sus carpetas por defecto, y `wev` se caía. En
    los dos sistemas hay `/usr/share/X11/xkb` con una nota (`kernel/xkb-note.txt`). El mapa llega
    entero del servidor, y de la carpeta no se lee nada.
  - QEMU 8.2 se cae (`abort`) con el `device` de `input-send-event` y `-display none`. La entrada
    va sin él: QEMU la da al dispositivo activo de cada clase, que es el de virtio.
  - El Linux de Ubuntu deja la consola del framebuffer para cuando alguien escriba en ella. Hasta
    entonces nadie pone el modo, y lo que se escribe en `/dev/fb0` no llega a la pantalla. Por eso
    arranca con `fbcon=nodefer` y sin cursor (`vt.global_cursor_default=0`). Es la configuración del
    Linux con el que se compara, no de Hélix.
  - `wev` escribe el número de serie de `modifiers` mal (es el grupo), por un fallo suyo de
    `printf`. Sale igual en los dos sistemas.
- **La entrada lleva una tecla más que la fijada**: F12 al final. Dice que la entrada ha
  terminado: el arranque espera a que el servidor la suelte.
- **Lo que no se compara**, y por qué:
  - **los tiempos** (`time:`);
  - **cuántos dispositivos de entrada hay**: Linux tiene además el teclado y el ratón PS/2 de la
    máquina, a los que no llega nada;
  - **por qué se fue cada cliente**: al matar a `weston-simple-shm`, Linux puede decir
    `ECONNRESET` donde Hélix dice `EPIPE`;
  - **el orden en que se van los dos `wev`** cuando se cierran a la vez.

**Lo que N12 no cubre, y se dice**:
- **Otra resolución** que la que deja el firmware, y la aceleración: se pinta con la CPU.
- **El portapapeles y arrastrar**: `wl_data_device_manager` está, pero vacío.
- **Que el driver de entrada vuelva a arrancar** si cae, como el del disco (N5.5).
- **Ventanas que se mueven o se apilan con el ratón**: el servidor las pone, una tras otra, en
  sitios fijos.
- **El sonido.**

**Primera tanda medida (2026-11-03, de 22:09 a 23:21): no cumplida.** Se pasó
`bash kernel/run.sh` con el código de `d4327f2`. Antes de empezar, el PC estaba al 8 % de CPU, y la
otra sesión, parada.
- **Lo que se cumplió, en el arranque de `kernel/n12.sh`:**
  - Q1: las dos fotos, iguales byte a byte, y la trama de `wev`, 306 991 de 306 991 píxeles;
  - Q2: 118 de 118 líneas iguales;
  - Q3 y Q4;
  - Q6, medido:

    | | `weston-simple-shm` | La pantalla entera, compuesta y copiada (mediana) |
    |---|---|---|
    | Hélix | 701 cuadros en 3,18 s | 3146 µs |
    | Linux 6.8 | 271 cuadros en 3,08 s | 3208 µs |

  También pasaron los arranques de N11, las cadenas de las mejoras 7 y 8 y `kernel/m11.sh`.
- **Lo que falló: Q5. Pasó 1 de los 3 arranques normales.**
  - **El arranque 1**, por M11.1, la C1 de la mejora 11: 532 222 ciclos por vuelta, y el máximo es
    450 000. M12.3 cae con ella, porque pide que todo lo anterior pase. El arranque 3 dio 396 220.
  - **El arranque 2** se colgó en N7.3, en `linux-check signal`, hasta que el límite de una hora lo
    cortó (exit 124). Por eso los casos de N8, N9 y N10 salen iguales a Linux «en 2 de 3
    arranques»: al 2 le faltan.

Los brutos están en [`evidence/n12/primera-tanda/`](evidence/n12/primera-tanda/). El
`serial-1.log` lo pisó el primer arranque de diagnóstico, pero sus líneas `HELIX-` están en
`run.log`.

**Qué era el cuelgue: un proceso que empezaba con pid 0.**
- **Cómo se encontró.** Se hicieron arranques de diagnóstico con `ONLY=D7`, un parche que no se
  sube (está en `diagnostico/`). Cada uno repite `linux-check signal` 320 veces, con pausas
  distintas antes del `kill` del hijo, y tiene un vigilante que vuelca la tabla del planificador
  si una vuelta tarda demasiado.
  - De los cuatro, tres se colgaron, en las vueltas 27, 42 y 26. El padre giraba en su bucle sin
    ninguna señal pendiente, y el hijo ya había terminado.
  - El tercero escribía cada llamada en el puerto serie, y no se colgó en 320 vueltas: escribir
    cambia los tiempos.
  - El cuarto usó un anillo de eventos en memoria, que no escribe nada mientras corre: cada entrada
    y salida de trampa de `linux-check`, y cada `kill`. Ahí estaba la causa (`d7-4-anillo-serial.log`).
- **Lo que pasó.**
  - El `getpid` del padre devolvió 0.
  - El hijo hizo `kill(0, SIGUSR1)` y recibió ESRCH: en Hélix no hay grupos de procesos.
  - El padre se quedó esperando la señal para siempre.
- **Por qué 0.**
  - `spawn_linux` metía la tarea en el planificador y le ponía el pid después. Se llama desde un
    hilo del núcleo con las interrupciones abiertas.
  - La entrada en el planificador se hace con las interrupciones cerradas. Un tic del reloj que
    llegue mientras tanto se atiende nada más abrirlas, y el proceso nuevo puede correr antes de
    tener su pid. `linux-check` hace sus 22 llamadas, `getpid` incluida, dentro del mismo tic.
- **Viene de N8** (`cf003f3`), cuando el pid pasó a ser del proceso y a ponerse después de
  crearlo. No es de N12. Es la primera vez que sale en una tanda medida.

**Lo que cambia, antes de la segunda tanda.**
- El pid se pone dentro de la entrada en el planificador (`sched.rs`, `insert_at`), en la misma
  sección sin interrupciones: un proceso nuevo ya no corre nunca sin él.
- Se quitan las tres asignaciones que venían después: dos en `task.rs` y la de `fork` en
  `processes.rs`. La de `fork` no tenía carrera, porque corre dentro de una llamada con las
  interrupciones cerradas.
- Con el arreglo, el mismo diagnóstico, anillo incluido: 320 vueltas y ningún cuelgue
  (`d7-5-arreglado-serial.log`).

**M11.1 en el arranque 1, sin explicar.** Ese arranque también fue más lento en N8.6 (crear y
esperar un hilo: 836 601 ciclos, frente a 512 899 en el arranque 3) y en N9.5 (1,14 veces). Lo
demás que se mide salió igual, con un ±5 %, salvo la segunda medida de N5.6, que en el 1 fue
más rápida (0,71 veces). N8.6 ya dio 885 192 una vez en la tercera tanda de la
mejora 11. No se ha encontrado por qué. Si la segunda tanda lo repite, se investiga antes de nada.

**Segunda tanda medida (2026-11-03 y 04, de 23:54 a 00:11): no cumplida.** Se pasó
`bash kernel/run.sh` con el código de `99d85fc`, el arreglo del pid incluido. Windows se vigiló a
la vez (`kernel/out/perfdiag/win.ps1`), como en la mejora 11. Antes de empezar, el PC estaba al 14 %
de CPU.
- **Lo que se cumplió:**
  - el cuelgue no volvió;
  - en el arranque de `kernel/n12.sh`, Q1 a Q4: las fotos, iguales byte a byte; la trama de `wev`,
    306 991 de 306 991 píxeles; 118 de 118 líneas iguales;
  - los arranques 1 y 2: M11.1 en 395 210 y 421 893 ciclos; el 3, en 414 165;
  - los arranques de N11, las cadenas de las mejoras 7 y 8 y `kernel/m11.sh`.
- **Lo que falló: Q5, por el arranque 3. M12.2**, la K2 de la mejora 12: de 50 `abre 1000`, cada
  uno un proceso nuevo, la mediana fue de 434 673 ciclos y el peor de 958 135. Son 2,2 veces la
  mediana, y el máximo son 2.
- **Lo que vio Windows en ese momento.** Por el tamaño de `serial-3.log`, M12.2 corrió de 00:05:11 a
  00:05:21.
  - A las 00:04:44 arrancó en el PC el cliente de un juego (Riot Client, y luego League of
    Legends).
  - De 00:05:09 a 00:05:15, las 12 CPU lógicas estuvieron al 76–100 %, y `RiotClientServices`
    llegó a gastar casi 3 CPU.
  - Antes de las 00:04, la carga media fue del 10 al 14 % (21 % en el primer minuto, el de la
    compilación); después, del 37 al 58 %.
  - Los arranques 1 y 2 (de 23:54 a 00:01) corrieron con el PC tranquilo, y pasaron.
  - Bajo TCG, el reloj de ciclos del invitado sigue al del anfitrión: si al hilo de QEMU le quitan
    la CPU, la medida crece.
- **También salió distinto, y es de Linux: N7.2, el caso 5.** Linux escribió «Terminated» y los tres
  arranques de Hélix no. Es la carrera del lado de Linux que describe N7, y que ya salió en N9 y N11.
  Como en N11, se repetirá solo el arranque de Linux. Aún no se ha hecho, porque el PC está ocupado.
- **Q6** se midió con el juego ya en marcha: `weston-simple-shm` hizo 467 cuadros en Hélix y 138 en
  Linux (701 y 271 en la primera tanda), y la composición tardó 4194 µs y 6052 µs. No vale como
  medida.

Los brutos están en [`evidence/n12/segunda-tanda/`](evidence/n12/segunda-tanda/), con lo que vio
Windows en `windows.log`.

**Estado (2026-11-04, 00:20): no cumplido.** Ninguna de las dos tandas cumplió, y los criterios no se
mueven. La tercera tanda se pasa cuando el PC esté libre: con un juego en marcha, la medida no vale y
además le quita CPU.

## Hito N13 · el escritorio de Hélix sobre su núcleo (fijado el 2026-11-04, antes de construirlo)

El escritorio de Hélix Live es hoy `ui/`, una página que sirve `ui/serve.py` en 127.0.0.1:8090.
La enseña WebKitGTK, en una ventana a pantalla completa (`os/rootfs/usr/lib/helix/desktop/kiosk.py`),
dentro de `cage` y sobre el Linux de Ubuntu. N13 lo lleva al núcleo de Hélix: el mismo `ui/` y el
mismo `serve.py`, sobre `helix-display` (N12), con el WebKit y el Python de Ubuntu sin tocar sobre
la personalidad Linux. Retirar el andamio entero, con el arranque, la instalación y el sistema
inmune en el escritorio, es N14 (se partió antes de empezar, en la sección de los hitos).

**Antes de fijar esto se miró lo que piden los programas**, en Linux como herramienta de
desarrollo. La sesión de Hélix Live corrió bajo `cage` sin pantalla, en un contenedor de Ubuntu
24.04, con `strace` y `WAYLAND_DEBUG`. Los paquetes de ese día: WebKitGTK 2.52.6, GTK 3.24.41,
GLib 2.80.0, Mesa 25.2.8 y Python 3.12.3.
- **Procesos.**
  - El quiosco, `WebKitNetworkProcess` y `WebKitWebProcess`, con unos 40 hilos entre los tres, y
    una vez `gst-plugin-scanner`, de GStreamer.
  - Unos 470 MB de memoria residente entre los tres.
  - Sin `bubblewrap` (la API 4.1 de WebKitGTK no aísla por defecto) y sin D-Bus (lo busca y
    sigue sin él).
- **Wayland.** GTK 3 se ata a `wl_compositor`, `wl_shm`, `wl_subcompositor`, `wl_seat`,
  `wl_output`, `wl_data_device_manager` y `xdg_wm_base`, y a dos opcionales
  (`zxdg_output_manager_v1` y la decoración de KDE). `helix-display` no tiene `wl_subcompositor`.
- **La red.**
  - El quiosco habla con `serve.py` por TCP a 127.0.0.1:8090: 27 conexiones al cargar.
  - GLib pide además dos sockets `AF_NETLINK`, para saber si hay red, que pueden fallar.
- **Llamadas que faltan en la personalidad.**
  - Sin alternativa:
    - `timerfd_create` y `timerfd_settime`, que WebKit usa en sus tres procesos;
    - `eventfd2`, `prctl`, `statx`, `statfs`, `fstatfs` y `sysinfo`;
    - las de prioridad (`sched_setscheduler` y sus vecinas), `getresuid` y `getresgid`;
    - `close_range`, `mremap`, `mlock`, `fadvise64`, `flock` y `fchown`.
  - Con alternativa: glibc o GLib la usan si reciben `ENOSYS`.
    - `rseq`, `clone3`, `pidfd_open` e `inotify_init1`;
    - `epoll_create1`: Python solo lo prueba al importar `selectors`, y si no está usa `poll`.
- **`/proc` y `/sys`.**
  - `/proc/self/maps`: glibc lo lee para saber dónde está la pila del hilo principal, y
    JavaScriptCore se lo pide.
  - Además `statm`, `status`, `cmdline`, `mounts` y `meminfo`, y `/sys/devices/system/cpu`.
  - Hélix no tiene un `/proc` propio, solo los enlaces de N10.
- **Dos cosas que chocan con las reglas de Hélix**, y está bien que choquen:
  - **JavaScriptCore reserva 1 GiB escribible y ejecutable a la vez** para su JIT, y Mesa compila
    sus *shaders* con LLVM (llvmpipe). Sin EGL, WebKit 2.52 no arranca («Could not create default
    EGL display»).
  - **`kiosk.py`**: los *callbacks* de PyGObject pasan por libffi, que pide una página
    escribible y ejecutable. Si se le niega, mapea dos veces un memfd, una para escribir y otra
    para ejecutar. Hélix niega las dos cosas: W^X (N4 y N9), y que solo corra código del disco
    sellado (N11).
- **Las dos tienen salida sin tocar WebKit ni Mesa.**
  - JavaScriptCore sin JIT (`JSC_useJIT=0`), con su intérprete.
  - Mesa con `softpipe`, que interpreta en vez de compilar (`GALLIUM_DRIVER=softpipe`,
    `DRAW_USE_LLVM=0`).
  - Skia dibujando en la CPU (`WEBKIT_SKIA_ENABLE_CPU_RENDERING=1`).
  - El quiosco, en C: `kernel/helix-kiosk/kiosk.c` hace lo mismo que `kiosk.py`.

  Con eso, en la traza no queda ninguna página escribible y ejecutable, ni código que no venga de
  un fichero. El escritorio se ve igual. La sonda del quiosco sigue parada dos veces: por la CSP
  de la página y por el propio quiosco.
- **Las fotos pueden ser iguales.**
  - Las animaciones se paran y la hora de la página se fija.
  - Si Skia pinta en un solo hilo (`WEBKIT_SKIA_CPU_PAINTING_THREADS=0`), dos arranques dan la
    misma foto, byte a byte.
  - Con varios hilos, difieren 10 píxeles, en un punto, en las esquinas redondeadas.

**Diseño**:
- **Los programas.**
  - `helix-display` (N12).
  - `serve.py`, en el Python de Ubuntu.
  - `helix-kiosk`, en C y nuestro, sobre el WebKitGTK de Ubuntu.
  - Los paquetes de Ubuntu, con su SHA-256, en `kernel/n13-debs.txt`, en el disco sellado.
  - Lo que los paquetes generan al instalarse (la caché de fontconfig, los cargadores de
    gdk-pixbuf, los esquemas de GLib y los módulos de GIO) se genera al hacer el disco, con las
    herramientas de Ubuntu en el ordenador de desarrollo, y se lista.
- **La configuración**, igual en Hélix y en Linux:
  - sin JIT, con `softpipe` y Skia en un hilo de la CPU;
  - sin *dmabuf* ni modo compuesto, como en Hélix Live.

  Es lo que piden las reglas de Hélix, no un arreglo para la prueba.
- **127.0.0.1 en la personalidad Linux.**
  - `AF_INET` con `SOCK_STREAM` a 127.0.0.1 es comunicación entre procesos, como un socket
    `AF_UNIX`, sin paquetes, sin IP y sin TCP. Por eso entra en el anillo 0, dentro de la línea
    fijada arriba («Qué entra en el anillo 0»). La red de verdad, con su pila, sigue fuera (N15).
  - Cualquier otra dirección da `ENETUNREACH`, y `AF_INET6` y `AF_NETLINK`, `EAFNOSUPPORT`.
- **Lo que falta de la personalidad.** Entran las llamadas de la lista que no tienen
  alternativa, cada una como dice su página de manual. Las que la tienen siguen dando `ENOSYS`.
- **`/proc`.** Lo que haga falta de `/proc/self` y de `/proc/<pid>` lo genera la personalidad con
  lo que sabe el núcleo, como `/dev/fb0`. Lo demás sigue sin estar.
- **`helix-display`**: `wl_subcompositor`, si GTK la pide de verdad, y pantalla completa para la
  ventana que la pida (`xdg_toplevel.set_fullscreen`).
- **La hora.**
  - Hoy los relojes de Hélix empiezan en el arranque, y el escritorio diría 1970.
  - `helix-boot` pide la hora al firmware (`GetTime`, de UEFI) antes de salir de él, y el núcleo
    la da como `CLOCK_REALTIME`.
  - No es un driver: la hora la da el firmware, como el mapa de memoria.
- **Se mide en un arranque aparte, `kernel/n13.sh`**, como `n12.sh`.
  - Arranca Hélix y luego el Linux 6.8 de Ubuntu con OVMF. Los dos llevan 2 GiB, el mismo
    servidor de pantalla, los mismos programas y la misma configuración.
  - La página va en modo de prueba (`HELIX_DESKTOP_TEST=1`, en `kiosk.c`): sin animaciones y con la
    hora fija.
  - Cuando el escritorio ha cargado, el host toma la foto. Luego manda la misma entrada a los dos:
    un clic en la nota rápida, las teclas `h`, `o`, `l` y `a`, y un doble clic en el icono
    «Archivos». Después, otra foto.
  - Los arranques normales no cambian.

En QEMU con OVMF:

| # | Criterio |
|---|---|
| E1 | **El escritorio, igual.** Con `helix-display`, `serve.py` y `helix-kiosk` en marcha, la foto de la pantalla de Hélix es igual, byte a byte, a la de Linux |
| E2 | **Se usa igual.** Tras la misma entrada, la segunda foto es igual, byte a byte, en los dos, y en ella está abierta la ventana de Archivos. Lo escrito en la nota llega a `serve.py`: en los dos, su carpeta de estado guarda «hola» en `Documentos/Nota rápida.txt` |
| E3 | **Programas de Ubuntu, sin tocar.** WebKitGTK, GTK, GLib, Mesa, Python y sus bibliotecas son los ficheros de los paquetes de `kernel/n13-debs.txt`, cada uno con su SHA-256 comprobado. Lo nuestro es `helix-kiosk`, `helix-display` y `ui/` |
| E4 | **Las reglas de Hélix, sin excepciones.** Ninguno de estos programas puede alternar (no están en `MAY_ALTERNATE`). Durante la sesión, el núcleo no da ninguna página escribible y ejecutable, ni ningún mapeo ejecutable que no sea de un fichero del disco sellado. Los rechazos se cuentan y salen en el puerto serie. La página no sale de la máquina: la sonda del quiosco (`HELIX_DESKTOP_PROBE=1`) dice «refused by the page's CSP» y «refused to leave the machine» |
| E5 | **Aislado.** Si `WebKitWebProcess` muere de golpe (`SIGKILL`), `helix-display` y `serve.py` siguen, el quiosco vuelve a cargar el escritorio, y la foto vuelve a ser la de E1 |
| E6 | **La hora de la máquina.** Con el reloj de QEMU a una hora fija, `date` en Hélix da esa hora más lo que lleva arrancado, con 5 s de margen por el firmware y el cargador. En Linux, igual |
| E7 | **Lo demás, igual.** N1 a N12 y las mejoras 6 a 12 pasan en los 3 arranques normales |
| E8 | **Medido**, en la misma máquina emulada, en Hélix y en Linux: lo que tarda el escritorio en cargar desde que arranca el quiosco, y la memoria que usa la sesión |

**Lo que N13 no cubre, y se dice**:
- **El sistema inmune del núcleo en el escritorio**, instalar, apagar y el primer arranque: es
  N14. Hasta entonces, el escritorio dice «No estoy conectado».
- **La red** (N15).
- **El JIT de JavaScript y la aceleración gráfica.**
- **Más de una ventana movida con el ratón, y el sonido.**

**Estado (2026-11-04, 13:00): en construcción.** Ocho arranques de desarrollo (`ONLY=N13`, que nunca
cuentan), solo de Hélix. Llegan a esto: `helix-display` a pantalla completa, `serve.py` en el Python
de Ubuntu sirviendo en 127.0.0.1, GTK abriendo la ventana del quiosco y WebKit lanzando su proceso
de red, que se para con una comprobación suya (un `int3`) por una causa aún sin ver. Lo que salió
por el camino, y difiere del diseño fijado o no se esperaba:
- **La configuración**, igual en los dos: además de lo fijado, GStreamer sin plugins
  (`GST_PLUGIN_SYSTEM_PATH_1_0` a una carpeta que no existe). WebKit arranca igual, y la sesión
  abre 441 ficheros en vez de 593.
- **El modo de prueba del quiosco**, además de lo fijado: con `SIGUSR1` para los temporizadores de
  la página y la pinta entera otra vez («settled»). Sin eso, cada temporizador repinta una parte, y
  10 píxeles de las esquinas de las tarjetas salen ±1 según cuál fue la última (en un mismo
  arranque, A, A, B, A, A, B, A). Con eso, 14 fotos de dos arranques, iguales.
- **La lista de paquetes** (`kernel/n13-debs.sh`): los dueños de lo que la sesión abrió en la sonda,
  más `python3.12-minimal` (la sonda lanzó `python3`, un enlace de otro paquete) y
  `shared-mime-info`. gdk-pixbuf sabe el formato de una imagen por la detección MIME de GIO, y GTK
  carga así los iconos de su barra de título; bajo `cage`, con decoraciones del servidor, no cargó
  ninguna.
- **`/sys`**: las CPUs que hay (`online` y `possible`), que leen glibc, GLib y WebKit, como los
  ficheros de `/proc`.
- **Lo que no se esperaba**:
  - **`/dev/urandom`**: el generador aleatorio de WebKit lo abre, y se para con `CRASH()` (escribe
    en 0xbbadbeef) si no está. La personalidad lo da, como `/dev/null`, con lo que da `getrandom`.
  - **AVX**: libatomic elige sus operaciones atómicas de 16 bytes con AVX si CPUID dice que la CPU lo
    tiene, sin mirar si el sistema guarda sus registros (OSXSAVE). Hélix no lo activaba, y la
    instrucción daba `#UD`. Ahora el núcleo activa AVX y guarda sus registros con XSAVE (x87, SSE y
    AVX), como Linux. Así glibc, Skia y los demás van por el mismo camino de código en los dos
    sistemas.
  - **Un fallo en un hilo de un proceso de Linux paraba solo ese hilo**, y los demás seguían: el
    proceso no terminaba nunca. Ahora termina entero, como con la señal en Linux sin manejador.
  - **`madvise` no hacía nada.** `MADV_DONTNEED` y `MADV_FREE` devuelven ya las páginas de la memoria
    anónima privada, que vuelve a cero al tocarla, como en Linux (el `calloc` de glibc cuenta con
    ello en las arenas de sus hilos).

Los criterios no se mueven. Falta que el escritorio cargue, el lado de Linux de `kernel/n13.sh`, y
después la tanda medida, con el PC libre.

**Estado (2026-11-14): el escritorio carga, se dibuja y recibe la entrada sobre el núcleo propio; N13
sigue en construcción.** Arranques de desarrollo (`ONLY=N13`, solo Hélix salvo donde se dice), en la
cuarta tanda (`docs/ampliacion.md`). Lo que paraba el escritorio, por orden de aparición:
- **El `int3` del proceso de red no era de WebKit sino de GLib.** La traza (`TRACE=1`) copia ahora al
  puerto serie lo que los programas trazados escriben en su salida de error, y con eso salió:
  «Settings schema 'org.gnome.system.proxy' is not installed». Lo pide el resolvedor de proxy de GNOME
  de `glib-networking`, y GLib para el proceso (`g_error`, que acaba en `int3`). La sonda de Linux
  tenía el paquete `gsettings-desktop-schemas`; la lista de `kernel/n13-debs.sh` no, porque solo toma
  los dueños de los ficheros que la sesión abre, y la sesión solo abre el fichero de esquemas
  compilado, que se hace al hacer el disco. Ahora está en la lista (46.1-0ubuntu1, el de la sonda).
  No era cosa del núcleo.
- **Un `int3` en el anillo 3 daba `#GP`**, porque la puerta del vector 3 era de anillo 0. Ahora es un
  punto de ruptura (`#BP`) que termina el programa con `SIGTRAP`, como en Linux.
- **WebKit mataba cada proceso web por su memoria**: «Unable to shrink memory footprint of process
  (70833 MB) below the kill thresold (8192 MB)». JavaScriptCore reserva decenas de GiB que no toca, y
  `/proc/<pid>/statm` decía residente todo lo mapeado. Ahora dice las páginas que hay de verdad en la
  memoria, y cuáles son de un fichero o compartidas (lo que WebKit resta); `stat` y `status`, igual.
- **`lseek` en un fichero de `/proc` daba `ESPIPE`.** El monitor de memoria de WebKit (en el quiosco)
  rebobina `/proc/meminfo` con `fseek` antes de cada lectura, y paraba con «Failed to get the memory
  usage». Ahora `lseek` y `pread` van como el `seq_file` de Linux: al volver al principio, el fichero
  se hace otra vez con lo que sabe el núcleo en ese momento.
- **El reloj del núcleo se atrasaba.** Contaba las interrupciones del temporizador, y una que llega
  mientras la anterior espera, o con las interrupciones cerradas, se pierde. Con la traza, que escribe
  mucho por el puerto serie (milisegundos cada línea bajo emulación, con las interrupciones cerradas),
  el núcleo contaba ocho veces menos tiempo que el reloj de QEMU: cada espera, cada plazo y cada medida
  de N13 (E6 y E8 leen estos relojes) salían mal. Linux lleva la hora con el TSC. Ahora el núcleo mide
  al arrancar el TSC contra la cuenta del temporizador del APIC, y cada interrupción pone los ticks en
  lo que dice el TSC (y nunca menos de uno más). Es un cambio del diseño de los relojes («los ticks del
  núcleo»): siguen siendo ticks, pero ya no se pierden.
- **`serve.py` creció**: lee `setup-lists.json` al arrancar, y `kernel/n13-tree.sh` copiaba una lista
  fija de ficheros de `ui/`. Ahora copia todos los de `ui/` salvo su README y lo que deja una ejecución
  (`*.local.*`).
- **`helix-display` no tenía ventanas emergentes.** GTK hace con `xdg_popup` los avisos de los
  elementos con título (un *tooltip*, al dejar el ratón encima) y los menús. `helix-display` no creaba
  ese objeto, y la siguiente petición de GTK sobre él lo hacía echar al quiosco («a request to object
  28, which is not there»), que terminaba. Ahora las crea, las pone sobre su ventana donde dice su
  `xdg_positioner` (de sus restricciones, solo deslizarlas dentro de la pantalla), y una pulsación
  fuera de ellas las cierra (`popup_done`). Igual en Linux: es el mismo programa. (En la rama de la
  tanda, el `helix-display` de C1 ya trae sus propias ventanas emergentes.)
- **El SHA-256 del sello pesaba.** Con un perfil por muestreo (QMP, `info registers` cada 50 ms)
  mientras cargaba el escritorio: un 31 % del tiempo en `fs`, y de eso dos tercios en su SHA-256, que
  comprueba cada contenido del disco sellado la primera vez que lo lee (N11); un 16 % en
  `sched::switch`. El SHA-256 de `helix-user` usa ahora las instrucciones SHA de la CPU si CPUID las
  tiene (QEMU las emula enteras), con la respuesta conocida de «abc» comprobada antes; si no, el código
  de siempre. El arranque hasta el quiosco bajó de 20 s a 15 s, y la carga unos 2 s. La CPU de este PC
  no las tiene: en él, nada cambia.

Lo que cambia del procedimiento de la prueba (no de los criterios), y por qué:
- **El asistente del primer arranque (hito I, `ui/setup.js`)** llegó después de fijar la entrada de
  E2, y tapa el escritorio hasta que se completa: los clics y las teclas de E2 iban a él.
  `n13-steps.sh` lo da por hecho en la carpeta de estado antes de arrancar `serve.py`, en los dos
  sistemas. Y **Archivos pide permiso** la primera vez que se abre (`askGrant`): el doble clic de E2
  abría ese diálogo, no la ventana. `n13-steps.sh` deja el permiso dado en la composición de la que
  parte `serve.py`.
- **`linux-check kill-named`** dice el nombre como lo guarda `comm` (15 bytes, como Linux:
  «WebKitWebProces»); `tests_n13.rs` buscaba el nombre entero.
- **El lado de Linux de `kernel/n13.sh` no había corrido nunca.** Su `initramfs` va comprimido con
  `gzip` (sin comprimir, 480 MiB, Linux decía «Initramfs unpacking failed: write error», muy
  probablemente por no caber con sus ficheros en sus 2 GiB; son los mismos ficheros), y su `init`
  levanta `lo`, como hace todo Linux al arrancar (sin eso, 127.0.0.1 era «Network is unreachable»).
- **Los pasos esperan a «shell loaded: http://127.0.0.1:8090/»**: la página de error del quiosco
  también dice «shell loaded», sin dirección, y se tomaba por el escritorio.
- **Pausas en la entrada de E2** (4 s entre el clic, las teclas, el ratón a Archivos, el doble clic y
  F12): seguidos, en Hélix y en Linux por igual, la nota guardaba «ol» y el doble clic no abría nada.
  WebKit manda a la página los eventos del ratón y los del teclado en dos colas, cada una esperando a
  que la página tome el anterior; lo más probable es que bajo emulación una tecla adelantara al clic.
- **Tras matar el proceso web, 30 s antes de asentar la página** (eran 10): en Linux la ventana
  Seguridad aún no se había vuelto a abrir a los 10 s, y asentar para los temporizadores de la página.

**Medido en esos arranques de desarrollo** (no es la tanda; con otras ramas compilando en el mismo PC,
así que aproximado), sin la traza y con el reloj ya arreglado. El último completo, Hélix y Linux:
- **E1: las fotos del escritorio de Hélix y de Linux son iguales, byte a byte.** E4 pasa: ninguna
  página escribible y ejecutable, ningún código que no sea del disco sellado, y la sonda dice las dos
  cosas. E5: tras matar el proceso web, cada foto vuelve a ser la de E1. E6: la hora, dentro de los
  5 s en los dos. El arranque de prueba de Hélix dice PASS (N13.4 y N13.5).
- **E2 no**: en Hélix, tras la entrada, está abierta la ventana de Archivos y la nota guarda «hola»;
  en Linux, la nota guarda «hola» pero el doble clic no abrió Archivos. En el arranque anterior fue al
  revés con la nota (Hélix «hol», Linux «hola»). La entrada de E2 bajo emulación depende del momento
  en los dos sistemas; en Hélix además llega tarde a veces (abajo).
- **Lo que tarda (E8, aún sin medir de verdad)**: del arranque del quiosco a la página cargada, 24,0 a
  26,6 s en Hélix, 12,0 a 17,2 s en Linux, que lee sus ficheros de la memoria (el `initramfs`) y no
  comprueba ningún sello. Del arranque del núcleo de Hélix a la primera foto, unos 80 s del reloj del
  ordenador.
- **La entrada llega tarde en Hélix, a veces.** En la vista previa (`PREVIEW_MODE=desktop`): tras
  escribir «hola» en la nota y esperar 10 s, la pantalla decía «ho»; al mover el ratón, sin más, salió
  «hola». Lo último de una ráfaga de entrada se queda parado en algún punto hasta que llega otro
  evento. En Linux no se ha visto. Sin encontrar todavía dónde; lo revisado (las esperas de `poll`, los
  eventfd, los timerfd, los futex, los sockets y el driver de virtio-input) despierta bien.
- **La vista previa en modo escritorio funciona**: `ONLY=PREVIEW PREVIEW_MODE=desktop RUNS=0 bash
  kernel/run.sh`, en http://localhost:8080, con la hora de verdad, el asistente del primer arranque,
  la nota y el permiso de Archivos usados con el ratón y el teclado de la página.

Las fotos y las líneas del puerto serie, en `docs/evidence/n13/2026-11-14/`. Los criterios no se
mueven. Falta: encontrar por qué la entrada se queda parada en Hélix, que E2 salga igual en los dos,
y la tanda medida (E3, E7 y E8 con ella), con el PC libre.

**Nota del 2026-11-15: la entrada no se pierde, el escritorio es lento en los dos.** Un arranque de
desarrollo (`ONLY=WAKES RUNS=0 bash kernel/run.sh`, `kernel/wakes.sh`, `wakes.rs`; no es una
prueba) arranca el escritorio, escribe «hola» en la nota sin nada detrás y hace fotos; y lo mismo en
Linux, con la misma entrada:
- **En los dos igual:** a los 10 s la nota dice «h»; a los 60 s, «hola». El escritorio tardó en
  terminar de arrancar (su `GET /apps`) 258 s en Hélix y 305 s en Linux.
- **Ningún despertar perdido.** Cada medio segundo el núcleo mira cada hilo de Linux que espera en
  una llamada (`poll`, `epoll_wait`, lecturas, escrituras, `futex`) y si lo que espera ya está. En
  toda la ejecución no salió ninguno.
- **Quién tiene la CPU.** El núcleo anota en cada tic del reloj qué hilo corría y dónde. Con el
  escritorio en marcha, el proceso web de WebKit tiene el 99 % (9387 de 9496 tics), casi todo en el
  código de `libwebkit2gtk` (no en JavaScriptCore): pintar la página en la CPU, con Skia, bajo
  emulación sin KVM.

Así que lo de «ho» hasta mover el ratón era la página atrasada, no un evento parado: en Linux pasa
igual. Lo que hay que arreglar es lo que cuesta pintar el escritorio en la CPU (va a la quinta tanda,
docs/ampliacion.md).

**En la pasada final** (2026-11-21, `ONLY=N13 RUNS=0` con `tanda5` entera, `426cacc`; no es la
tanda, y el PC estaba en uso): pasa todo lo que mira una pasada.
- **E1**: las fotos del escritorio de Hélix y de Linux, iguales byte a byte.
- **E2, por primera vez**: tras la entrada, las fotos iguales; Archivos abierto («settled; windows:
  Seguridad, Archivos») y la nota guarda «hola», en los dos. Con el escritorio ligero de Z1 la
  página ya no va atrasada.
- **E5**: tras matar el proceso web, cada foto vuelve a ser la de E1. Las 36 líneas «N13 ...»,
  iguales. **E6**: la hora, a 3,0 s en Hélix y a 4,8 s en Linux (como mucho 5).
- **E8** (medido, no juzgado en una pasada): la página cargada 27,6 s después de arrancar el
  quiosco en Hélix y 20,2 s en Linux; la sesión tomó 526 752 KiB de memoria libre en Hélix y
  21 608 KiB en Linux, que tiene sus ficheros en el `initramfs` (ya contados antes) y no en la caché
  de un disco.
- El arranque de prueba de Hélix: N13.4 (ninguna página escribible y ejecutable, ningún código que
  no sea del disco sellado) y N13.5 (el proceso web matado y la página asentada otra vez), PASS.

Falta la tanda: E3, E7 y E8, con el PC libre. E7 no se cumple en esta pasada: en el arranque
completo (`RUNS=1`), todo pasa menos M11.1, la medida de la mejora 11 (su nota, abajo), y M12.3, que
cae con ella.

## Hito N14 · se retira el andamio: Hélix, sin Linux debajo (fijado el 2026-12-03, antes de construirlo)

El 2026-12-03, con Hélix ya público, Marcos pidió seguir por N14, y desde un Mac con Apple Silicon
(QEMU sin KVM, con las imágenes amd64 de Docker por Rosetta: `AGENTS.md`). Hasta hoy, lo que una
persona arranca es Hélix Live (`os/`), sobre el núcleo Linux de Ubuntu. N14 lo cambia por Hélix
sobre su propio núcleo.

**Lo que ya hay** (piezas construidas, sin su tanda): el arranque del sistema hasta la pantalla de
entrada (B1), las sesiones (L1), el escritorio (N13), las cuentas (U1, U2), el instalador (I1), el
apagado (E1) y los ajustes (S2).

**Lo que falta**, mirado en el código antes de fijar esto:
- **No hay una imagen que una persona arranque.** Las pruebas arrancan una carpeta de arranque
  (`fat:rw` de QEMU) y un `disk.img` aparte, y solo `b1.sh` y `preview.sh` ponen `system.boot`.
- **El sistema inmune está apagado en el arranque del sistema** (`startup.rs`, `immune::stop` de
  las dos personalidades), y lo aprendido no se guarda en ningún sitio.
- **El motor aprende de las tareas que terminan.** Los procesos del escritorio no terminan, así que
  no enseñarían nada, y lo aprendido crece sin límite.
- **El escritorio no está conectado.** `helix-session` arranca `serve.py` sin `--control`, y el panel
  de Seguridad dice «No estoy conectado». `/proc/helix/immune` da el modo y el nivel de cada tarea;
  las explicaciones solo salen por el puerto serie.
- **Apagar no guarda.** Nada hace `sync` antes de S5: lo escrito desde el último commit de la capa se
  pierde (E1 lo dejó fuera).
- **Las cuentas de prueba** (`helix` y `ana`, con contraseñas conocidas) van en el disco que instala
  I1.

**Diseño**:
- **Una imagen**, `kernel/n14-image.sh` → `out/helix.img`: una GPT con la partición de arranque (el
  cargador, el núcleo con su sello y `system.boot`), el disco sellado y un volumen de datos vacío.
  La hace `helix-install --image`, el mismo código que instala. Ni un núcleo Linux ni ningún
  programa que el disco sellado no liste.
- **El primer arranque, sin cuentas**: con el volumen de datos vacío, la pantalla de entrada abre el
  asistente del primer arranque (hito I), que pide el nombre y la contraseña y crea la cuenta de la
  persona (U2). La primera cuenta no necesita aprobación: no hay nadie más, y quien está delante es
  quien la crea.
- **El sistema inmune, encendido**: la ley bloquea desde el primer momento. En el primer arranque,
  los dos motores aprenden durante una ventana fija de uso (como el hito C: 120 s desde que se abre
  el escritorio). El motor aprende también de las tareas que siguen vivas, por ventanas de sus
  llamadas, con un límite fijo de memoria. Después guarda lo aprendido en
  `/home/.helix/immune` (del usuario 0, en un formato propio: el núcleo compila el motor sin
  `serde`) y vigila. Los arranques siguientes cargan lo guardado y vigilan desde el principio.
- **El escritorio, conectado**: un `serve_immune.py` lee `/proc/helix` y rellena `/state` con lo
  que el panel ya sabe pintar. Las explicaciones de las escaladas pasan a `/proc/helix/immune` (líneas
  nuevas en un fichero que ya existe: SYS.5 cuenta 8 ficheros). Relajar una medida sigue siendo solo
  de la persona (R3): el panel propone y la consola de la persona aprueba (P1).
- **Apagar guarda**: el gestor del sistema hace `sync` del volumen de datos antes de pedir S5 o el
  reinicio.
- **Lo aprendido cubre toda la ventana, no solo su principio** (decidido el 2026-12-07, al
  construir N14.7): el presupuesto de lo que se guarda al aprender (`Recorder`, N14.3) se gastaba
  con **las primeras** llamadas, y luego no se guardaba nada más. En el lado de Hélix se llenaba
  arrancando el sistema, así que los 120 s de uso de la persona **no se aprendían nunca**: el
  registro lo decía (`Helix: learned 524288 calls in 67 traces (the budget was reached)`, contra
  499406 del lado Linux, que no lo llenaba). Después, vigilando, el motor juzgaba al servidor de
  ficheros del escritorio contra lo que ese servidor hizo arrancando, y lo **congelaba** por una
  ráfaga normal de `unmap`. Ahora los segmentos de cada tarea van en un **anillo**: al llegar al
  presupuesto, la tarea que más tiene suelta su segmento más viejo y entra el nuevo, así que cada
  tarea guarda su vida más reciente y ninguna ahoga a las demás. La memoria sigue acotada igual
  (N14.3). El segmento se suelta entero, porque el motor juzga secuencias: diezmar las llamadas le
  enseñaría secuencias que nadie hizo.
  El anillo va **por tarea y por programa**, no solo por tarea (corregido el 2026-12-10): una tarea
  que hace `execve` conserva su número, y con el anillo por número todo lo que hacía después se
  aprendía con el nombre del programa de antes. El perfil de `WebKitWebProcess` se quedaba sin su
  propio arranque, y el arranque siguiente lo congelaba nada más empezar (`prctl`, `getrandom`,
  `brk`, `access`…: el cargador de Linux, que nunca había visto bajo ese nombre).
  Y el anillo **no suelta el arranque** (corregido el 2026-12-10): en el lado de Hélix el
  presupuesto se llena, y los segmentos que `fs` hizo mientras arrancaba el sistema eran sus más
  viejos, así que se iban. El arranque siguiente, que empieza igual, encontró a `fs` haciendo lo
  que había olvidado y lo limitó. Ahora la primera mitad del presupuesto se guarda tal como llega
  y no se suelta nunca —el arranque del sistema y el de la sesión, que todos los arranques
  repiten—, y solo la otra mitad es el anillo de lo más reciente.
- **La imagen de la persona no lleva los servicios de las pruebas** (encontrado el 2026-12-10, en
  la tanda de N14): `/etc/helix/services` eran los de la mejora 9 (`eco`, `mira`, `latido` y `cae`,
  que se cae a propósito y se arranca otra vez sin fin) y `services.d/pruebas` el de S1, todos
  `linux-check`. En la imagen de una persona tenían la máquina emulada ocupada, y el motor aprendía
  `linux-check` —el intruso de N14.5— como un programa normal de la máquina: la shell inversa se
  quedaba en «registrar». Con `IMAGE=1` no entran (`kernel/services-person.txt`), como no entran
  las cuentas de prueba, y `n141.py` comprueba que ningún servicio del disco sellado ejecuta
  `linux-check`.
- **El motor sabe qué programa lanzó cada programa** (decidido el 2026-12-10, al ver que la shell
  inversa de N14.5 se quedaba en «registrar»): `helix-immune` reconoce un **linaje nuevo** —un
  programa que ejecuta otro que nunca se le vio ejecutar, como `linux-check` lanzando `sh`, que es
  justo lo que hace una shell inversa— y lo sube a «vigilar» (`Reason::NovelLineage`, el motor de la
  fase 1). Pero el núcleo nunca se lo decía: en `execve` le mandaba «terminó» y «aparece otro», y
  aprendía sin linajes. La shell inversa, un programa sin experiencia en esta máquina, se juzgaba
  solo por el modelo general, con los umbrales del primer arranque, y no pasaba de «registrar».
  Ahora:
  - **Al aprender**, cada `execve` cierra la traza de la tarea y apunta el par (programa de antes,
    programa nuevo); los pares van a `train_and_calibrate` y se guardan con lo aprendido (el formato
    ya los llevaba).
  - **Al vigilar**, `execve` es el evento `Exec` del motor: el linaje se mira contra lo aprendido.
  - Lo que se gana: la shell inversa es un linaje que la máquina nunca tuvo. Lo que cuesta, y se
    dice: un programa que la persona lanza por primera vez después de aprender desde otro (la
    primera Terminal: `python3.12` → `sh`) sube a «vigilar» —guarda su traza, no se le frena—.
- **Con pocas trazas, el umbral no es el máximo visto** (decidido el 2026-12-10, en la tanda de
  N14 de ese día, con el anfitrión cargado): en el segundo arranque, `fs` y `virtio-blk` subieron
  a «limitar» en cuanto salió la pantalla, por 2,2 a 2,5 bits contra un umbral de 2,1, y con ellos
  limitados el escritorio se volvía lentísimo. El lado de Hélix aprende unas 67 trazas; para que
  «vigilar» salte en uno de cada 200 procesos normales hacen falta al menos 200, así que la
  calibración ponía el umbral justo por encima del pico más alto que vio (y el de «limitar» igual
  que el de «vigilar»). Un arranque un poco distinto lo pasa. Ahora, cuando las trazas no bastan
  para la tasa pedida, el umbral es el pico más alto más su distancia a la mediana
  (`Thresholds::calibrate_with`, `widen_when_few`, que el laboratorio no usa). Lo que cuesta, y se
  dice: con lo poco que aprende un primer arranque, el motor vigila más de lo que frena; frenar y
  aislar quedan para lo que se sale mucho, y para la ley, que no depende de aprender.
- **Una racha de esperas es una espera** (decidido el 2026-12-10, después del ensanchado, que no
  bastó: en la tanda siguiente `fs` llegó a «aislar» en el segundo arranque, con 4,9 bits contra
  umbrales de 1,9 a 4,0). `virtio-blk` espera su disco sondeando, con rachas de `yield` cuyo largo
  es el tiempo que espera; son cientos de miles de llamadas que se comían el presupuesto de lo
  aprendido, también su primera mitad, y el arranque de `fs` no cabía en él. Ahora una llamada de
  esperar (`yield`, `sleep`) justo después de la misma no se le cuenta al motor: la racha cuenta
  como una. No se quitan del todo: el servicio torcido de N3.4 gira con `time`, `nothing` y
  `yield`, un ciclo de llamadas distintas, y el motor lo tiene que seguir viendo entero.
- **Lo aprendido se guarda antes de vigilar** (decidido el 2026-12-10): el primer arranque
  entrenaba un motor, lo ponía a vigilar y luego guardaba lo aprendido en `/home/.helix/immune`;
  el motor de Hélix juzgaba así a `fs` escribiendo ese fichero, algo que nunca hizo mientras
  aprendía, y lo subía a «vigilar». Guardar lo aprendido es un acto del propio núcleo. Ahora los
  dos motores se entrenan, se guarda lo aprendido, y solo entonces vigilan
  (`immune::trained` y `begin_watching`). Mientras entrena y guarda, el motor no vigila —ya era
  así durante el entrenamiento—; **la ley sigue bloqueando todo el rato**.
- **Al empezar a vigilar, el motor conoce a quien ya corre** (encontrado el 2026-12-07, al
  construir N14.7): el motor aprende el programa de cada tarea por un evento `Appears`, y
  `appears` solo lo manda si ya está vigilando. Las tareas que arrancó el propio arranque —el
  teclado, los ficheros, la red, la pantalla— ya corrían mientras aprendía, así que al pasar a
  vigilar eran **desconocidas** para él: sus llamadas llegaban sin nombre, se juzgaban como `?`
  contra el perfil general en vez de contra lo aprendido de cada una, y una ráfaga rara de una
  de ellas la subía los cuatro escalones. En el primer arranque de N14.7, dos tareas del sistema
  (3 y 5, una docena de `unmap` seguidos) quedaron **congeladas** un momento después de entrenar,
  y el escritorio dejó de responder: una falsa alarma de las que N14.4 prohíbe, que la tanda de
  N14 del 03-12 no vio porque su escritorio no hizo esa ráfaga. Lo aprendido sí guarda las
  llamadas por el nombre de cada tarea (`Recorder::call`), así que el perfil las tenía; lo que
  faltaba era decirle al motor qué tarea es cada programa. Ahora, al empezar a vigilar —lo
  aprendido en este arranque (`watch_from`) o lo guardado de otro (`watch_saved`, todos los
  arranques siguientes)—, se le presenta cada tarea viva con su nombre
  (`immune::introduce_the_living`).
- **La aprobación de la persona vale como prueba** (decidido el 2026-12-07, al construir N14.7):
  mientras el motor vigila, una tarea cuyo propio acto aprobó la persona en su consola —instalar
  Hélix en un disco (I1) o instalar un paquete (A3), las dos propuestas cuya aprobación es permiso
  para la tarea que la propuso— **se registra y no se frena**. El motor dice lo que ve, con su
  explicación, y el núcleo no aplica la medida (`person::vouched`, `immune::apply`). La razón:
  copiar 700 MB en crudo a un disco es justo lo que el motor no vio al aprender, y la persona ya
  decidió que eso es lo que quiere; R3 pide una persona solo para *relajar* una medida, y aquí la
  relajó ella, explícitamente, delante de la pantalla. Lo que no cambia:
  - **La ley sigue bloqueando en el núcleo.** Ninguna aprobación la toca: si el instalador rompiera
    una regla, la llamada se bloquea igual, y lo que no se aplica es solo la medida del motor.
  - **Queda registrado.** La escalada que el motor pidió se cuenta y se explica en
    `/proc/helix/immune`, como «registrar», y el escritorio la enseña (N14.6). No se esconde.
  - **Solo esa tarea.** Los números de tarea no se reutilizan (`sched.rs`, `next_id`), así que vale
    para la que propuso y para ninguna otra; las demás clases de propuesta (la ley, la red, el
    reloj, una cuenta) cambian ajustes del sistema, no avalan lo que hace una tarea, y quedan fuera.
- **Leer el reloj no es una llamada para el motor** (decidido el 2026-12-10, al perseguir la falsa
  alarma que dejó N14.7): en el primer arranque del disco instalado, el motor congeló
  `WebKitWebProcess` justo después de aprender, por unas setenta llamadas `time` seguidas. Con la
  traza del núcleo (`TRACE=1`, `trace::time_called`) se vio quién las hace: las 201 llamadas
  trazadas salen del mismo sitio, el gestor de fuentes de WebKit (Skia) pidiendo a fontconfig una
  fuente que tenga un carácter que la principal no tiene. Cada consulta lee el reloj varias veces:
  8 o 9 llamadas lo normal, y unas 95 cuando el texto trae varios caracteres así (17 ráfagas de
  esas en un arranque). Acaban solas: no es un bucle de espera. Un texto nuevo pintado después de
  aprender basta para una ráfaga más larga que las aprendidas, y el escritorio queda congelado.
  En Linux esas llamadas **no entran en el núcleo**: las contesta el vDSO, en la memoria del
  programa. Un sensor sobre Linux —el de la fase 1, con el que se diseñó el motor— nunca las ve.
  Hélix no tiene vDSO, así que aquí cada una es una llamada, y el motor aprendía y juzgaba
  algo que en Linux no existe. Ahora el núcleo no le cuenta al motor las llamadas que Linux
  contesta en el vDSO (`linux.rs`, `answered_without_the_kernel`): `time`, `gettimeofday`, y
  `clock_gettime` y `clock_getres` de los relojes que el vDSO sirve (el tiempo de CPU de un
  proceso o de un hilo sí entra en el núcleo en Linux, y aquí sí se cuenta). Lo que no cambia:
  - **La ley no lee el reloj**: ninguna regla habla de esas llamadas, y poner el reloj
    (`clock_settime`, `settimeofday`) sigue siendo una llamada como las demás, y de la persona (P1).
  - **Se siguen contando** en las llamadas de cada tarea (`/proc/helix/tasks`): lo que no hacen es
    llegar al motor, ni al aprender ni al vigilar.
  - **Solo la personalidad de Linux.** Las tareas propias de Hélix no tienen esas llamadas.
  - Lo que se pierde, y se dice: un programa que solo lee el reloj en bucle es invisible para el
    motor, como lo es en Linux. Gastar CPU no es lo que el motor juzga.
  Un vDSO de verdad haría lo mismo y además ahorraría la entrada al núcleo; es otro paso.

En QEMU con OVMF, sin KVM:

| # | Criterio |
|---|---|
| N14.1 | **Una sola imagen, sin Linux.** QEMU arranca `helix.img` sin ningún otro disco ni carpeta. En la imagen no hay un núcleo Linux, ni una cuenta con contraseña conocida, ni un fichero de arranque de prueba. Hecha dos veces desde el mismo commit, es la misma byte a byte |
| N14.2 | **El primer arranque.** Sin cuentas, sale el asistente. Con un nombre y una contraseña nuevos, crea la cuenta y abre su escritorio. Al arrancar otra vez sale la pantalla de entrada con esa persona, y entra con su contraseña |
| N14.3 | **Aprende en su primer arranque.** Mientras aprende, `/proc/helix/immune` dice `learning` y cuánto le falta. Al acabar dice `watching`, y `/home/.helix/immune` existe. En el arranque siguiente vigila desde el principio, sin volver a aprender. La memoria de lo aprendido no pasa de su límite |
| N14.4 | **Sin falsas alarmas.** Tras aprender, con la entrada de E2 de N13 (abrir Archivos, escribir «hola» en la nota), bloquear y desbloquear, y cerrar sesión y volver a entrar, en el primer arranque y en dos más: ningún proceso pasa de «registrar». Y hubo actividad: el proceso web y `serve.py` hicieron llamadas durante la prueba, y ninguno quedó congelado |
| N14.5 | **Ve lo ajeno.** Mientras vigila, un programa del disco sellado hace lo que no hizo al aprender: leer `/etc/shadow` (la ley lo bloquea antes de la llamada) y, aparte, la secuencia de una shell inversa contra 127.0.0.1 (el motor la escala). Cada uno, con su explicación. El escritorio sigue respondiendo |
| N14.6 | **El escritorio lo enseña.** El panel de Seguridad y el «Núcleo inmune» ya no dicen «No estoy conectado». Dicen si aprende o vigila, cuántas llamadas ha visto y cuántas ha bloqueado la ley. Tras N14.5 enseñan las dos medidas con la misma explicación que da el núcleo |
| N14.7 | **Se instala desde el escritorio.** Desde la sesión de la persona, «Instalar Hélix» instala en un segundo disco vacío, con la aprobación de la persona en su consola (P1). Se apaga, se quita `helix.img`, y el disco instalado arranca solo, sin fichero de prueba, en la pantalla de entrada con la persona que dio el instalador. Su primer arranque aprende, como en N14.3 |
| N14.8 | **Se apaga sin perder nada.** «Apagar» desde el menú de inicio, por el gestor de la sesión: QEMU termina con el evento `SHUTDOWN` de QMP, y lo escrito en la nota justo antes está en el arranque siguiente. Lo mismo con «Reiniciar» |
| N14.9 | **Lo demás, igual.** N1 a N11, N15 y las mejoras 6 a 12 pasan en los arranques normales, y las pruebas de B1, L1, U2, I1, E1 y S2 siguen pasando |
| N14.10 | **Medido**, en el Mac: lo que tarda el primer arranque hasta el asistente y hasta el escritorio; un arranque normal hasta la pantalla de entrada; la memoria de lo aprendido; y el coste de vigilar, con la carga del escritorio con y sin el sistema inmune. No se compara con medidas del PC |

**Lo que N14 no cubre, y se dice**:
- **Actualizar con dos ranuras y volver atrás, el arranque verificado con las claves de la persona y
  el rescate** (los hitos J, K y M de Hélix Live). Son otros hitos, después de N14.
- **Instalar en NVMe o SATA, y hardware de verdad** (mejora 14). Solo virtio, como I1.
- **Varias CPUs** (mejora 13).
- **Suspender y el botón de encendido.**
- **Hélix Live y el laboratorio eBPF** (`os/`, `lab/`) se quedan en el repositorio como la fase 1,
  pero dejan de ser el sistema que se arranca.

**Arranques de desarrollo del 2026-12-10** (en el Mac; no son la tanda medida), con los arreglos
del escritorio de ese día (desbloquear sin perder las ventanas; Super con la Terminal delante):
- `IMAGE=1 ONLY=N14`: el primer arranque, 6 de 6; el tercero, 14 de 14, desbloqueo incluido. El
  segundo, 13 de 14: «Archivos opens» falló porque **el Mac se durmió** 16 minutos a mitad de
  arranque (`pmset -g log`), la máquina emulada se paró con él y las esperas de `n14.py`, con el
  reloj del anfitrión, se acabaron. Desde entonces las tandas van con `caffeinate` (AGENTS.md).
- N14.6 falló en los dos arranques que vigilan, por una frase: el núcleo decía un bloqueo de la ley
  con dos frases distintas, una en el puerto serie («`linux-check` reading /etc/shadow BLOCKED…») y
  otra al escritorio («`linux-check` tried to read /etc/shadow — BLOCKED…»), y N14.6 pide que la
  página enseñe la del núcleo. Ahora dice la misma en los dos sitios (`immune.rs`, `law`).
- `ONLY=N147`: instalar, 8 de 8; el disco instalado arrancando solo, 4 de 4.
- `ONLY=N141` no llegó a comparar la imagen: `n141.py` se caía en su propio bucle de los servicios,
  que pisaba la ruta de la imagen. Arreglado.

## Hito N15 · la red: un driver y una pila propios, fuera del núcleo (fijado el 2026-11-06, antes de construirlo)

El 2026-11-06 Marcos pidió avanzar con lo que más le falta al núcleo para ser un sistema operativo
de verdad (la red, los drivers y los gráficos), en paralelo. N12 y N13 siguen abiertos: a N12 le
falta su tercera tanda medida, y N13 se para en el proceso de red de WebKit. N14 va después de N13.
La red no depende de ellos, y se empieza ahora.

Hoy el núcleo no tiene red: `AF_INET` es solo 127.0.0.1, una tubería dentro del núcleo (N13), y
cualquier otra dirección da `ENETUNREACH`.

**Antes de fijar esto se miró lo que piden los programas**
([`evidence/n15/sonda/`](evidence/n15/sonda/)): con `strace`, en Ubuntu 24.04, contra un servidor
de la misma máquina.
- El `wget` de BusyBox 1.36.1: un socket `AF_INET` de flujo, `connect` y `fcntl` para
  `O_NONBLOCK`. Después lee y escribe con `read` y `write`.
- `nslookup`: un socket de datagramas, `bind` a 0.0.0.0:0 y `connect` al puerto 53.
- `ping`: un socket `SOCK_RAW` de ICMP, `SO_BROADCAST` y `SO_RCVBUF`, `sendto` y `recvfrom` con la
  cabecera IP, y `SIGALRM` para el intervalo.
- El `urllib` de Python 3.12: `epoll_create1`, que Hélix no tiene, `SOCK_CLOEXEC`, `TCP_NODELAY`,
  y `sendto` y `recvfrom` sin dirección.
- El `udhcpc` de BusyBox necesita `AF_PACKET` e `ioctl` de interfaces. La pila pedirá su dirección
  ella misma.
- El resolutor de glibc manda sus preguntas con `sendmmsg`.

**Diseño**:
- **El driver**, `virtio-net`: una tarea del anillo 3 con solo su dispositivo, como `virtio-blk`
  (N5).
  - Sus dos colas, recibir y enviar, en memoria DMA.
  - Sondea, sin interrupciones: el núcleo aún no entrega interrupciones a ningún driver. Es otro
    paso, también para el disco.
- **La pila**, `net`: otra tarea del anillo 3, escrita aquí.
  - Ethernet, ARP, IPv4, ICMP, UDP, TCP y el cliente de DHCP.
  - El driver y ella se pasan las tramas por páginas compartidas, como `virtio-blk` y `fs`.
- **El núcleo traduce a peticiones a `net`** los sockets `AF_INET` de Linux que no son de
  127.0.0.1, como traduce los ficheros a peticiones a `fs`.
  - De flujo (TCP), de datagramas (UDP) y `SOCK_RAW` de ICMP.
  - 127.0.0.1 se queda dentro del núcleo, como en N13.
  - Añade lo que piden los programas y no hay: `sendmmsg`, y `epoll` (crear, añadir y esperar)
    para sockets, tuberías y ficheros.
- **Nada sale sin pedirlo** (R9 del whitepaper).
  - La red está apagada hasta que se enciende: en la prueba, con un fichero de arranque.
  - Encendida, la pila solo manda DHCP y ARP hasta que un programa la usa.
  - No hay NTP, ni un DNS propio, ni nada más que salga solo.
- **La ley y el sistema inmune ven cada llamada de red**, como las demás.
  - Conectar es el hecho `connect` de la ley, con el puerto de destino: la regla de la política
    del laboratorio «no process can connect to port 25» se aplica ya a los programas de Linux.
  - Una conexión prohibida da `EACCES`, como un fichero prohibido. Mientras vigila, el sistema
    inmune aísla el proceso.
- **La prueba**, `kernel/n15.sh`, como `n12.sh`:
  - QEMU con `virtio-net` y su red de usuario: Hélix es 10.0.2.15, y la máquina de fuera, 10.0.2.2.
  - Fuera, en el contenedor: un servidor HTTP con un fichero de 64 MiB al azar; un servidor de DNS
    que responde un nombre de prueba (`helix-prueba.lan`, 10.0.2.2), al que apunta
    `/etc/resolv.conf`; y los clientes que piden a Hélix.
  - Lo que pasa por el cable se graba fuera (`filter-dump` de QEMU), para R5.
  - Los mismos programas, con la misma red, en el Linux 6.8 de Ubuntu, el mismo día.

En QEMU con OVMF:

| # | Criterio |
|---|---|
| R1 | **El driver, fuera y con solo su dispositivo.** `virtio-net` es una tarea del anillo 3. Si lee fuera de sus registros, se para. Si se para a mitad de una descarga, el núcleo lo arranca de nuevo y la red vuelve: una descarga nueva acaba bien |
| R2 | **La pila, propia y fuera.** `net` pide su dirección por DHCP y obtiene 10.0.2.15, con la puerta 10.0.2.2 y el DNS que da QEMU. Contesta al ARP y al `ping` de fuera |
| R3 | **Programas de Linux, sin tocar, hablan por ella.** El `wget`, el `nslookup` y el `ping` de BusyBox, y el `urllib` del Python 3.12 de Ubuntu. `wget` y `urllib` bajan el fichero de 64 MiB del servidor de fuera, por su nombre, con el SHA-256 correcto. `nslookup` resuelve el nombre de prueba, y `ping` recibe 3 respuestas de 10.0.2.2. Lo que escriben es igual que en Linux, salvo los tiempos |
| R4 | **Un servidor en Hélix.** El `httpd` de BusyBox, en Hélix, sirve un fichero a tres clientes de fuera a la vez (por la redirección de puertos de QEMU), los tres con el SHA-256 correcto |
| R5 | **Nada sale sin pedirlo.** Grabado fuera: con la red apagada, ni una trama. Encendida y sin programas, solo DHCP y ARP. Con los programas, solo lo suyo |
| R6 | **Bajo la ley.** Con la regla «no process can connect to port 25», el `nc` de BusyBox no conecta al puerto 25 de fuera: recibe `EACCES`, el núcleo dice qué regla lo bloqueó, y el sistema inmune aísla el proceso. Al puerto 8000, sí conecta |
| R7 | **Lo demás, igual.** N1 a N11 y las mejoras 6 a 12 pasan en los 3 arranques normales, y 127.0.0.1 sigue dentro del núcleo. Cambia, y se fija aquí, N8.4 (c): pedía `EAFNOSUPPORT` para un socket `AF_INET` porque no había red; ahora pide lo que da Linux |
| R8 | **Medido**, en la misma máquina emulada, frente a Linux: lo que tarda en bajar los 64 MiB, el tiempo de ida y vuelta de `ping`, y cuántas peticiones pequeñas por segundo sirve `httpd` |

**Lo que N15 no cubre, y se dice**:
- **Interrupciones.** El driver sondea: gasta CPU sin tráfico y añade espera. Es el paso siguiente,
  también para el disco.
- **IPv6, `AF_PACKET`, `netlink` y los `ioctl` de interfaces.** Siguen dando el error de hoy. glibc
  y GLib saben vivir sin ellos.
- **Hardware de verdad.** Solo `virtio-net`, la tarjeta de QEMU. Una tarjeta Intel o Realtek es
  otro driver.
- **Cifrado.** Ni TLS ni HTTPS: eso lo ponen los programas, no la red.
- **Más de una tarjeta, rutas, cortafuegos y fragmentos de IP.** Una sola tarjeta, una sola puerta,
  y los paquetes que llegan partidos se descartan.

**Antes de la tanda: lo que R7 encontró.** Los arranques normales fallaban desde que los árboles
de N13 y N15 van en el disco, y se arregló antes de medir (commits `9156a2c`, `3991ded` y
`38136ae`):
- **N4.3** pedía `ENOSYS` a `close_range`, y N13 lo implementó: ahora se lo salta.
- **VERIFY** ya no cabía en la ranura (4584 ficheros, unos 530 KB de líneas), y fallaban N5.2,
  N11.1 y las mejoras 7 y 8, y con ellas M10.5, M11.4 y M12.3. Ahora escribe en páginas prestadas,
  y el manifiesto con el que se compara sale del disco entero, no solo del árbol.
- **N6.4**: el árbol de N13 traía una segunda glibc en `/usr/lib`, y el cargador la encontraba
  cuando la ley le negaba la primera. Ahora la glibc está una sola vez en el disco.

**Primera tanda medida (2026-11-06, de 16:47 a 19:25): no cumplido.** `bash kernel/run.sh` entero,
con el PC libre y Windows vigilado ([`evidence/n15/primera-tanda/`](evidence/n15/primera-tanda/);
las grabaciones del cable, de 117 MB cada una, no se guardan: lo que el host vio en ellas está en
`run.log`).
- **Pasan** R1, R2, R3, R4, R5 y R8, y los 3 arranques normales, con 90 pruebas cada uno y ninguna
  que falle.
- **R6, a medias.** El núcleo bloqueó la conexión al puerto 25 y dijo qué regla lo hizo, y el
  sistema inmune aisló el proceso (congelado, `State: T`). Pero un proceso congelado no dice nada:
  la tanda no enseña que `nc` recibiera `EACCES`, y R6 lo pide.
- **R7, a medias.** Ningún programa de la tanda usa 127.0.0.1, así que no enseña que siga dentro
  del núcleo.
- **N13 falla**, como ya fallaba; no es parte de N15. Su lado de Linux no arranca todavía: el núcleo
  de Linux no puede desempaquetar el initramfs de 479 MiB («Initramfs unpacking failed: write error»).

Los criterios no se mueven. La prueba añade lo que faltaba por enseñar:
- **Un paso `refused`**, antes de `law`, con la ley sola (el sistema inmune solo aprende): `nc` al
  puerto 25 recibe `EACCES` y lo dice («Permission denied»). N15.6 lo pide también.
- **Un paso `local`**: el `httpd` de BusyBox en 127.0.0.1:8081 y `wget` a él, los dos en Hélix.
  - El núcleo cuenta las conexiones que van por su tubería (N15.7).
  - El host comprueba que el fichero es el correcto y que no hay en el cable ni una trama de
    127.0.0.0/8 (su R7).
- En un arranque de desarrollo (2026-11-10, solo Hélix, que no cuenta), `nc` dijo «can't connect to
  remote host (10.0.2.2): Permission denied», `wget` bajó por 127.0.0.1 el fichero de 1 MiB con su
  SHA-256 por 1 conexión de la tubería, y el cable no tuvo ninguna trama de 127.0.0.0/8.

**Segunda tanda medida (2026-11-10, de 12:10 a 14:48): cumplido.** `bash kernel/run.sh` entero,
con el código de `0467a0c`, el PC libre y Windows vigilado
([`evidence/n15/segunda-tanda/`](evidence/n15/segunda-tanda/); las grabaciones del cable tampoco se
guardan). En `windows.log` no hay ningún juego. Aparte de QEMU (`vmmem`), lo que más CPU usó fue el
propio Windows, VS Code y Slack.

| # | Resultado |
|---|---|
| R1 | **Cumplido.** El driver que lee fuera de sus registros se para por un fallo de página. Parado a mitad de una descarga, el núcleo lo arranca de nuevo (1 vez), y la descarga siguiente acaba bien |
| R2 | **Cumplido.** DHCP da 10.0.2.15, la puerta 10.0.2.2 y el DNS 10.0.2.3. Hélix contesta al ARP del vecino de fuera y a sus 3 `ping` |
| R3 | **Cumplido.** `wget` y `urllib` bajan los 64 MiB por su nombre con el SHA-256 correcto, `nslookup` resuelve el nombre de prueba y `ping` recibe 3 de 3. Las 15 líneas «N15 …» de Hélix son las de Linux |
| R4 | **Cumplido.** `httpd` sirve el fichero de 1 MiB a tres clientes de fuera a la vez, los tres con el SHA-256 correcto. Los tres lo pidieron antes de que acabara ninguno |
| R5 | **Cumplido.** Con la red apagada, ni una trama de Hélix: las 2 de IPv6 de antes son del firmware. Encendida y sin programas, solo DHCP y el vecino. Con los programas, solo sus flujos, ARP y el vecino |
| R6 | **Cumplido.** Con la ley sola, `nc` al puerto 25 recibe `EACCES` y lo dice («Permission denied»), y el núcleo dice qué regla lo bloqueó. Con el sistema inmune mirando, el `nc` de `law` queda aislado. Al puerto 8000 conecta, y al 25 no sale ni una trama |
| R7 | **Cumplido.** Los 3 arranques normales pasan, con 90 pruebas cada uno y ninguna que falle: N1 a N11, las mejoras 6 a 12, y N8.4 (c) con lo que da Linux (`AF_INET` se abre). `wget` baja por 127.0.0.1 el fichero de 1 MiB con su SHA-256, por la tubería del núcleo (1 conexión), y en el cable no hay ninguna trama de 127.0.0.0/8 |
| R8 | **Medido**, abajo |

R8, en la misma máquina emulada (QEMU sin KVM). Linux es aquí la vara de medir: el de Ubuntu, con la
misma red y los mismos programas.

| Medida | Hélix | Linux |
|---|---|---|
| `urllib`, 64 MiB, con el reloj del invitado | 1,791 s (35,7 MiB/s) | 2,371 s (27,0 MiB/s) |
| `urllib`, 64 MiB, con el reloj del servidor | 1,644 s (38,9 MiB/s) | 1,992 s (32,1 MiB/s) |
| `wget`, 64 MiB, con el reloj del servidor | 1,457 s (43,9 MiB/s) | 3,031 s (21,1 MiB/s) |
| `ping` a 10.0.2.2, mínimo / media / máximo | 1,05 / 1,75 / 2,10 ms | 1,29 / 3,41 / 6,66 ms |
| `httpd`, peticiones pequeñas una tras otra, cada una con su conexión | 69,2 por segundo | 179,8 por segundo |
| `httpd`, 1 MiB a tres clientes a la vez | 0,158 s | 0,201 s |
| (no se juzga) de que arranca QEMU a la red en marcha | 28,4 s | 7,6 s |

- **Hélix baja más deprisa y contesta antes al `ping`**, como en la primera tanda.
- **Sirve menos de la mitad de peticiones pequeñas por segundo que Linux.** Cada una abre su
  conexión, y todavía no se ha medido dónde se va el tiempo. El driver sondea (lo que N15 no
  cubre), y cada trama pasa por dos procesos, el driver y `net`, antes de llegar al programa.
- **N13 falla, como en la primera tanda**, y `run.sh` sale con 1 por eso. No es parte de N15.

## Hito N16 · un driver de Linux, sin tocar, como proceso aislado (fijado el 2026-12-10, antes de construirlo)

El 2026-12-10, con N14 construido, Marcos pidió seguir construyendo. Lo siguiente de la hoja de
ruta era N16, «drivers ajenos: uno de Linux y uno de Windows». Ese día, antes de empezarlo, **se
partió en dos**, como N2, N5, N12 y N13: el de Linux (N16) y el de Windows (N17), cada uno con su
capa de traducción, que no comparten nada. La unificación es N18. Marcos acordó la propuesta tal
cual, criterios incluidos.

**Antes de fijar esto se miró lo que pide un driver de Linux** (2026-12-10, con `nm -u` sobre
los módulos del paquete `linux-modules-6.8.0-155-generic` de Ubuntu 24.04):
- `8139too.ko`, el driver de la RTL8139 (la tarjeta de red `rtl8139` de QEMU, para la que Hélix no
  tiene driver propio): 100 969 bytes, y **93 funciones** del núcleo de Linux:
  - PCI (10): `pci_enable_device`, `pci_iomap`, `pci_request_regions`, `pci_set_master`, leer y
    escribir su configuración…
  - DMA (2): `dma_alloc_attrs` y `dma_free_attrs`.
  - La red (34): `alloc_etherdev_mqs`, `register_netdev`, `sk_buff` (`__napi_alloc_skb`,
    `skb_put`, `dev_kfree_skb_any_reason`), NAPI, `netif_receive_skb`, `eth_type_trans` y el MII.
  - Interrupciones (8): `request_threaded_irq`, `free_irq`, y los cerrojos que las apagan.
  - Cerrojos (7), el tiempo (6: `jiffies`, temporizadores y trabajo diferido), la E/S de sus
    registros (8: `ioread8` a `iowrite32`, `memcpy_fromio`), `_printk` y unas pocas de
    infraestructura (`__fentry__`, `__x86_return_thunk`, `__stack_chk_fail`, parámetros).
- Para comparar: `ne2k-pci.ko` pide 43, `pcnet32.ko` 96 y `e1000.ko` 154.

**Diseño**:
- **El driver es el `.ko` de Ubuntu, sin tocar**: sus bytes, del `.deb` (con su SHA-256), en el
  disco sellado. No se recompila ni una línea; es lo que N18 pide («sin modificar»).
- **`linuxkpi`**, un programa del anillo 3 escrito aquí, como la LinuxKPI con la que FreeBSD usa
  drivers de Linux, pero fuera del núcleo:
  - Carga el `.ko`, un ELF reubicable: sus secciones y sus reubicaciones, en los 2 GiB bajos de su
    espacio (el modelo de código del núcleo de Linux usa direcciones de 32 bits con signo).
  - Le da las 93 funciones, por su nombre. Las que no tiene, no las inventa: se niega a cargar el
    driver y dice cuáles faltan.
  - La red: un `net_device` y sus `sk_buff`, y un puente a la pila `net` de N15 por las mismas
    páginas compartidas que usa `virtio-net`. Para `net`, `linuxkpi` es una tarjeta más.
  - Sondea, como N15: llama al manejador de interrupción que el driver registró. El núcleo aún no
    entrega interrupciones a ningún driver.
  - Un solo hilo: los cerrojos se toman y se sueltan, y se comprueba que nadie los deja tomados.
  - El canario de pila del núcleo de Linux se lee en `%gs:0x28`: GS apunta a un bloque suyo.
  - Su licencia, GPL-2.0-only, como `sensor/` y `enforcer/`: corre en el mismo espacio que código
    de Linux. Hace ella misma sus pocas llamadas al núcleo (`kernel/linuxkpi`); del resto del
    sistema solo toma el protocolo con el que hablan sus tareas (`kernel/net-protocol.rs`): Marcos,
    autor de los dos, lo decidió así el 2026-12-10 («va a ser open source»).
- **Lo que se vio al mirar dentro del `.ko`** (2026-12-10, al empezar a construirlo):
  `8139too.ko` no tiene ni una instrucción privilegiada (`cli`, `sti`, `in`, `out`, `pushf`…); de
  `%gs` solo lee el canario de pila (`%gs:0x28`); sus 1 748 reubicaciones son de cinco tipos
  (64, PC32, PLT32, 32S y PC64), y su `init_module` es global. Cargado, ocupa 9 páginas, 4 de
  código.
- **Una llamada más del núcleo, `CODE`** (decidido el 2026-12-10, al construirlo): hasta hoy una
  tarea propia de Hélix no podía ejecutar memoria suya, y `linuxkpi` tiene que ejecutar el código
  del módulo, que escribe al reubicarlo. `CODE` hace de unas páginas de la tarea su código: dejan
  de ser escribibles y pasan a ejecutables, en un solo sentido (W^X: nunca las dos cosas, y nada
  las vuelve escribibles; para cambiarlas, se quitan y se piden nuevas). Solo páginas propias de la
  tarea (de `memory`): ni los registros de un dispositivo, ni las de un programa del disco, ni
  memoria compartida con otra tarea o recibida de ella, que otro podría seguir escribiendo. Es lo
  que N9 da a Linux con `mprotect`, para las tareas propias.
- **Dos cosas más del núcleo para un driver de Linux** (decididas el 2026-12-10, al construirlo):
  - **Memoria DMA contigua**: hasta hoy `dma` daba páginas sueltas, y la RTL8139 recibe en un anillo
    de más de 32 KiB que lee por su dirección física, sin lista, y solo con 32 bits de dirección.
    Con `CONTIGUOUS` en el número de páginas, `dma` da una tira de marcos seguidos por debajo de
    4 GiB (`memory::alloc_run`). Sin él, todo sigue como estaba.
  - **`GS`**: la base de GS del hilo, como el `arch_prctl ARCH_SET_GS` que Linux da a sus tareas
    (N9). El driver lee el canario de su pila en `%gs:0x28`.
- **Las ventanas de registros de menos de una página** (encontrado el 2026-12-10, al preparar D3):
  el núcleo mapea los registros de un dispositivo por páginas enteras, y la ventana de memoria de
  la RTL8139 mide 256 bytes. Con ella, el driver ve también los 3 840 bytes de memoria física que
  la siguen en su página, donde el firmware puede haber puesto los registros de otro dispositivo:
  D3 («con solo los registros de la RTL8139») no se cumpliría, y R1 de N15 no lo vio porque las
  ventanas de `virtio-net` son de páginas enteras. El núcleo tiene que negarse a mapear una
  ventana cuya página comparte otro dispositivo, o moverla antes a una página suya, como hace
  Linux con `pci=resource_alignment`. Y la prueba de D3 toca el primer byte después de la página,
  no después de la ventana.
- **La configuración de Ubuntu que el `.ko` lleva compilada** (`/boot/config-6.8.0-155-generic`):
  `HZ=1000` (un jiffy es un milisegundo) y `CONFIG_8139TOO_PIO=y` (por omisión, el driver usa los
  puertos de E/S de la tarjeta). `linuxkpi` le da `use_io=0`, el parámetro del módulo que Linux
  admite igual (`modprobe 8139too use_io=0`), y el driver usa la ventana de memoria de la tarjeta,
  que el núcleo ya sabe mapear a un driver. Dar un parámetro no toca el módulo.
- **El núcleo no cambia de modelo**: `linuxkpi` es una tarea con solo su dispositivo (sus
  registros y su memoria DMA), como `virtio-net` en N15, y la ley y el sistema inmune ven sus
  llamadas como las de cualquier otra.
- **La prueba**, `kernel/n16.sh`, como `n15.sh`: QEMU con `-device rtl8139`, los mismos programas y
  la misma red que N15, y lo mismo en el Linux de Ubuntu con el mismo `8139too.ko`, el mismo día.

En QEMU con OVMF:

| # | Criterio |
|---|---|
| D1 | **El driver, sin tocar.** El `8139cp.ko` (era `8139too.ko`: abajo, por qué) que corre en Hélix es, byte a byte, el del paquete de Ubuntu: su SHA-256 es el del fichero dentro del `.deb` |
| D2 | **Pide solo lo que se le da.** `linuxkpi` dice cada función que el driver pide y la resuelve, o se niega a cargarlo diciendo cuál falta: un `8139cp.ko` con un símbolo cambiado no carga |
| D3 | **Aislado.** Corre en el anillo 3, en su tarea, con solo los registros y la memoria DMA de la RTL8139. Si lee fuera, se para; si se para a mitad de una descarga, el núcleo lo arranca de nuevo y la red vuelve, como R1 de N15 |
| D4 | **Programas de Linux, sin tocar, hablan por él.** R2, R3 y R4 de N15 con la RTL8139: DHCP, `wget` y `urllib` bajan los 64 MiB con su SHA-256, `nslookup`, `ping` 3 de 3 y el `httpd` con tres clientes |
| D5 | **Bajo la ley y el sistema inmune.** R6 de N15 con la RTL8139. Y `linuxkpi` es una tarea como las demás: el sistema inmune la aprende y la juzga |
| D6 | **Lo demás, igual.** N1 a N11, N15 con `virtio-net`, y las mejoras 6 a 14 pasan en los arranques normales |
| D7 | **Medido**, en la misma máquina emulada, frente a Linux con el mismo `.ko`: lo que tarda en bajar los 64 MiB, el tiempo de ida y vuelta de `ping` y las peticiones pequeñas por segundo de `httpd` |

**El driver es `8139cp.ko`, no `8139too.ko`** (corregido el 2026-12-10, en el primer arranque de
N16, antes de cumplirse nada): el `8139too.ko` de Ubuntu corrió en Hélix sin tocar —pidió sus 93
funciones, escribió su cabecera con `printk`, aceptó la tarjeta y ejecutó su `probe`—, y su `probe`
la rechazó con su propia lógica: la RTL8139 de QEMU es la revisión 0x20, una 8139C+, y `8139too`
deja esas a `8139cp` («This (id 10ec:8139 rev 20) is an enhanced 8139C+ chip, use 8139cp»;
`8139too.c`, línea 969, sin parámetro que lo cambie). En Linux, con esta tarjeta, el driver es
`8139cp.ko`, así que es también el de D7. La intención del hito no cambia —un driver de Linux sin
tocar, para la tarjeta de red de QEMU, aislado— y los criterios son los mismos con ese módulo:
`8139cp.ko` pide 96 funciones (35 que `8139too.ko` no pedía: el DMA de los paquetes,
`dma_map_page_attrs`, con la cuenta de `struct page` en línea; BQL; GRO; `ioremap` sobre
`pdev->resource`), no tiene instrucciones privilegiadas y de `%gs` solo lee el canario. Para su DMA,
los datos de los `sk_buff` de `linuxkpi` viven en páginas DMA cuya dirección física conoce, y con
`page_offset_base` a 0 la cuenta del driver se deshace en `dma_map_page_attrs`. Donde arriba dice
`8139too.ko`, es ahora `8139cp.ko`.

**Lo que N16 no cubre, y se dice**:
- **Un driver de Windows**: N17, con su propia capa (NDIS, como ndiswrapper).
- **Interrupciones**: sondea, como N15.
- **Otros drivers de Linux**: `linuxkpi` da lo que pide `8139too.ko`, no la API entera. Cada driver
  nuevo dirá lo que le falta (D2).
- **Hardware de verdad**: solo la RTL8139 de QEMU.

**Primeros arranques de desarrollo (2026-12-10; no cuentan como tanda medida: otra tanda corría a
la vez en el Mac).**
- `ONLY=N16` (`kernel/n16.sh`): **D1** (el `8139cp.ko` del disco sellado es, byte a byte, el del
  paquete), las 96 funciones dadas, el driver encuentra la tarjeta y lee su dirección («RTL-8139C+
  at …, 52:54:00:12:34:56, IRQ 11»), abre `eth0` y ve su enlace con su propio código del MII
  («link up, 100Mbps, full-duplex»), y **D3**: arrancado con `ROGUE`, el núcleo lo para por un fallo
  de página en cuanto sale de la página de sus registros. QEMU salió con 33.
- `NIC=rtl8139 ONLY=N15` (`kernel/n15.sh`), las dos máquinas con la RTL8139, y Linux con el núcleo
  6.8.0-155 de Ubuntu y el mismo `8139cp.ko`: **los seis criterios que juzga el anfitrión pasan**
  (R2, R3, R4, R5, R7 y R8). Es **D4**: DHCP, `wget` y `urllib` bajan los 64 MiB con su SHA-256,
  `nslookup`, `ping` 3 de 3, el `httpd` con tres clientes, y lo que escriben es lo de Linux. R1 de
  N15 pasa también con él (la otra mitad de **D3**): parado a mitad de una descarga (`FAIL_AFTER`),
  el núcleo lo arranca de nuevo y la red vuelve. Y R6 (la mitad de **D5**: la ley bloquea el
  puerto 25 a los programas que hablan por él).
- **D7**, medido así, en la misma máquina emulada:

| | Hélix, con `linuxkpi` | Linux 6.8.0-155 |
|---|---|---|
| `urllib`, 64 MiB, el reloj del invitado | 2,28 s (28,1 MiB/s) | 3,53 s (18,1 MiB/s) |
| `wget`, 64 MiB, el reloj del servidor | 1,70 s (37,6 MiB/s) | 3,31 s (19,3 MiB/s) |
| `ping` 10.0.2.2, mín/media/máx | 2,1 / 6,6 / 14,7 ms | 1,7 / 7,4 / 13,4 ms |
| `httpd`, peticiones pequeñas, una conexión cada una | 20 por segundo | 205 por segundo |
| `httpd`, 1 MiB a tres clientes a la vez | 0,32 s | 0,12 s |

  Hélix baja más deprisa que Linux con el mismo driver, y sirve conexiones cortas diez veces más
  despacio: el driver sondea, sin interrupciones (cada vuelta de `linuxkpi` llama a su manejador),
  y cada conexión nueva cruza el núcleo y `net`.
- Después, el mismo día, `ONLY=N16` con las dos pruebas que faltaban: **D2** (un `8139cp.ko` con
  `jiffies` llamado `jiffiez`: «the module asks for what linuxkpi does not give: jiffiez», y
  `linuxkpi` termina por sí mismo con 1) y la otra mitad de **D5** (el motor de las tareas de Hélix
  aprende mientras `linuxkpi` atiende la tarjeta, lo conoce por su propio modelo, y vigilándolo
  medio minuto más lo deja en «normal»). QEMU salió con 33.
- **Falta**: los arranques normales con todo esto (D6) y la tanda medida, con el Mac libre.

## Hito N17 · un driver de Windows, sin tocar, como proceso aislado (fijado el 2026-12-10, antes de construirlo)

Marcos acordó la propuesta tal cual el 2026-12-10, criterios incluidos.

**Antes de fijar esto se miró lo que pide un driver de Windows** (2026-12-10). El candidato es
**NetKVM**, el driver de Windows de la `virtio-net` de QEMU: de código abierto (BSD-3-Clause, el
proyecto `virtio-win`), con binarios firmados públicos (la ISO `virtio-win-0.1.302`, 877 MB,
SHA-256 `303f7ae4…`, que se descarga en la prueba con su SHA-256 fijado, como los paquetes de
Ubuntu). Su `NetKVM/w10/amd64/netkvm.sys`, para Windows 10 de 64 bits:
- 195 224 bytes, un PE32+ de modo núcleo, y **100 funciones** de Windows: 69 de `NDIS.SYS` (NDIS 6:
  registrarse como miniport, `NET_BUFFER_LIST`, DMA de dispersión, interrupciones, OID, memoria
  compartida, configuración), 30 de `ntoskrnl.exe` (cerrojos, IRQL, DPC, eventos, `MmMapLockedPages…`,
  `PsCreateSystemThread`, `_vsnprintf`) y 1 de `HAL.dll` (`KeStallExecutionProcessor`). (Al
  fijarlo se contaron 101 y 70 de `NDIS.SYS`: la lista de `objdump` traía su entrada final, a cero,
  como si fuera otra. El cargador de `ndiskpi`, leyendo la tabla él mismo, cuenta 100.)
- **Ninguna instrucción privilegiada en su código** (ni `cli`, ni `sti`, ni escrituras en `cr8`):
  el IRQL lo cambia llamando a `KfRaiseIrql` y `KeLowerIrql`, que la capa da. Las instrucciones de
  puertos son las de la virtio antigua; con `disable-legacy=on` va por memoria mapeada.

**Diseño**, como N16:
- **El driver es el `.sys` de la ISO, sin tocar.** Lo carga **`ndiskpi`**, un programa del anillo 3
  escrito aquí: un cargador de PE (sus secciones, sus reubicaciones `.reloc` y sus importaciones
  por nombre), las 100 funciones, y NDIS 6 lo justo para un miniport: llama a su `DriverEntry`, le
  da la tarjeta por `MiniportInitializeEx`, le pasa las OID que pide `net`, y traduce entre los
  `NET_BUFFER_LIST` del driver y los búferes de `net`.
- **Las estructuras de NDIS 6** salen de fuentes públicas, generadas como `layout.rs` en N16, no
  escritas a mano. (Corregido al construirlo, el 2026-12-10: se fijó «las cabeceras de mingw-w64»,
  pero su `ndis.h` es de NDIS 5, y el de ReactOS también; ni `NET_BUFFER_LIST` ni las
  características de un miniport de NDIS 6 están en ninguna cabecera abierta. Lo que sí es público
  es la documentación de Microsoft del WDK, bajo CC-BY-4.0, que da la definición de cada
  estructura. `kernel/ndiskpi/layout.py fetch` copia de cada página la suya, tal cual, a
  `ndis6.h`, con su dirección; `layout.sh` la compila con clang para x86-64 de Windows sobre las
  cabeceras de NT de mingw-w64, del paquete de Ubuntu 24.04 con su SHA-256, y saca de lo que
  dispone clang cada desplazamiento. Lo que no está en ninguna página son seis tipos de NDIS 5
  (un *handle*, una cadena, un enum) y dos números, escritos en `layout.py` con su porqué, y tres
  errores de una página (la de `NDIS_OID_REQUEST`), arreglados en `layout.py` con el suyo. Las
  cuatro estructuras que también tiene mingw-w64 dan lo mismo, y el tamaño que NetKVM escribe en
  la cabecera de cada estructura que da a NDIS, en las nueve que lo tienen, es el de `layout.rs`.)
- **Sin interrupciones**, como N15 y N16: `ndiskpi` llama al ISR y al DPC del driver en su bucle.
- **Para `net`, una tarjeta más**, por el mismo protocolo que `linuxkpi`.
- **Su licencia**, la del sistema (GPL-3.0-or-later): NetKVM es BSD y no obliga a otra cosa.

En QEMU con OVMF y la `virtio-net` moderna:

| # | Criterio |
|---|---|
| W1 | **El driver, sin tocar.** El `netkvm.sys` que corre en Hélix es, byte a byte, el de la ISO: su SHA-256 es el del fichero dentro de ella |
| W2 | **Pide solo lo que se le da.** `ndiskpi` resuelve cada importación o se niega a cargar el driver diciendo cuál falta: un `netkvm.sys` con una importación cambiada no carga |
| W3 | **Aislado.** En el anillo 3, en su tarea, con solo los registros y la memoria DMA de su tarjeta. Si lee fuera, se para; si se para a mitad de una descarga, el núcleo lo arranca de nuevo y la red vuelve (R1 de N15) |
| W4 | **Programas de Linux, sin tocar, hablan por él**: R2, R3 y R4 de N15 con NetKVM |
| W5 | **Bajo la ley y el sistema inmune**: R6 de N15 con NetKVM, y `ndiskpi` es una tarea que el sistema inmune aprende y juzga |
| W6 | **Lo demás, igual**: N1 a N11, N15 con el `virtio-net` de Hélix, N16 y las mejoras 6 a 14 |
| W7 | **Medido**, en la misma máquina emulada: lo de R8 de N15 con NetKVM, frente al `virtio-net` propio de Hélix y frente al `virtio_net` de Linux. **No frente a Windows**: no hay un Windows que arrancar aquí, y se dice |

**Lo que N17 no cubre, y se dice**: otros drivers de Windows (cada uno dirá lo que le falta,
W2); NDIS 5 y anteriores; la parte de protocolo de NetKVM (`NdisRegisterProtocolDriver`, su modo
de reserva para la conmutación), que se le da para que cargue pero no se usa; el hardware de
verdad.

**Al construirlo** (2026-12-10), lo que se decidió por el camino, con lo que se vio:
- **De dónde sale el driver.** El mismo `netkvm.sys` (SHA-256 `d97f7017…`) está en el MSI de las
  herramientas de invitado de `virtio-win` 0.1.302 (4,9 MB, `FILE_netkvm_w10_amd64.sys`), y
  `kernel/run.sh` baja ese MSI con su SHA-256 en vez de la ISO de 877 MB. El fichero es byte a
  byte el de la ISO.
- **Qué hace NetKVM con NDIS** se sacó de su código fuente (`kvm-guest-drivers-windows`, para
  leerlo; lo que corre es el binario) y se comprobó contra el binario. Su `DriverEntry` registra,
  además del miniport, un dispositivo de control y un protocolo, y falla si alguno no se registra:
  se registran, y nada se ata al protocolo. Su traza (WPP) llama a `WmiTraceMessage`, que busca con
  `MmGetSystemRoutineAddress`, sin mirar si la encontró: se le da una que no hace nada.
- **NetKVM lee la hora en `KUSER_SHARED_DATA`**, la página que el núcleo de Windows comparte con
  todos sus drivers en `0xfffff780_00000000`, directamente, en nueve sitios de su código. El
  núcleo de Hélix se la da a `ndiskpi`, y solo a él: una entrada de nivel superior de su espacio
  (la 495, que el núcleo no usa) con esa página abierta al anillo 3 (`memory::map_windows_page`).
  `ndiskpi` escribe en ella la hora en cada vuelta. La otra salida era reescribir esas nueve
  instrucciones del driver, y eso sería tocarlo.
- **La configuración**: `ndiskpi` contesta como un anfitrión que quiere el camino sencillo:
  `FastInit` 0 (todos los búferes de recepción al arrancar, sin el hilo propio que si no los
  pide; `PsCreateSystemThread` se le niega), sin RSS, RSC ni USO. Las demás claves no están, y el
  driver se queda con lo suyo. A NetKVM, NDIS se le dice 6.30.
- **La tarjeta**: sus BAR de memoria, ya mapeadas, en la dirección que les dio el firmware, y una
  interrupción de línea (nunca llega: su ISR y su DPC se llaman en cada vuelta, como en N15 y N16).
  Después de `MiniportInitializeEx` y `MiniportRestart`, el filtro de paquetes
  (`OID_GEN_CURRENT_PACKET_FILTER`): sin él NetKVM tira todo lo que recibe.
- **Las estructuras.** Las páginas de la documentación de `NET_BUFFER_LIST`, `NET_BUFFER` y del
  contexto de una lista no muestran que el WDK alinea a 16 bytes sus campos reservados
  (`DECLSPEC_ALIGN`): en `NET_BUFFER_LIST` eso mueve 8 bytes todo lo que va después de
  `NdisPoolHandle`. NetKVM escribe el `SourceHandle` de una lista en 0x78, no en el 0x70 de la
  página. `layout.py` lo arregla, con su porqué, y una prueba comprueba los desplazamientos que
  usa NetKVM.

**Arranques de desarrollo** (2026-12-10, en el Mac; no cuentan como pasada):
- El primero (`ONLY=N17`): el driver se carga, `DriverEntry` da 0, registra su miniport de NDIS
  6.30, su dispositivo de control y su protocolo, y W1 y W2 pasan (el `netkvm.sys` del disco es el
  de `virtio-win`; uno con `NdisMSleep` cambiado por `NdisMSleeq` no carga, y `ndiskpi` dice
  «NDIS.SYS!NdisMSleeq»). `MiniportInitializeEx` falló: `ndiskpi` daba el espacio de configuración
  de la tarjeta con `PCI_WHICHSPACE_CONFIG` = 4, y es 0.
- El segundo: `MiniportInitializeEx`, `MiniportRestart` y el filtro de paquetes dan 0; el driver da
  la dirección de la tarjeta (52:54:00:12:34:56) y su enlace arriba. Pasan W1, W2, W3 (con ROGUE,
  el núcleo lo para por un fallo de página al leer después de sus registros; y sigue en marcha
  después de un minuto) y W5 (el motor lo aprende, lo juzga con su propio modelo, y lo deja en
  «normal»).
- W4 (`NIC=netkvm ONLY=N15`): en el lado de Hélix, con NetKVM, pasa todo lo que juzga el núcleo
  (R1: el driver con ROGUE parado, y parado a mitad de una descarga, arrancado de nuevo y la
  descarga siguiente bien; R3; R6; R7). El volumen `helix-os-work` del Mac está vacío (`os/os.sh`
  no se ha corrido aquí), y el Linux de la comparación es el mismo de N16, el 6.8.0-155 de Ubuntu,
  cuyo `virtio_net` va dentro del núcleo. Con él pasan R2, R3 (las 15 líneas iguales), R4, R7 y R8.
  R5 vio un segundo DHCP después del reinicio de R1: `ndiskpi` escribía el enlace en la página de
  control después de READY, y `net` lo vio caído un momento. Arreglado (lo escribe antes, como
  `linuxkpi`).
- Con eso, el tercero pasa entero: los 6 criterios que juzga el anfitrión (R2, R3, R4, R5, R7 y R8)
  y los 4 que juzga el núcleo (R1, R3, R6 y R7); un solo DHCP. R8 de ese arranque, en la misma
  máquina emulada (no es la tanda medida; de un arranque al otro, `urllib` fue de 3,86 a 2,52 s):

| | Hélix con NetKVM | Linux 6.8.0-155 con `virtio_net` |
|---|---|---|
| `urllib`, 64 MiB, el reloj del invitado | 2,52 s (25,4 MiB/s) | 2,08 s (30,7 MiB/s) |
| `wget`, 64 MiB, el reloj del servidor | 3,32 s (19,3 MiB/s) | 2,84 s (22,5 MiB/s) |
| `ping` 10.0.2.2, mín/media/máx | 3,7 / 5,9 / 7,3 ms | 4,0 / 7,8 / 10,8 ms |
| `httpd`, peticiones pequeñas, una conexión cada una | 22,3 por segundo | 261,8 por segundo |
| `httpd`, 1 MiB a tres clientes a la vez | 0,29 s | 0,18 s |

  Las descargas van algo más despacio que en Linux: cada trama de `net` va a NetKVM en una lista de
  una sola, y cada vuelta llama a su ISR y a su DPC sondeando, sin interrupciones. Las conexiones
  cortas van diez veces más despacio, como con `linuxkpi` en N16: cada conexión nueva cruza el
  núcleo y `net`.
- **Falta**: la tanda (W6, todo lo demás igual) y la medida de W7 frente al `virtio-net` propio de
  Hélix, con el Mac libre.

## Hito N18 · la unificación (fijado el 2026-12-10, antes de construirlo)

El último hito de la hoja de ruta: lo que N4 a N17 construyeron por separado, en un solo
arranque. Marcos acordó la propuesta el 2026-12-10, criterios incluidos, y eligió con qué se
mide el lado de Windows (N18.7).

**Diseño**:
- **Dos tarjetas, dos drivers ajenos, una pila.** En QEMU, la RTL8139 con el `8139cp.ko` de
  Ubuntu y `linuxkpi` (N16), y la `virtio-net` con NetKVM y `ndiskpi` (N17), cada una en su red
  de usuario de QEMU (10.0.2.0/24 y 10.0.3.0/24). El núcleo arranca los dos drivers, cada uno con
  su guardián. `net` tiene hoy una tarjeta: aprende a tener dos interfaces, cada una con su DHCP, y
  elige por dónde sale cada paquete por su subred (la ruta por defecto es la de la primera).
- **Los programas**: de Linux, el `wget` de BusyBox (el paquete de Ubuntu), el de N15. De Windows, el `curl.exe` para
  Windows de curl.se, una versión fijada con su SHA-256: el mismo programa que Windows 10 trae en
  `System32`, con su licencia libre, y que no es nuestro. Corre sobre el Wine de N10, y sus sockets
  son los de Winsock de Wine sobre la personalidad Linux.
- **El servidor** es el del anfitrión de N15, al que se llega por las dos redes (10.0.2.2 y
  10.0.3.2). Cada red tiene su captura (`filter-dump`), y así se ve por qué cable fue cada cosa.

En QEMU con OVMF, en el sistema sellado:

| # | Criterio |
|---|---|
| N18.1 | **Los dos drivers a la vez.** El `8139cp.ko` de Ubuntu y el `netkvm.sys` de `virtio-win`, sin tocar (su SHA-256), cada uno en su tarea del anillo 3 con solo su tarjeta, en el mismo arranque; `net` tiene una dirección de DHCP en cada una |
| N18.2 | **Los dos programas a la vez, sin modificar.** `wget` baja 64 MiB por la RTL8139 mientras `curl.exe` baja otros 64 MiB por NetKVM: las dos descargas se solapan en el tiempo, las dos dan su SHA-256, y la captura de cada tarjeta tiene solo su descarga |
| N18.3 | **La misma ley.** Una misma regla de `law.hx` para los dos: el núcleo bloquea a `wget` y a `curl.exe` la conexión a un puerto prohibido, con la misma regla; y leer `/etc/shadow`, también por Wine (`curl.exe file:///etc/shadow`) |
| N18.4 | **El mismo sistema inmune.** Aprende los cuatro (`wget`, `curl.exe`, `linuxkpi` y `ndiskpi`) y juzga a cada uno con su propio modelo: ninguno pasa de «log» en la marcha normal. Un driver que se sale de lo suyo a mitad de su descarga se para y el núcleo lo arranca de nuevo, y la descarga de la otra tarjeta sigue sin cortarse |
| N18.5 | **Sellado.** Todo sale del disco sellado (N11): los dos drivers, `linuxkpi`, `ndiskpi`, Wine, `curl.exe` y `wget`. En un disco con un byte cambiado en uno de los drivers, ese driver no carga y la otra tarjeta sigue funcionando |
| N18.6 | **Lo demás, igual**: N1 a N11, N15, N16, N17 y las mejoras 6 a 14 |
| N18.7 | **Medido frente a cada original**, en la misma máquina emulada: `wget` por `8139cp.ko` frente al Linux 6.8.0-155 de Ubuntu con el mismo `8139cp.ko` y el mismo `wget`; `curl.exe` por NetKVM frente al mismo `curl.exe` en el mismo Wine 9.0 sobre ese Linux con su `virtio_net`. Cada uno solo y los dos a la vez. **No frente a Windows**: no hay un Windows que arrancar aquí, y se dice |

**Lo que N18 no cubre, y se dice**: un Windows de verdad como vara de medir (N18.7); programas de
Windows con ventana sobre la red (W2 y J1 van aparte); el hardware de verdad.

**Al construirlo** (2026-12-10), lo que se decidió por el camino:
- **La pila con varias tarjetas** (`helix-net`). Cada tarjeta es una interfaz con su enlace (ARP y
  la dirección), su DHCP y su cable. Un paquete sale por la tarjeta que tiene su dirección (vuelve
  a la pila), si no por la de su subred, si no por la primera con puerta de enlace; una conexión
  sale con la dirección de esa tarjeta. Lo que llega por cualquiera a una dirección de cualquiera
  es nuestro, como en Linux. Con una sola tarjeta todo va por ella y las pruebas de siempre dan lo
  mismo; `tests/two_cards.rs` pone dos cables con su red de QEMU falsa cada uno y dos descargas a
  la vez, sin una trama de una red en el cable de la otra.
- **El núcleo** lleva una lista de tarjetas (`net.rs`, `Card`): cada una con su driver, su canal de
  control y su cuenta de arranques, y el guardián arranca de nuevo la que terminó sin tocar la otra.
  El driver de la segunda tarjeta habla con `net` por su ranura 4; los drivers no cambian. Una
  tarjeta cuyo driver no arranca se queda fuera y la red sigue con las demás (N18.5). Lo que ven
  los programas (`/sys/class/net`, R1) sigue siendo la primera tarjeta: N18 no lo pide.
- **Lo que `curl.exe` usa de Wine**: además del árbol de N10 y W2, `secur32` y `normaliz`, que
  importa, y lo que cargan (`wldap32`, `netapi32`, `msv1_0`, `kerberos`), diez ficheros de `libwine`
  (`kernel/n18-files.txt`); las bibliotecas de Kerberos ya están en el disco con el escritorio.
  En el Mac, `strace` no sabe leer un programa de x86 bajo Rosetta (cada llamada sale como
  `syscall_0x…`): lo que abre se ve desde el núcleo de la máquina de Docker, con inotify
  (`lab/wine/n18.sh`, `lab/wine/opened.py`). En Ubuntu, con su Wine, `curl.exe` baja entero, el
  puerto 25 le da «Failed to connect» (7) y `/etc/shadow` «Could not open file» (37).

**Arranques de desarrollo** (2026-12-10, en el Mac; no cuentan como pasada):
- El primero: **N18.1 pasa**. NetKVM (Windows) con `ndiskpi` y `8139cp.ko` (Linux) con `linuxkpi`
  llevan cada uno su tarjeta a la vez, en el anillo 3, y cada tarjeta tiene su dirección de su
  DHCP (10.0.3.15 y 10.0.2.15). `wget` baja cinco veces 64 MiB enteros por la RTL8139, y su
  captura lleva 320 MiB y ni un paquete de la otra red. Con un byte de `8139cp.ko` cambiado, el
  sello no deja leerlo, esa tarjeta se queda fuera y la de NetKVM tiene su dirección (N18.5, salvo
  la descarga). `curl.exe` acababa con 53: los seis DLL nuevos tienen también su marcador en el
  `system32` del prefijo, sin el que Wine no los encuentra (`STATUS_DLL_NOT_FOUND`, 0xC0000135,
  cuyo último byte es 53). `kernel/n18-prefix.txt`.
- El segundo: `curl.exe` corre en Wine sobre Hélix y baja por NetKVM (320 MiB en el cable de la
  virtio-net), pero acaba con 18, «end of response with ~200 bytes missing». **El servidor de Wine
  mira un byte con `MSG_PEEK`** de cada socket que se puede leer, para distinguir datos del final, y
  los sockets de red de la personalidad lo ignoraban: cada vistazo se comía un byte. Los locales sí
  lo hacían bien. Ahora `PEEK` y `PEEK_FROM` del protocolo de `net` dejan los bytes en la pila
  (`tests/tcp.rs`, `a_peek_takes_nothing`).
- El tercero: **N18.1, N18.2 y N18.5 pasan**. `curl.exe` y `wget` bajan los 64 MiB enteros, una
  tras otra y a la vez, cada uno por su tarjeta, y el anfitrión lo ve igual en las dos capturas. En
  N18.4 todo se cumple (los dos programas y los dos drivers juzgados mientras bajan, nadie por
  encima de «log»; NetKVM parado a mitad de su descarga y arrancado de nuevo, y la de `wget` entera
  mientras) salvo que el motor no conocía `busybox`: el `sh` de BusyBox corre `busybox wget` por
  `/proc/self/exe`, que Hélix nombra como el `sh`; ahora va por su ruta. En N18.3 la ley bloqueó el
  puerto 25 de los dos (`sh`, el `nc` de BusyBox por lo mismo, y `wineserver64`, que hace las
  conexiones de Wine), pero no el `/etc/shadow` de `curl.exe`: Wine lo abre por `dosdevices/z:` y
  los permisos lo negaban antes de que la ley viera la ruta resuelta. Ahora `fs` dice la ruta
  resuelta antes de mirar perfiles y permisos, y si `OPEN` da `EACCES` el núcleo pregunta igual a
  la ley: el bloqueo es suyo, y se dice. El Linux de N18.7 no arrancaba (los archivos de su
  `initramfs`, en mal orden) y luego no corría sus pasos (su BusyBox no tiene `chpst`: `su`).
- El cuarto **pasa entero**: N18.1 a N18.5 en el núcleo, y en el anfitrión las diez descargas de
  Hélix son el fichero servido, cada una por el cable de su tarjeta (320 MiB en cada uno, ni un
  paquete de la otra red), y las dos a la vez se solapan. La ley cuenta sus tres bloqueos (`sh`,
  `wineserver64` al puerto 25, y `/etc/shadow` de `curl.exe` por Wine). El motor de Linux aprendió
  `busybox` (6 871 llamadas: `wget`), `sh`, `wine64`, `wineserver64` y `wineserver`, y conoce a
  los cuatro de N18.4 por su propio modelo. El Linux de N18.7 corre los mismos pasos, con su
  `virtio_net` y el mismo `8139cp.ko`, y sus descargas también son el fichero, cada una por su
  cable. Lo medido en ese arranque, de desarrollo (no es la tanda de N18.7):

| 64 MiB, la misma máquina emulada | Hélix | Linux 6.8.0-155 |
|---|---|---|
| `wget` solo, por `8139cp.ko` | 3,21 s (19,9 MiB/s) | 3,10 s (20,6 MiB/s) |
| `curl.exe` solo, por NetKVM (Hélix) o `virtio_net` (Linux) | 4,68 s (13,7 MiB/s) | 4,25 s (15,1 MiB/s) |
| `wget`, los dos a la vez | 2,98 s (21,5 MiB/s) | 4,78 s (13,4 MiB/s) |
| `curl.exe`, los dos a la vez | 7,04 s (9,1 MiB/s) | 7,79 s (8,2 MiB/s) |

- **La tanda de todo lo demás** (2026-12-11, commit `7a31dda`, en el Mac): `bash kernel/run.sh` sale
  con 0 en 26 minutos, la primera vez entera en el Mac. Los 3 arranques normales pasan; N11, las
  mejoras 7, 8 y 11, N12 (Q1: las capturas de Hélix y Linux iguales byte a byte; Q2: las 131
  líneas), N13 (E1, E2, E5 y las 36 líneas iguales a Linux), N15 (6 de 6) y N4 a N10 idénticos a
  Linux en los 3 arranques, y N10.1 a Windows 10. `ONLY=N16` y `ONLY=N17` pasan todos sus
  criterios. Con eso se cumplen la W6 de N17 y N18.6, salvo las mejoras 13 y 14, que tienen
  arranques propios (`kernel/m13.sh`, `ONLY=M14`) fuera de la tanda. Para llegar a ella hubo que
  arreglar tres cosas del Mac: el Linux de la vara de medir no estaba en el volumen
  (`kernel/linux-yardstick.sh`); el BusyBox del árbol de N12 y N13 era 644, y su Linux no
  encontraba un `init` que ejecutar; y el anillo de lo que dice el sistema inmune (N14.6) guardaba
  cada frase a su medida, y M9.5 veía moverse 16 bytes del montón entre dos vueltas.
- **Falta**: la tanda medida de N18.7, con el Mac libre.

## Hito N19 · actualizar sin miedo en el núcleo propio (fijado el 2026-12-11, antes de construirlo)

Con N18 construido se acabó la hoja de ruta. Lo siguiente, a petición de Marcos el 2026-12-11, es lo
que N14 dejó para después: los hitos J, K y M de Hélix Live (actualizar con dos ranuras y volver
atrás, el arranque verificado con las claves de la persona y el rescate), que en Hélix Live hacían
systemd y el núcleo Linux, y en el núcleo propio no existen. N19 es el J; el K y el M vendrán
después, cada uno con sus criterios. Marcos acordó la propuesta tal cual, criterios incluidos.

Hoy (I1, N14.7) el disco instalado tiene la partición de arranque, la del sistema sellado y la de
datos, y el cargador lleva dentro el núcleo con el sello de ese sistema: una versión nueva es otro
núcleo y otro sistema a la vez, y no hay dónde ponerla sin perder la que funciona.

**Diseño**:
- **El disco**: la partición de arranque, **Sistema A**, **Sistema B** (dos ranuras selladas, del
  mismo tamaño) y **Datos**. El núcleo de cada ranura, con su sello, está en la partición de arranque
  (`\HELIX\A`, `\HELIX\B`), junto a un fichero pequeño con el estado: qué ranura arrancar, los
  intentos que le quedan y cuál es la buena.
- **El cargador** elige la ranura por ese fichero y gasta un intento antes de arrancarla. El núcleo
  reconoce su sistema por su sello: de las dos particiones, la que cuadra con él.
- **Actualizar** (`helix-update`): una actualización llega en un disco (sin red, R9) con la versión,
  la imagen sellada y el núcleo, y el SHA-256 de cada pieza. Con la aprobación de la persona (P1, como
  instalar), la comprueba y la escribe en la ranura que no está en uso, con 3 intentos. No toca la
  ranura en uso.
- **Arrancar bien**: el arranque del sistema llega a la pantalla de entrada, con los servicios en
  marcha y el sistema inmune vigilando con lo aprendido. Entonces el núcleo marca buena la ranura; si
  no llega, se reinicia solo, y con los 3 intentos gastados el cargador vuelve a la buena.

En QEMU con OVMF, sin red:

| # | Criterio |
|---|---|
| N19.1 | **El disco.** La instalación deja la partición de arranque, Sistema A, Sistema B y Datos, y arranca de A con la versión 1 |
| N19.2 | **Actualizar.** Aprobado por la persona, `helix-update` comprueba la versión 2 y la escribe en B, con 3 intentos, sin tocar A (su SHA-256, antes y después). El arranque siguiente es de B, con la versión 2 |
| N19.3 | **Nada se pierde.** En la versión 2 el sistema inmune no vuelve a aprender, y siguen la persona, su contraseña y sus ficheros |
| N19.4 | **La buena se queda.** La versión 2 arranca bien, queda marcada buena, y el arranque siguiente vuelve a ser de ella, sin contar |
| N19.5 | **Vuelta atrás sola.** La versión 3 arranca, pero no bien (un servicio que necesita está roto). El equipo se reinicia solo, la intenta 3 veces y vuelve solo a la 2, que dice que la 3 no arrancó bien, en el puerto serie y en «Acerca de este equipo», sin perder nada de la persona |
| N19.6 | **Solo lo comprobado.** Una actualización con una pieza cambiada (su SHA-256 no cuadra), una que no es más nueva y una que la persona no aprobó se rechazan, sin escribir nada |
| N19.7 | **Lo demás, igual.** N11 (el sello), N14 (el primer arranque, instalar, apagar) y los demás arranques siguen pasando |

**Lo que N19 no cubre, y se dice**: quién hizo la actualización (firmarla con las claves de la persona
es N20, el hito K); actualizar el propio cargador; bajar las actualizaciones (llegan en un disco); un
fallo antes de que corra el núcleo.

**Al construirlo** (2026-12-11), lo que se decidió por el camino:
- **El estado** está en el sector 2 de la partición de arranque: FAT32 se guarda 32 sectores y usa
  el 0, el 1, el 6 y el 7. El cargador lo lee y lo escribe con el Block I/O de UEFI, y el núcleo por
  el driver del disco, sin tocar la FAT. Lo dice `kernel/slots-protocol.rs` (qué ranura arranca,
  cuál es la buena, los intentos, qué hizo el cargador la última vez y desde qué ranura, la versión
  de cada una y dónde está su núcleo, con un CRC-32), que incluyen el cargador, el núcleo, el
  instalador y `helix-update`; sus pruebas están en `helix-install`.
- **El núcleo de cada ranura** es un fichero de la partición de arranque (`\HELIX\A\KERNEL`,
  `\HELIX\B\KERNEL`) de 16 MiB enteros, hecho al instalar en un solo tramo de sectores: una versión
  nueva se escribe en su sitio, sin escribir la FAT desde Hélix. Su longitud la dice el estado.
- **Cada ranura** tiene el tamaño de la imagen más un cuarto, en MiB enteros, para una versión
  algo mayor: con la imagen de hoy (740 MB) las dos caben aún en un disco de 2 GiB.
- **El driver** sabe ver la segunda partición del tipo del sistema y la de arranque (un mensaje más,
  `PROBED_MORE`: el de siempre estaba lleno), y sirve al núcleo como tercer cliente, todo el disco,
  con una ventana suya y las respuestas por el canal de informes, como el `xhci` de la mejora 14. El
  núcleo (`slots.rs`) solo escribe el estado, los núcleos de las ranuras y la ranura que no está en
  uso.
- **Qué ranura sirve el núcleo**: la que dice el cargador; su sello decide si `fs` la sirve.
- **Arrancar bien**: la pantalla de entrada (`helix-display`, `helix-session` y `helix-kiosk`) y el
  sistema inmune vigilando, medio minuto seguido, antes de diez minutos. Si no, el núcleo reinicia y
  el cargador cuenta el intento.
- **La versión** es `/etc/helix/release`, un número que solo crece (`run.sh` lo pone con
  `HELIX_RELEASE`); `/etc/helix/version` sigue siendo el commit, para «Acerca de este equipo».
- **`helix-update` es `helix-install`** con otro nombre (un enlace en el disco): tiene ya la
  propuesta a la persona, los dispositivos y la escritura por trozos. Una actualización es un disco
  con una cabecera de texto (la versión, y cada pieza con su sitio, su longitud y su SHA-256) y las
  piezas; `helix-install --make-update` lo hace. Lo comprueba entero (la versión más nueva, que cada
  pieza quepa y su SHA-256) antes de escribir nada; luego escribe la imagen y el núcleo, relee la
  ranura, y solo entonces cambia el estado (`written`), por `/dev/helix/slots`.
- **La propuesta `update N` no dice qué versión trae**: nadie lee el disco antes de que la persona
  apruebe. Su consola dice la versión que corre, que la nueva tiene que ser más nueva y que se
  comprueba entera antes de escribir.
- **La imagen que arranca una persona (N14.1)** sale del código del instalador, así que también
  tiene las dos ranuras, y su cargador arranca el núcleo de la ranura A; el núcleo va además suelto
  en `\HELIX\PROGRAMS\KERNEL`, para que «Instalar Hélix» lo copie (`/dev/helix/kernel`).
- **«Acerca de este equipo»** usa la forma que tenía para el hito J de Hélix Live: la versión, su
  ranura y cómo fue la última actualización, ahora de `/dev/helix/slots`.

## Hito N20 · arranque verificado con las claves de la persona (propuesto el 2026-12-11, construido antes de fijarlo)

El hito K de Hélix Live, en el núcleo propio. El 2026-12-11 Marcos pidió dejar de esperar a los
arranques: construir primero e integrar y pulir después. Por eso N20 se construyó antes de que sus
criterios quedaran fijados. Los de abajo son una propuesta, y ninguno se ha comprobado aún en una
máquina.

Con N19, cualquiera que tenga el disco en la mano puede cambiar el cargador, el núcleo de una ranura
o el estado. `helix-update` comprueba que cada pieza es la que dice la cabecera, pero no quién
escribió la cabecera. N20 encadena el arranque con las claves de la persona.

En Hélix Live la cadena llegaba al núcleo y al `initrd`, y la raíz quedaba sin verificar hasta el
hito L (dm-verity). Aquí llega a la raíz desde el principio: el núcleo lleva el sello del sistema
(N11), y `fs` comprueba cada contenido del disco sellado contra él.

**Diseño**:
- **Las claves son de la persona**, las mismas que hace `os/keys.sh` para Hélix Live (openssl, RSA
  de 3072 bits). Se hacen una vez, en la máquina que construye Hélix, fuera del repositorio.
  - **PK, KEK y db**, de Secure Boot. La clave de db firma el cargador para el firmware, y también
    los núcleos de las ranuras para el cargador.
  - **`update`**, que firma las cabeceras de las actualizaciones.
  - En el disco sellado va solo lo público: `/etc/helix/keys/update.pem` y
    `/etc/helix/keys/db.crt`.
- **El firmware** arranca solo el cargador firmado con una clave de su db (`sbsign`). En la prueba
  irá OVMF con solo las claves de la persona (`virt-fw-vars`).
- **El cargador** ve Secure Boot en la variable `SecureBoot` y lee las claves RSA de la variable
  `db` (sus certificados X.509).
  - Con Secure Boot activo, arranca el núcleo de una ranura solo si lleva una firma de una de esas
    claves (`helix-sign`: la firma va detrás del ELF).
  - Si no la lleva, no lo arranca y va a la ranura buena, como cuando una versión gasta sus
    intentos, y lo dice en el estado (`refused`).
  - El núcleo que lleva dentro lo cubre la firma del propio cargador.
  - Así el cargador no tiene clave propia: confía en lo que confía el firmware.
- **El núcleo** dice si Secure Boot estaba activo y quién firmó el núcleo: por el puerto serie y en
  `/dev/helix/slots`. Esto lo ve también «Acerca de este equipo».
- **Actualizaciones firmadas**: la última línea de la cabecera, `signature`, es la firma con la clave
  de actualizaciones de todo lo que hay antes.
  - Un sistema con `/etc/helix/keys/update.pem` en su disco sellado no acepta una actualización sin
    esa firma, y la comprueba antes de creer nada de lo que dice.
  - Con `db.crt`, tampoco acepta una actualización cuyo núcleo no firmó la clave de db: el cargador
    no lo arrancaría.
  - Un sistema hecho sin claves sigue como en N19, comprobando solo los SHA-256, y lo dice.
- **Construir con claves**: `HELIX_KEYS=<carpeta> bash kernel/run.sh` pone las públicas en el disco
  sellado. Además, `kernel/sign.sh` firma el cargador (`sbsign`) y el núcleo
  (`helix-install --sign-kernel`) con db, en el contenedor de construcción, con la carpeta de las
  claves de solo lectura.
- **Las operaciones privadas son de openssl** (`openssl dgst -sha256 -sign`), en la máquina que
  construye. El código de Hélix solo comprueba firmas, y comprueba también lo que acaba de firmarse
  antes de escribirlo.

En QEMU con OVMF, sin red (la propuesta):

| # | Criterio |
|---|---|
| N20.1 | **Solo sus claves.** El firmware de la prueba tiene en PK, KEK y db solo las claves de la persona, con Secure Boot activo. Hélix arranca así, y el núcleo dice que Secure Boot estaba activo y quién firmó el núcleo que corre |
| N20.2 | **Lo que no firmó, no arranca.** El firmware no arranca un cargador sin firmar ni uno firmado con otra clave. El cargador no arranca el núcleo de una ranura con un byte cambiado, uno firmado con otra clave ni uno sin firma: vuelve a la ranura buena y lo dice, en el puerto serie y en «Acerca de este equipo» |
| N20.3 | **La cadena llega a la raíz.** Con Secure Boot activo, un byte cambiado en el sistema de la ranura en uso se detecta al leerlo (N11), como sin Secure Boot |
| N20.4 | **Actualizaciones firmadas.** `helix-update` rechaza, sin escribir nada, cuatro actualizaciones: una sin firma, una firmada con otra clave, una con la cabecera cambiada después de firmarla, y una bien firmada cuyo núcleo no firmó db |
| N20.5 | **N19, con Secure Boot.** N19.2 a N19.6 se cumplen con Secure Boot activo y actualizaciones firmadas |
| N20.6 | **Las privadas no salen.** Ninguna clave privada está en la imagen, en las actualizaciones ni en el repositorio. Se buscan byte a byte y no aparecen |
| N20.7 | **Lo demás, igual.** Sin `HELIX_KEYS`, el sistema se construye y arranca como antes, y los arranques de siempre siguen pasando |

**Lo que N20 no cubre, y se dice**:
- **Poner las claves en un PC de verdad**, en el modo Setup de su firmware.
- **El arranque medido con el TPM**, y revocar o cambiar las claves (dbx).
- **Una ranura buena cuyo núcleo se rechaza**: el cargador se para y dice por qué. Arrancar un
  rescate entonces es el hito M de Hélix Live, que será N21.
- **Dónde guarda la persona sus privadas**: en una carpeta de la máquina que construye, sin cifrar.

**Al construirlo** (2026-12-11):
- **`helix-sign`** (`kernel/helix-sign`) es código propio, sin nada de fuera (N1.6), sin `std` ni
  reserva de memoria. Lo comparten el cargador y `helix-update`, y contiene:
  - la comprobación de RSA PKCS #1 v1.5 con SHA-256, en forma de Montgomery (de 2048 a 4096 bits);
  - lo poco de DER que hace falta (la clave de un certificado X.509 o de un `PUBLIC KEY`, y el
    nombre común del certificado) y PEM;
  - las listas de firmas de EFI (la variable `db`);
  - el formato del núcleo firmado: el ELF, la firma y 16 bytes al final (`HXSIGNED`, la longitud de
    la firma y la del ELF).

  Sus pruebas, en el anfitrión, comprueban firmas que hizo openssl. Su firma de prueba, con una
  clave que solo sirve para las pruebas, da byte a byte la misma que openssl.
- **El núcleo firmado arranca también donde nada lo comprueba**: el cargador toma el ELF por sus
  cabeceras de programa, y los bytes de detrás no estorban.
- **El estado de las ranuras** tiene un valor nuevo en `last`, `REFUSED`, que escribe el cargador.
  `/dev/helix/slots` dice `refused`, `secure` y `signer`.
- **BootInfo** tiene tres campos más al final: `secure`, `signer` y `signer_len`.

**La prueba** (escrita el 2026-12-11, al integrar): `bash kernel/n20-host.sh`.
- **Las claves son de prueba**: `os/keys.sh` las hace en `~/.helix-n20-keys`, fuera del repositorio,
  y no son de nadie. Con ellas se construyen las versiones 1 y 2 (`HELIX_KEYS`), en `out/n20`.
- **`kernel/n20.sh`**, en el contenedor de construcción, con OVMF y Secure Boot (SMM) y solo esas
  claves:
  - el firmware, con la partición de arranque como carpeta (vvfat): el cargador firmado arranca; ni
    uno sin firma (`sbattach --remove`) ni uno firmado con otra clave de db;
  - N20.1 y N20.4 en el primer arranque: cuatro discos de actualización rechazados, sin firma,
    firmado con otra clave, con la cabecera cambiada tras firmarlo y con un núcleo que firmó otra
    clave de db; y el quinto, bien firmado, escrito en B;
  - N20.3 y la versión 2 a prueba: un byte cambiado en `/usr/bin/sort` de B;
  - N20.2 en el cargador: el núcleo de B con un byte cambiado, firmado con otra clave y sin firma
    (`kernel/n20-slot.py` lo escribe en su sitio y en el estado), cada uno desde el disco que dejó
    el paso anterior;
  - N20.6 con `kernel/n20-keys.py`: d, p, q y el PEM de cada privada, en el disco, las
    actualizaciones, los ficheros de cada versión y todo lo que guarda git.
- **N20.5** es la prueba de N19 con Secure Boot y actualizaciones firmadas (`N19_KEYS`).

## Hito N21 · el rescate: una ranura rota no deja el equipo atascado (propuesto el 2026-12-11, construido antes de fijarlo)

El hito M de Hélix Live, en el núcleo propio. Como N20, se construyó antes de fijar sus criterios
(construir primero, integrar después): los de abajo son una propuesta, y ninguno se ha comprobado
aún en una máquina.

N19 y N20 dejaron tres huecos:
- **Una ranura que ya arrancó bien no cuenta sus intentos.** Si deja de arrancar bien, por ejemplo
  con un byte cambiado en su sistema, el núcleo no la marca buena, pero tampoco reinicia: el
  vigilante de N19 solo miraba las versiones a prueba.
- **Una ranura buena cuyo núcleo se rechaza** (N20) para el cargador.
- **Con las dos ranuras rotas no hay a qué volver**, ni con qué arreglarlo sin reinstalar y perder
  Datos.

**Diseño**:
- **Cada arranque cuenta.**
  - Cada ranura tiene sus intentos. El cargador gasta uno en cada arranque de cualquier ranura, y
    el núcleo se los devuelve todos (3) cuando arranca bien.
  - Una ranura sin intentos deja paso a la otra, si a esa le quedan.
  - El estado guarda la versión que arrancó bien en cada ranura, para decir «arrancaba bien y dejó
    de hacerlo» y no «no arrancó».
  - El vigilante de N19 mira ahora todos los arranques desde una ranura, no solo los de prueba.
  - Es el segundo formato del estado (`HXSLOTS2`). El cargador del disco solo lee el suyo, y el
    cargador no se actualiza: un disco instalado antes de N21 se instala otra vez.
- **Un núcleo rechazado también deja paso.** El cargador no tiene intentos que gastar en un núcleo
  sin firma: deja esa ranura sin intentos y va a la otra (`refused`), o al rescate.
- **El rescate.** Sin ranura que arrancar, el cargador arranca el núcleo que lleva dentro, que su
  firma cubre, con `BootInfo::rescue`.
  - Corre desde la memoria y no monta ninguna ranura ni Datos. El driver del disco sirve solo al
    núcleo (un `LAYOUT` sin más clientes).
  - El cargador le dice cómo encontró el núcleo de cada ranura: firmado por db, rechazado o sin
    comprobar.
  - Lo que mira y lo que hace es del anillo 3: `helix-install --rescue`, que el instalador copia a
    la partición de arranque. El núcleo lo corre solo si es el que se compiló con él (su SHA-256,
    `HELIX_RESCUE_SHA256`): el núcleo está firmado, y la partición de arranque no.
  - Lo que escribe sale en la pantalla y por el puerto serie (`HELIX-RESCUE:`). Hasta que un
    programa toma la pantalla, el núcleo dibuja ahí sus propias líneas.
- **Lo que dice de cada ranura**:
  - su versión y los intentos que le quedan;
  - si arrancó bien antes;
  - si el cargador aceptó su núcleo;
  - si su sistema cuadra con el sello que lleva su núcleo, y qué fichero no cuadra.

  Cada núcleo lleva su sello detrás de una marca (`HELIX-SEAL-MARK1`), para leerlo del fichero sin
  ejecutarlo. La comprobación lee la ranura entera, como la iría encontrando `fs`
  (`helix-install/src/sealed.rs`).
- **Con qué claves comprueba una actualización**: con las de la ranura cuyo núcleo cuenta (firmado,
  o Secure Boot apagado) y cuya tabla es la de su sello. `/etc/helix/keys`, cada fichero contra su
  inodo, aunque otro byte de esa ranura haya cambiado: son las claves que confiaba el sistema
  instalado. Con Secure Boot activo y sin claves enteras en ninguna ranura, no se escribe nada.
- **Qué escribe y dónde.**
  - Busca en los discos libres una actualización que pueda entrar: comprobada como en
    `helix-update` y no más vieja que la versión más nueva del disco.
  - La escribe en una ranura que no cuadra. Si cuadran las dos, o ninguna, en la de versión más
    vieja.
  - Con la aprobación de la persona (la propuesta `update N`, Ctrl+Alt+H, que dice «the rescue,
    into slot X»), la escribe como `helix-update`: la comprueba entera y le da 3 intentos.
  - El estado dice que la escribió el rescate (`rescued`), y la versión que arranca lo dice.
  - Después el núcleo reinicia. Sin actualización, o sin aprobación, no escribe nada y se queda
    esperando: no reinicia.

En QEMU con OVMF y Secure Boot, sin red (la propuesta):

| # | Criterio |
|---|---|
| N21.1 | **Lo que ya arrancó bien también cuenta.** Al arrancar bien, la versión 2 en B vuelve a tener 3 intentos. Con un byte cambiado en un fichero de B, no llega a arrancar bien: el equipo reinicia, y tras tres intentos vuelve solo a la versión 1 en A, que dice que la 2 arrancaba bien y dejó de hacerlo. No hay un cuarto intento de B |
| N21.2 | **Un núcleo rechazado también deja paso.** Con un byte cambiado en el núcleo de B (la versión 2, que arrancó bien), el cargador lo rechaza y arranca la versión 1 en A, que lo dice. El núcleo de B no llega a correr |
| N21.3 | **Con las dos ranuras rotas, arranca el rescate, solo.** Con un byte cambiado también en un fichero de A, tras los intentos de A arranca el rescate, sin montar ninguna ranura ni Datos. De cada ranura dice, en la pantalla y en el puerto serie: su versión, que no le quedan intentos, si el cargador aceptó su núcleo y qué fichero no cuadra (el que se cambió). Después espera sin reiniciar |
| N21.4 | **El rescate arregla desde un disco de actualización.** Rechaza un disco sin firma, y dice por qué. Ofrece la versión 2 y, con la aprobación de la persona, la comprueba entera, la escribe en una ranura que no cuadra, con 3 intentos, y reinicia. La versión 2 arranca bien desde esa ranura y dice que la escribió el rescate. Lo de la persona sigue igual (N19.3) |
| N21.5 | **Lo demás, igual.** N19 y N20 se siguen cumpliendo con el estado nuevo. Cambia, y se fija aquí, lo que N19.4 llamaba «sin contar»: la ranura buena gasta un intento en cada arranque y los recupera al arrancar bien |

**Lo que N21 no cubre, y se dice**:
- **Un disco instalado antes de N21**: su cargador no lee el estado nuevo, y arranca el núcleo que
  lleva dentro, como un medio. Actualizar el propio cargador sigue fuera.
- **Un rescate que se actualice con el sistema**: el rescate es el núcleo del cargador, el de la
  instalación.
- **Discos que se conectan con el rescate ya en marcha**: la lista de discos se hace una vez.
  Se conecta el disco y se reinicia.
- **Apagar desde el rescate**: con el botón de la máquina.
- **El rescate solo con virtio-blk**, como las ranuras (I1): el driver es el único que dice lo
  que hay en el disco.

**Al construirlo** (2026-12-11):
- **Lo que decide el rescate es código puro y probado en el anfitrión** (`cargo test -p
  helix-install`):
  - el estado nuevo (`slots_tests`);
  - la comprobación de una imagen sellada y la lectura de un fichero por su ruta (`sealed.rs`,
    sobre una imagen helixfs hecha en la prueba);
  - qué ranura escribir y qué disco sirve (`rescue.rs`).
- **Los dispositivos del rescate** (`disks.rs`) solo los abre su proceso, y solo mientras es el
  rescate:
  - `/dev/helix/slot-a`, `slot-b`, `kernel-a` y `kernel-b`, de solo lectura;
  - los discos libres, de solo lectura;
  - `into A|B`, escrito en `/dev/helix/slots`, que dice qué ranura escribir.

  Escribir sigue siendo `update N`, con la aprobación de la persona.
- **La línea `I1 check: slots ...`** dice ahora los intentos de cada ranura, `well` y `rescued`.
  `n19.sh` y `n19.py` la leían con el formato de antes, y se ajustarán al integrar.

**La prueba** (escrita el 2026-12-11, al integrar): `bash kernel/n21-host.sh`, con las versiones y
las claves de N20 y Secure Boot. `kernel/n21.sh` hace el disco instalado y escribe la versión 2 en B
desde el anfitrión (`helix-install --apply-update`), y luego:
- N21.1: la 2 arranca bien y el estado le devuelve sus 3 intentos. Con un byte cambiado en
  `/usr/bin/helix-display` de B (la pantalla de entrada no llega), tres intentos y vuelta sola a la 1,
  sin cuarto;
- N21.2: desde el disco de antes, el núcleo de B con un byte cambiado, rechazado por el cargador;
- N21.3 y N21.4: desde el disco de N21.1, el mismo fichero cambiado en A. Tras los intentos de A, el
  rescate. Rechaza el disco sin firma, ofrece la 2 en A (la más vieja de dos ranuras rotas), espera
  sin reiniciar, y con la aprobación de nuria la escribe y arranca de ella.

**Al integrarlo** (2026-12-11, con los primeros arranques de desarrollo de N19 a N21, que pidió
Marcos ese día):
- **`n19.sh` y `n19.py`, con el estado nuevo.** Lo que esperan en cada paso sale de las reglas de
  `slots-protocol.rs`: tras instalar, `tries 3 0`; la versión 2 escrita en B, `tries 3` en B; al
  volver atrás, `tries 0 3 ... well 0 2 rescued -`. El núcleo dice la vuelta atrás con las palabras
  del cargador (`last_said`): «did not come up well: it used up its tries: on version 2 (slot B) by
  itself».
- **El primer arranque de la máquina también arranca bien.** Arrancar bien pedía el sistema inmune
  vigilando, pero en el primer arranque aprende, y solo cuenta sus 120 s desde que entra una persona
  (`learning.rs`). Con «cada arranque cuenta», un disco recién instalado en el que nadie entra en 10
  minutos reiniciaba tres veces y acababa en el rescate. Ahora, si no había nada aprendido guardado,
  el inmune aprendiendo cuenta como su estado bueno (`learning::first_boot`). Si había algo guardado y
  no se puede leer, no: una versión que pierde lo aprendido no arranca bien.

## Mejora 13 · varios núcleos de la CPU, con un cerrojo grande (fijada el 2026-11-06, antes de escribir el código)

Hoy el núcleo corre en una sola CPU, y está hecho para eso:
- **Nada es de cada CPU.** Hay una sola GDT y un solo TSS, con sus pilas de excepción, y la entrada
  de las llamadas al sistema guarda la pila del usuario en dos variables globales antes de que corra
  una línea de Rust.
- **La exclusión mutua es apagar las interrupciones** (`without_interrupts`, en 116 sitios). No hay
  ningún cerrojo.
- **El planificador tiene un solo «hilo en marcha»**, la FPU un solo dueño, y la TLB se invalida solo
  en la CPU que cambia la memoria.
- **El cargador no le pasa al núcleo las tablas ACPI**, y nadie lee la MADT, que dice qué CPUs hay.
- **A los programas de Linux se les dice que hay una CPU**, y QEMU nunca recibe `-smp`.

Se hace como mejora, no como hito, para no volver a correr los números de N16 y N17.

**Diseño**: primero un cerrojo grande, como hicieron Linux 2.0 y FreeBSD 5. Dentro del núcleo, una
sola CPU a la vez; el código de los programas, en todas a la vez. Así, todo lo que hoy protege
`without_interrupts` sigue protegido, y cada sitio que lo necesite se cambia después por un cerrojo
fino.
- **El cargador** pasa la RSDP de las tablas ACPI (de la tabla de configuración de UEFI) y reserva
  una página por debajo de 1 MiB, para el código con el que arranca cada CPU.
- **El núcleo**:
  - Lee la MADT y arranca las demás CPUs (INIT, SIPI, SIPI).
  - Cada CPU tiene lo suyo: su bloque (al que apunta su GS, con `swapgs` al entrar desde el anillo
    3), su GDT y su TSS con sus pilas de excepción, su pila para las llamadas al sistema y su
    temporizador. Solo la CPU de arranque cuenta el tiempo (`TICKS`).
- **El cerrojo grande**:
  - Lo toma cada entrada al núcleo: una llamada al sistema, una interrupción o una excepción.
  - Lo suelta la vuelta al anillo 3.
  - Un hilo del núcleo lo tiene mientras corre. El hilo ocioso lo suelta mientras espera.
- **El planificador**:
  - Un hilo corre en una sola CPU a la vez.
  - Una CPU sin trabajo se para, y otra la despierta con una interrupción entre procesadores (IPI)
    cuando hay un hilo listo.
- **La memoria**:
  - Cuando cambia un espacio de direcciones que otra CPU está usando, esa CPU lo sabe por un IPI e
    invalida su TLB antes de que la llamada vuelva.
  - Una pila del núcleo se suelta solo cuando su hilo no está en ninguna CPU.
- **La FPU** se guarda y se recupera en cada cambio de hilo, no al primer uso.
- **Linux**: `/sys/devices/system/cpu/online` y `possible` dicen las CPUs que hay, y
  `sched_getaffinity` y `sched_setaffinity` las cuentan y se respetan.
- **La prueba**: QEMU con `-smp 4` y con `-smp 1`, y el Linux de Ubuntu con lo mismo, el mismo día.

En QEMU con OVMF, sin KVM (cada CPU emulada es un hilo de QEMU):

| # | Criterio |
|---|---|
| S1 | **Arrancan todas.** Con `-smp 4`, el núcleo encuentra 4 CPUs en la MADT, las arranca, y cada una dice su identificador de APIC. Con `-smp 1`, una, como hoy |
| S2 | **Los programas corren a la vez.** Un programa de Linux con 4 hilos de cálculo puro (`linux-check`, sin llamadas al sistema en el bucle) tarda al menos 2,5 veces menos con 4 CPUs que con 1. El `sort` de coreutils de Ubuntu, sin tocar, con `--parallel=4`, tarda menos con 4 CPUs que con 1, y lo que escribe es lo mismo que en Linux |
| S3 | **La memoria compartida, sin restos.** Con 4 hilos en 4 CPUs, uno quita una página (`munmap`) que los otros tres están leyendo. Desde que la llamada vuelve, cada lectura de los otros falla (`SIGSEGV`): ninguno lee lo que había. Igual con `mprotect` y una escritura |
| S4 | **La ley y el sistema inmune, en todas.** Un hilo fijado a la CPU 3 (`sched_setaffinity`) intenta leer `/etc/shadow`: el núcleo lo bloquea, y el sistema inmune lo ve y actúa como en la CPU 0 (A3, N3) |
| S5 | **Lo demás, igual.** N1 a N11, las mejoras 6 a 12 y N15 pasan en los 3 arranques normales con `-smp 4`, y en uno con `-smp 1` |
| S6 | **Medido**, en la misma máquina emulada, en Hélix y en Linux: lo que tardan S2 con 1, 2 y 4 CPUs, y cuánto tiempo espera cada CPU por el cerrojo grande durante S2 y durante los casos de N4 |

**Lo que la mejora 13 no cubre, y se dice**:
- **Las llamadas al sistema no corren a la vez**: con el cerrojo grande, un programa que pasa el
  tiempo en el núcleo no va más rápido con más CPUs. Los cerrojos finos son el paso siguiente.
- **Hardware de verdad**: solo la MADT y las CPUs de QEMU, sin x2APIC, sin NUMA, y sin quitar o
  poner CPUs en marcha.
- **Hélix Live** no cambia: corre sobre Linux, que ya usa todas las CPUs.

### Fase 2: lo que se encontró, como pasó (2026-11-06 a 2026-11-10)

La fase 2 es el cerrojo grande, `swapgs` en cada entrada y salida, un planificador con el hilo de
cada CPU y la FPU guardada y recuperada en cada cambio de hilo. Todo con `kernel/m13.sh`, sobre un
disco de un `kernel/run.sh` anterior, y nunca como pasada.

- **El primer arranque con `-smp 4` se paró en N8**: un `iretq` con un marco a cero. La CPU cargaba
  CR3 en `switch_once` y seguía en la pila del hilo que dejaba, así que volvía a tomar entradas de
  esa pila. Cuando la ranura de la pila se daba a un hilo nuevo, su primer marco iba a parar al marco
  viejo, y el nuevo se quedaba a cero. Ahora CR3 se carga en `trap_common`, ya en la pila siguiente.
- **Un `WAKE` en cada despertar** hacía que una petición y su respuesta fueran de una CPU a otra, con
  una interrupción en cada sentido: N3.6 pasó de unos 91 000 ciclos a 551 275. Ahora un hilo
  despertado espera al siguiente cambio de la CPU que lo despertó, como con una sola CPU.
- **M11.1** (como mucho 450 000 ciclos por apertura de `abre`) falló en los arranques de la fase 2
  con `-smp 4`, entre 454 215 y 566 903 ciclos. El informe de la fase 2 lo achacó a la carga del
  ordenador, porque el núcleo sin cambiar, arrancado la misma tarde con otro QEMU al lado, dio 569 081.
  **Eso era falso.** Tras unir main (9c32dc3) el 2026-11-10, con un disco nuevo, el núcleo de main dio
  432 142 con `-smp 1`. El de la mejora 13 dio 555 149 con `-smp 1` y 511 656 con `-smp 4`: el coste
  era de la fase 2, también con una sola CPU.
- **De dónde salía.** Un núcleo de prueba que no guardaba ni recuperaba la FPU (nunca subido) dio
  N3.6 en 98 041 ciclos, frente a 127 269. En QEMU (TCG), XSAVE y XRSTOR con AVX son bucles de unas
  90 lecturas o escrituras cada uno: unos 15 000 ciclos por cambio de hilo. Las dos tareas de N3.6 no
  tocan la FPU y en main no pagaban nada. Lo demás era la entrada al núcleo: N2.6 pasó de 613 a 1 056
  ciclos por el cerrojo, `swapgs` y lo de cada CPU.
- **Marcos decidió mantener la FPU en cada cambio**, nunca al primer uso, porque así se evita LazyFP
  (CVE-2018-3665), que afecta al i7-8700 de este PC, y abaratarla:
  - **Paso 1** (e1c3d91). XSAVEOPT donde lo hay: QEMU `-cpu max` tiene XSAVEOPT y XGETBV con ECX
    1, no XSAVEC ni XSAVES. Además, cada parte que queda como al arrancar se marca así en la cabecera
    del área, y XRSTOR la deja como al arrancar en vez de leerla. TCG no lleva la cuenta de las partes
    en uso: XSAVEOPT las escribe todas, y XINUSE dice que todas se usan. Lo que ahorra allí es esa
    marca. La recuperación sigue pidiendo todas las partes: una que no pidiera conservaría la del hilo
    anterior, que es LazyFP otra vez. Resultado: N3.6 119 785 con `-smp 1` y 131 032 con `-smp 4`;
    M11.1 486 237 y 502 628.
  - **Paso 2** (54efe16). Mientras la CPU de arranque es la única, el cerrojo no se toma ni se suelta.
    Lo que hace `trap_common` a la salida va en una sola palabra. Lo que obliga a una tarea a dejar su
    CPU se mira solo cuando algo lo marca. Resultado: N2.6 881 con `-smp 1` y 1 002 con `-smp 4`;
    N3.6 122 309 y 127 195; M11.1 474 117 y 506 435.
- **El núcleo de main, arrancado justo después de los del paso 2**, con el mismo QEMU ajeno al lado,
  dio M11.1 467 088 (dos horas antes, 432 142), N2.6 582 y N3.6 87 530. Con carga, el margen de
  M11.1 cae dentro del ruido. Aun así, **S5 no se cumple**: M11.1 no pasa con `-smp 4` ni con
  `-smp 1`, y no se ha cambiado nada más para esconderlo.
- **M13.3-dev**, una línea de desarrollo y no un criterio: ocho tareas `fpu-wide` a la vez, cuatro
  con valores propios de x87, SSE y AVX y cuatro con ellos como al arrancar. En 10 000 turnos cada
  una, ninguna encontró nada distinto de lo que dejó, y con `-smp 4` cada una pasó por las cuatro
  CPUs.

### Fase 3: la TLB de las demás CPUs, la afinidad y lo medido (2026-11-10)

La fase 3 deja que los hilos de un mismo proceso corran a la vez en varias CPUs, y añade las
pruebas de S2, S3 y S4 (`tests_m13.rs`, al final del arranque normal, con al menos 4 CPUs). Los
criterios no se han movido.

**El diseño de la invalidación (S3)**. Cuando una entrada al núcleo quita una página (`munmap`) o le
quita derechos (`mprotect`, la alternancia W^X) en un espacio que otra CPU tiene en CR3, el núcleo lo
apunta. El marco de la página no se suelta todavía. Al final de esa entrada, antes de soltar el
cerrojo grande, pide a cada una de esas CPUs que vacíe su TLB y espera a que lo haga; luego suelta
los marcos (`tlb.rs`). Así `munmap` y `mprotect` no vuelven al anillo 3 hasta que ninguna CPU puede
traducir con lo de antes.

Para pedirlo había dos caminos: esperar el cerrojo con las interrupciones encendidas, o mirar la
petición mientras se espera. **Se eligió mirarla mientras se espera**: cada CPU tiene un contador de
peticiones y otro de respuestas (`flush_wanted` y `flush_done`, en su bloque). La CPU que pide suma
uno al primero y le manda un IPI `FLUSH`. La otra puede estar:
- **En el anillo 3 o en su bucle ocioso**: toma el IPI, que no necesita el cerrojo, vacía su TLB y
  contesta.
- **Esperando el cerrojo**, con las interrupciones apagadas: no puede tomar el IPI, pero su bucle de
  espera mira su contador en cada vuelta (`bkl::wait_for`) y contesta desde ahí.
- **Saliendo del núcleo**, ya sin el cerrojo y antes de `iretq`: toma el IPI en cuanto vuelve al
  anillo 3.

Con las interrupciones encendidas mientras se espera, una interrupción llegaría a una CPU que aún no
tiene el cerrojo y que, para atenderla, tendría que tomarlo. Todo el camino de entrada, que hoy corre
con las interrupciones apagadas hasta tener el cerrojo, tendría que poder interrumpirse. Mirar la
petición son unas líneas en el bucle de espera y no cambia nada más. Con solo el IPI y las
interrupciones apagadas, la CPU que pide y la que espera el cerrojo se esperarían la una a la otra
para siempre.

Lo que no hace falta pedir:
- **Las CPUs que corren otro espacio**: cada cambio de hilo ya carga CR3 (`trap_common`), así que una
  CPU solo guarda en su TLB entradas del espacio que corre ahora (`PerCpu::root`).
- **Dar más derechos**: una entrada vieja solo hace fallar el acceso, y el fallo encuentra la página
  como está.

Lo que la fase 3 encontró al quitar `busy_elsewhere`, antes de arrancar, y arregló:
- **Dos hilos que fallan a la vez en la misma página**: el segundo, al tomar el cerrojo, la
  encuentra ya puesta, y la habría puesto otra vez. Ahora `linux::fault` mira primero si la página ya
  permite el acceso.
- **`execve` en un proceso con más hilos**: soltaba el espacio viejo mientras otro hilo, en otra
  CPU, aún no lo había dejado. Ahora espera a que ninguna CPU lo tenga (salvo el que presta `vfork`).
  Además, si algo llegara a soltar un espacio que otra CPU aún tiene, el núcleo se para
  (`memory::destroy_address_space`).
- **Una llamada al sistema que se queda sin hacer**, porque el hilo deja su CPU en la entrada (lo
  terminan, lo congelan o ya no es de su afinidad), volvía con lo que hubiera en `rax`. Ahora se
  repite cuando el hilo vuelve a correr.

**La afinidad (S4)**. Cada hilo tiene sus CPUs (`sched_setaffinity` y `sched_getaffinity`, que las
cuentan entre las que hay), y un hilo o proceso nuevo hereda las de quien lo crea, como en Linux. Una
CPU solo toma hilos de su afinidad; uno que se queda sin CPU porque su afinidad no la incluye
despierta a una de las suyas. `/sys/devices/system/cpu/online` y `possible` dicen las CPUs en marcha
(`0-3`).

**Para la mejora 14**: una línea de arranque dice lo que dejó el firmware. Dice `IA32_APIC_BASE` y si
tiene el modo x2APIC (EXTD), cuántas entradas de cada tipo tiene la MADT y cuántas CPUs arrancaron.
Con x2APIC encendido, el núcleo usa el APIC por sus MSR en vez de por la ventana de memoria, y las
demás CPUs se ponen en el mismo modo al arrancar. La MADT da CPUs también por sus entradas de tipo
9. En QEMU, un fichero de arranque `x2apic` (`X2APIC=1 bash kernel/m13.sh`) enciende el modo para
probarlo. Esto va más allá de lo que la mejora 13 dijo cubrir («sin x2APIC»), y no cambia sus
criterios. **El camino por los MSR no se ha probado**: el QEMU del constructor (8.2) no tiene x2APIC
sin KVM. Con `-cpu max,+x2apic` dice «TCG doesn't support requested feature», y el núcleo dice que
la CPU no lo tiene y sigue con la ventana de memoria.

**Cómo se mide S2**: «con 4 CPUs y con 1» es el mismo programa en el mismo arranque con `-smp 4`,
una vez solo en la CPU 0 (`sched_setaffinity`, con `linux-check calc` y `linux-check pin`) y otra en
las cuatro. Así es la misma máquina, a la misma hora y con la misma carga en el PC. En Linux se hace
igual (`kernel/m13-linux.sh`). El arranque con `-smp 1` dice también, en una línea de desarrollo, lo
que tardan allí.

**Lo que dieron los arranques de desarrollo**, como pasó (`kernel/m13.sh`, nunca una pasada):
- **Primero, con `-smp 4`** (con otro QEMU del constructor corriendo al lado). M13.1 a M13.4
  pasaron a la primera. Fallaron:
  - N8.5: los marcos libres pasaron de 246 967 a 246 968. Se encontró por qué en `tlb.rs`. Con la
    tabla de marcos por soltar llena, la invalidación se hacía allí mismo, pero el marco que no
    cabía se guardaba después, sin nada pendiente que lo soltara. Se soltaba en la invalidación de
    una entrada posterior. El `sort` de N8 suelta 64 MiB de golpe mientras sus otros hilos corren
    en otras CPUs, y la tabla tenía 64 huecos. Ahora ese marco se suelta en el acto, y la tabla
    tiene 512.
  - M10.5 y M12.3, porque fallaba algo anterior.
  - M11.1, con 499 331 ciclos.
- **Después, con `-smp 4` y con `-smp 1`** (con otro QEMU del constructor al lado al empezar):
  - Con `-smp 4` pasaron 91 comprobaciones. Fallaron M11.1 (497 839) y M12.3, por M11.1.
  - Con `-smp 1` pasaron 88. Fallaron M11.1 (476 620) y M12.3.
  - N2.6 dio 857 y 735 ciclos; N3.6, 128 505 y 114 662.
- **Tercero, con `X2APIC=1` y `-smp 4`** (sin x2APIC, como se ha dicho; con otro QEMU del
  constructor al lado), **el arranque se paró en N8.5**: un fallo de protección general en el `iretq`
  de `trap_common`, en el anillo 0. En el `-smp 1` que siguió pasaron 88 comprobaciones, y fallaron
  M11.1 (458 153) y M12.3.
  - Para verlo de cerca: `ONLY=M13 SMP=4 bash kernel/m13.sh` (el disco, N8 cuatro veces y luego S2
    a S4), y una línea más en el pánico: la CPU, su hilo, su CR3 y las cinco palabras a las que
    volvía `iretq`. Se repitió en la tercera vuelta de N8: la CPU 1 volvía a un hilo nuevo con su
    primer marco todo a cero.
  - **Por qué**: la CPU que crea un hilo escribe su primer marco en la pila del núcleo del hilo, y
    guarda esa pila en su TLB hasta su siguiente cambio de hilo. Con los hilos de un proceso en
    varias CPUs, esa CPU puede seguir con su propio hilo mientras el nuevo corre en otra, termina y
    suelta su pila. La ranura se da a otro hilo nuevo, y su primer marco, escrito por la entrada
    vieja, iba al marco físico viejo: ya libre, y quizá de otro. El marco nuevo se quedaba a cero.
    En la fase 2 no podía pasar, porque el hilo nuevo no corría hasta que su creador dejaba la CPU,
    y eso carga CR3.
  - **Arreglo** (646bac1): los marcos de una pila del núcleo se sueltan solo cuando todas las demás
    CPUs que no están en su bucle ocioso han vaciado su TLB. Una ronda de `FLUSH` al soltarla. Una
    CPU en su bucle ocioso cargó CR3 al entrar en él y no ha tocado ninguna pila desde entonces.
  - Después, dos arranques de `ONLY=M13` (ocho vueltas de N8) pasaron enteros.
- **Cuarto, con el arreglo, con `-smp 4` y con `-smp 1`** (sin otro QEMU al lado):
  - Con `-smp 4` pasaron 91 comprobaciones. Fallaron M11.1 (487 190) y M12.3.
  - Con `-smp 1` pasaron 88. Fallaron M11.1 (461 907) y M12.3.
  - N2.6 dio 907 y 747 ciclos; N3.6, 125 978 y 115 592.
  - `calc 4` con 1, 2 y 4 CPUs: 140, 72 y 39 ms (2,95 veces menos). `sort`: 1 217, 911 y 789 ms.
  - En el arranque con `-smp 1`, `calc 4` tardó 141 ms, lo mismo que en la CPU 0 sola del
    arranque con `-smp 4`. El `sort`, 3 838 millones de ciclos, frente a 4 298 millones en la CPU 0
    sola con `-smp 4`.

**S2 y S6**, del segundo arranque con `-smp 4`, y de Linux el mismo día en la misma máquina
emulada (`kernel/m13-linux.sh`, sin otro QEMU al lado):

| | 1 CPU | 2 CPUs | 4 CPUs | 1 / 4 |
|---|---|---|---|---|
| `linux-check calc 4`, Hélix | 139 ms | 72 ms | 38 ms | 2,82 (el primero, 2,79) |
| `linux-check calc 4`, Linux | 167 ms | 83 ms | 58 ms | 2,88 |
| `sort --parallel=4`, Hélix | 1 232 ms | 941 ms | 794 ms | 1,55 |
| `sort --parallel=4`, Linux | 1 259 ms | 812 ms | 675 ms | 1,87 |

El `sort` escribe lo mismo en todos los casos, en Hélix y en Linux: `a74b0b7f…a731b`. En Hélix,
`calc 4` en las cuatro CPUs tarda un tercio menos que en Linux, y en una sola, algo menos también.

**Las esperas por el cerrojo grande** (S6), en el segundo arranque:
- **Con los 4 hilos de `calc` en las 4 CPUs**: entre 7 y 11 esperas por CPU, de 1,2 a 2 millones de
  ciclos en total cada una.
- **Durante la prueba de N4** (sus casos y lo demás de esa prueba):
  - CPU 0: 9 729 esperas, 1 378 millones de ciclos.
  - CPU 1: 9 618 esperas, 254 millones.
  - CPU 2: 84 esperas, 748 millones.
  - CPU 3: 3 esperas, 0,7 millones.
- **La CPU 0 durante N4, en los otros arranques**: 11 280 esperas y 12 093 millones de ciclos en el
  primero, 11 150 y 4 619 millones en el tercero, 11 061 y 4 289 millones en el cuarto. Varía mucho
  entre arranques, y no se ha mirado de dónde sale.
- **Con `-smp 1`**: ninguna espera. La CPU de arranque es la única y el cerrojo no se toma.

**Dónde quedan los criterios** tras la fase 3, por los arranques de desarrollo (no es la pasada):
- **S1, S2, S3 y S4** pasan en todos los arranques con `-smp 4` que llegaron hasta ellos. S1 pasa
  también con `-smp 1`.
- **S5 no se cumple**: M11.1 falla en todos, entre 458 153 y 499 331 ciclos, y M12.3 por él. Lo demás
  de N1 a N11 y de las mejoras 6 a 12 pasa. N15 (`kernel/n15.sh`) y los tres arranques normales de
  la pasada no se han corrido.
- **S6**: las cifras están, en líneas de desarrollo. Las que cuentan saldrán de la pasada medida.
  La espera de N4 se mide en toda su prueba, no solo en sus casos.

## Mejora 14 · el núcleo en un PC de verdad: este (fijada el 2026-11-10, antes de escribir el código)

Hasta hoy el núcleo solo ha corrido en QEMU, y está hecho para eso:
- **Solo conoce dispositivos virtio** (el disco, la entrada y la red) y la pantalla que deja UEFI. Un
  PC no tiene ninguno virtio.
- **El tiempo da por hecho QEMU**: el temporizador del APIC se programa con una cuenta fija, porque
  QEMU cuenta a 1 GHz. Un PC cuenta a la velocidad de su propio reloj, y cada tick duraría otra cosa.
- **Todo lo que dice va por el puerto serie**, y en el PC no hay nadie al otro lado. La pantalla solo
  enseña una barra por prueba, verde o roja.
- **El disco del sistema es un dispositivo virtio** que QEMU sirve desde un fichero.

**El PC** es el de Marcos, que lo eligió el 2026-11-06:
- Placa Gigabyte Z390 GAMING X, Intel Core i7-8700 (6 núcleos, 12 hilos), 32 GiB.
- Un NVMe WD_BLACK SN770 de 1 TB, y una controladora SATA AHCI de Intel con tres discos.
- Red Intel I219-V y USB 3.1 de Intel (xHCI).
- Una GeForce GTX 1070, de la que solo se usa la pantalla que deja UEFI.
- Secure Boot, apagado.

Es también el ordenador de desarrollo: mientras Hélix corre en él, Windows no. Cada prueba en el PC
la arranca Marcos, desde el pendrive, y al acabar el PC vuelve solo a Windows.

Se hace como mejora, no como hito, para no volver a correr los números de N16 y N17.

**Diseño**:
- **Un pendrive** con tres particiones:
  - La de arranque (FAT): el cargador y los ficheros de arranque, los mismos que en QEMU.
  - El disco helixfs, el mismo que en QEMU, byte a byte.
  - Una pequeña donde Hélix escribe lo que ha pasado.
- **Un driver por dispositivo**. Cada uno es una tarea del anillo 3 con solo su dispositivo, como
  `virtio-blk` y `virtio-net`, y sondea, sin interrupciones, como ellos:
  - `xhci`: la controladora USB, y por ella el pendrive (almacenamiento masivo USB: Bulk-Only y
    SCSI) y el teclado (HID, con el protocolo de arranque).
  - `nvme` y `ahci`: los discos internos, **solo para leer**. El código de esos drivers no tiene
    ningún comando de escritura.
  - `e1000e`: la red, el I219-V, debajo de la pila de N15, en el sitio de `virtio-net`.
- **El tiempo**: el núcleo mide al arrancar a qué velocidad cuentan el temporizador del APIC y el
  TSC, contra el PIT, y no da nada por hecho.
- **Lo que pasa, a la vista y guardado**:
  - La pantalla enseña cada prueba en una línea de texto, con una letra de 8×16 hecha en el
    repositorio.
  - Todo lo que hoy va al puerto serie se escribe también en la tercera partición del pendrive.
  - De vuelta en Windows, `kernel/real.sh` lo lee y lo juzga, como `kernel/run.sh` juzga los
    arranques de QEMU.
- **Al acabar, el núcleo reinicia el PC** con el registro de reinicio de la FADT.
- **El pendrive lo prepara `kernel/real.sh`**:
  - Lo escribe solo si Windows dice que es un disco USB.
  - Antes, enseña su modelo y su tamaño, y Marcos lo confirma.
- **Cada driver se escribe y se prueba antes en QEMU**, con el modelo que QEMU emula del mismo
  hardware: `qemu-xhci` con `usb-storage` y `usb-kbd`, `nvme`, `ich9-ahci` y `e1000e`. El I219-V no
  es el 82574L que emula QEMU, aunque los dos son de la familia e1000e; lo que cambie entre ellos, se
  dice.
- **La vara de medir es Linux**: Hélix Live, con su Linux de Ubuntu (6.8), en el mismo PC y el mismo
  día.

En este PC, desde el pendrive, y en QEMU donde se dice. En el PC, P1 a P6 y la parte de Hélix de P8
salen de un solo arranque. Si algo falla, se arregla y se repite el arranque entero, y el fallo se
apunta como pasó.

| # | Criterio |
|---|---|
| P1 | **Arranca en este PC.** El cargador y el núcleo arrancan en el Z390, y encuentran:<br>- la memoria que dice UEFI;<br>- las 12 CPUs de la MADT (mejora 13, S1);<br>- el tiempo medido: un minuto del núcleo es un minuto del reloj del PC (el RTC), con 1 s de margen.<br>N1 a N3 pasan, y cada prueba sale en una línea de la pantalla. Al acabar, el PC se reinicia solo |
| P2 | **Lo que pasa, guardado.** `xhci` encuentra el pendrive y escribe en la tercera partición todo lo que dijo el núcleo. De vuelta en Windows, `kernel/real.sh` lo lee: son las mismas líneas que salieron en la pantalla. Una prueba le pide al driver escribir fuera de esa partición, y el driver se niega |
| P3 | **El disco del sistema, desde el pendrive.** El disco helixfs de la segunda partición se sirve por `xhci` y `fs`, y N5, N6 y N11 pasan con él: cada fichero con el SHA-256 del manifiesto, y el disco con su sello |
| P4 | **El teclado.** Un teclado USB, por `xhci`. Cuando la pantalla lo pide, Marcos escribe una frase fija, y un programa de Linux la recibe tal cual por `/dev/input`, como en N12 |
| P5 | **Los discos internos, solo leídos.** `nvme` y `ahci` leen el primer MiB de cada disco interno. Linux (Hélix Live) lee lo mismo antes y después del arranque de Hélix: los tres SHA-256 de cada disco son iguales. Y en el código de los dos drivers no hay ningún comando de escritura (`check.sh` lo comprueba) |
| P6 | **La red.** `e1000e` va debajo de la pila de N15:<br>- pide su dirección por DHCP al router de casa;<br>- hace `ping` al router;<br>- `wget` baja por HTTP, de archive.ubuntu.com, el paquete de BusyBox de N4.1, con el SHA-256 que fija `kernel/run.sh` |
| P7 | **Lo de QEMU, igual.** Cada driver se prueba también en QEMU, con su modelo, y P2 a P6 pasan ahí en los 3 arranques normales. En QEMU, los discos se comparan con lo que calcula el ordenador de desarrollo, y la red usa los servidores de N15 en vez del router. N1 a N11, las mejoras 6 a 12 y N15 pasan como antes |
| P8 | **Medido**, en este PC, en Hélix y en Linux:<br>- lo que tarda en arrancar, hasta la primera prueba;<br>- cuántos MiB/s lee del pendrive, del NVMe y de un disco SATA;<br>- lo que tarda la descarga de P6 |

**Lo que la mejora 14 no cubre, y se dice**:
- **La GTX 1070**: ningún driver de NVIDIA. Solo la pantalla de UEFI, sin aceleración y con una sola
  resolución.
- **Escribir en los discos internos**: en esta mejora, nunca.
- **El ratón, el sonido, el Wi-Fi y el Bluetooth**: no hay driver.
- **Las interrupciones**: los drivers sondean, como hoy. Lo que eso cuesta, se mide en P8.
- **Otros PCs**: solo este. Otro PC puede necesitar otros drivers.
- **Hélix Live** no cambia: su Linux ya tiene todos estos drivers.

**Al escribir el código: lo que ya había en `main` (2026-11-10).** Los criterios se fijaron sin
mirar `main`. Allí, desde el 7 y el 8 de noviembre, ya había drivers que la mejora 14 iba a escribir
([`ampliacion.md`](ampliacion.md)):
- D1, `nvme`; D2, `e1000`, que ya conoce el 82574L; D5, `xhci`, para teclados y ratones; D6, `ahci`;
- D7, el teclado PS/2; E1, apagar y reiniciar por ACPI.

El código que se había empezado los repetía, y no se llegó a guardar. Marcos decidió el mismo día
usar los de `main`. Los criterios no se mueven; el diseño cambia así:
- **`xhci` es el de D5**, una tarea por controladora, y se le añade el pendrive: almacenamiento
  masivo (Bulk-Only y SCSI) y su GPT. Tiene que ser el mismo driver: en el PC, el teclado y el
  pendrive van por la misma controladora. El teclado va por el HID de D5, con el protocolo de
  informes, como en Linux, y no por el de arranque. P4 pide lo mismo.
- **Los discos internos no los leen `nvme` ni `ahci`.** Los de D1 y D6 escriben, y P5 pide que en el
  código no haya ninguna orden de escritura. Los leen otros dos drivers, `nvme-read` y `ahci-read`,
  que solo leen, y `check.sh` lo comprueba en ellos.
- **`e1000e` es el `e1000` de D2**, y se le añade el I219-V.
- **El reinicio** al acabar es el de E1.
- **La letra**: la consola de P1 ([`ampliacion.md`](ampliacion.md)) ya tiene una, de 5×7 puntos
  (`font.txt`). Las líneas de las pruebas van con la de 8×16 (`font.rs`), como dice el diseño.
- **En el PC, el disco del sistema es el pendrive.** Hoy, sin `virtio-blk`, el núcleo toma como disco
  del sistema el NVMe o el SATA (D1 y D6). En el PC son los discos de Windows: allí el disco del
  sistema es la segunda partición del pendrive, y a los discos internos solo llegan `nvme-read` y
  `ahci-read`.

**Cómo se hace, lo que los criterios dejaban abierto** (2026-11-10, antes de probarlo):
- **El disco del sistema desde el pendrive**: un fichero de arranque, `stick.boot`, se lo dice al
  núcleo. Entonces el núcleo arranca `xhci` una sola vez por la controladora, con lo de los dos:
  - el canal de su teclado (lo que `input.rs` daba a D5);
  - los tres canales de un driver de disco.
  `xhci` sirve la segunda partición a `fs` como `virtio-blk` sirve su disco, de solo lectura,
  porque está sellado. Con `stick.boot`, ningún disco de dentro del PC es nunca el del sistema.
- **La tercera partición es FAT**, para que Windows la monte y `kernel/real.sh` lea un fichero sin
  ser administrador. Lleva un solo fichero, `RESULTS.LOG` (`kernel/results-image.sh`), hecho de
  una vez cuando la FAT está vacía, así que sus bloques van seguidos. Su primer bloque empieza por
  «HELIX-RESULTS 1 CAPACIDAD»: así lo encuentra `xhci`, sin leer la FAT.
- **El registro**: el núcleo le presta a `xhci` sus páginas, de solo lectura. La primera dice
  cuántos bytes hay y si ya es el final.
  - `xhci` lo escribe en el fichero mientras crece, como mucho cada medio segundo.
  - Al final, el núcleo dice el veredicto, pide que se guarde todo y espera a que `xhci` diga que
    está guardado. Después, QEMU acaba; en el PC, que no tiene `isa-debug-exit`, se reinicia (E1).
  - Lo que dice el núcleo después de guardar no empieza por `HELIX-`, así que la pantalla se queda
    con lo guardado.
- **«El driver se niega»** (P2): `xhci` solo escribe en los bloques del fichero (`write_blocks`).
  - El núcleo le pide escribir en el MBR protector, en la cabecera de la GPT, en el primer bloque
    de la partición de arranque y más allá del final del pendrive, y cada vez tiene que oír que no.
  - El host comprueba que el pendrive no ha cambiado fuera del fichero.
- **La frase de P4** es «hola desde helix»: solo letras y espacios, que están en el mismo sitio en
  un teclado español y en uno inglés. Lee la frase `linux-check frase`, por `/dev/input` (el de
  D5). En QEMU la teclea `kernel/m14.py` por QMP, en el teclado USB.

**Los primeros arranques de desarrollo en QEMU** (2026-11-10, `ONLY=M14 RUNS=0 bash kernel/run.sh`;
no cuentan, y el PC corría a la vez otras pruebas):
- **El tiempo**: contra el PIT, el temporizador del APIC cuenta a unos 1 000 300 000 por segundo (QEMU
  usa 1 GHz) y el TSC a 3,19 GHz. Un minuto del núcleo son 60 s del RTC.
- **P5**: `nvme-read` lee los dos NVMe, uno con bloques de 512 bytes y otro de 4096, y `ahci-read`
  los tres SATA. El host encuentra los SHA-256 del primer MiB de sus 4 imágenes, y ninguna
  cambió.
- **P3**: desde el pendrive, por `xhci`, pasan las 16 pruebas de N5, N6 y N11, también la de N5.5,
  que para el driver a mitad de una lectura y lo arranca otra vez.
- **P2**: `xhci` dijo que no a las 4 escrituras de fuera, y el pendrive no cambió fuera del
  fichero. El fichero tenía lo que había dicho el núcleo, hasta su veredicto: 72 820 bytes y 365
  líneas `HELIX-`, igual que el puerto serie. Leído por la FAT, el fichero es esos mismos bloques.
- **P4**: `linux-check` recibió «hola desde helix».
- **Lo que fallaba en el arranque desde el pendrive**, ninguna de P2 a P5:
  - **M11.1**, que también falla en `main` sin el pendrive (473 675 ciclos el 2026-11-08), en uno
    de los arranques.
  - **M9.5 (c)**, que vio un fichero abierto de más en `fs`. Es la fuga que la mejora 13 arregla
    en su rama (`11b5a23`); el orden en que llegan las cosas la destapa, y por USB llega más
    lento.
- Una prueba rota se arregló por el camino. `input-send-event` de QMP con `device` nombra una
  pantalla, no un teclado, y QEMU abortaba. Ahora va sin `device`, como `d5.py`.

**La arrancada del PC** (escrita el 2026-11-10, antes de probarla en el PC):
- **El pendrive lo hace `kernel/real-stick.sh`**, el mismo para el PC y para QEMU:
  - la ESP de verdad (`out/esp` en FAT, con el cargador);
  - los ficheros de arranque `stick.boot` y `real.boot`;
  - el disco y la partición de resultados.
- **`real.boot` hace en una sola arrancada lo que piden P1 a P6**, y nada más: N1 a N3, N5, N6 y
  N11 sobre el pendrive, los discos internos (M14.5), las escrituras rechazadas (M14.2), la red
  (M14.6) y, al final, el teclado (M14.4), que espera a una persona. Luego guarda el registro y
  reinicia.
  - Después de N3 apaga el motor del sistema inmune para las tareas de Hélix, como hace N4 al
    empezar en una arrancada normal. En la primera prueba no lo hacía, y el motor aisló a `xhci`
    por no parecerse al único servicio que había aprendido. El disco no llegó a servirse.
  - Un vigilante la acaba si a los 30 minutos no ha terminado: dice FAIL, guarda el registro si
    el pendrive aún responde y reinicia. En el PC, una arrancada colgada no guardaría nada y
    dejaría el PC encendido.
- **En QEMU, la tercera arrancada de `kernel/m14.sh` arranca solo desde ese pendrive**: es lo que
  hará el PC, con los mismos discos internos, la e1000e de q35 y la red de QEMU.
- **La red (P6)**: el disco sellado es el mismo en todas partes, así que no puede traer el DNS de
  la red de casa. La prueba pregunta el nombre al DNS que da DHCP (`nslookup`) y `wget` baja de
  esa dirección con el nombre en la cabecera `Host`. En QEMU, el paquete se sirve desde el
  contenedor (10.0.2.2:8000), por su dirección.
- **El I219-V** va en el `e1000` de D2 (`e1000/pch.rs`). Lo que cambia frente al 82574L, como en el
  `e1000e` de Linux:
  - el PHY sale del modo de muy bajo consumo (ULP), en el que Windows puede haberlo dejado;
  - se resetea solo el MAC, con la bandera de software;
  - la MAC se toma de RAR0, porque no hay EERD.

  Solo se puede probar en el PC. Dice en el registro lo que encuentra en cada paso.
- **`kernel/real.sh stick`** escribe el pendrive (`kernel/real-write.ps1`):
  - solo en un disco que Windows dice que es USB;
  - después de enseñar su modelo y su tamaño, y de que Marcos teclee otra vez su número;
  - con permiso de administrador.

  Comprueba otra vez el disco antes de escribir, pone la copia de la GPT al final del pendrive y
  lo lee todo para comparar.
- **`kernel/real.sh judge`** lee el fichero de resultados desde Windows, lo guarda en
  `kernel/out/real/` y dice qué encontró cada criterio.
- **Lo que falta para la primera arrancada que cuente en el PC**:
  - las 12 CPUs de P1 (mejora 13);
  - Hélix Live antes y después, para P5;
  - las medidas de P8 en Linux.
