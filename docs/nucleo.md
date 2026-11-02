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
| N2 | Tareas de usuario aisladas y llamadas al sistema; el núcleo, protegido contra sí mismo | **cumplido** (2026-11-02) |
| N3 | Mensajes con capacidades entre tareas, y el sistema inmune dentro del núcleo | **cumplido** (2026-11-02) |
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
- La coma flotante del motor, emulada.
