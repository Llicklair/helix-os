# Ampliar el sistema: drivers, servicios, API y MCP (desde el 2026-11-07)

El 2026-11-07 Marcos pidió dejar las tandas medidas para después y **construir**: drivers,
servicios, una API y un servidor MCP. Las tandas de `bash kernel/run.sh` tardan horas, y cada
hito esperaba la suya antes de pasar al siguiente.

Así se trabaja desde entonces:
- Cada pieza dice aquí, antes de construirla, **qué tiene que hacer y cómo se probará**. Lo que
  se escribe antes de construir no se mueve después, como hasta ahora.
- Se construye con `bash check.sh` en verde y, cuando hace falta para saber que algo funciona, un
  arranque corto de desarrollo. Un arranque de desarrollo **no cuenta**: ninguna pieza se da por
  cumplida hasta su tanda.
- Las tandas se pasan juntas, más adelante, cuando Marcos lo pida y con el PC libre.

Cada pieza tiene su estado: **por construir**, **construida** (compila y, si se dice, arrancó en
desarrollo) o **cumplida** (pasó su tanda).

## El orden

| Pieza | Qué es | Estado |
|---|---|---|
| D1 | Driver NVMe: el disco de los PCs de hoy | construida |
| D2 | Driver e1000: la tarjeta de red de Intel, la que QEMU pone por defecto | construida |
| S1 | `helix-launch` como gestor del sistema, con `helix-launchctl` | construida |
| A1 | `/proc/helix`: lo que sabe el núcleo, para leerlo | construida |
| A2 | `helix-api`: la API local del sistema, en HTTP y JSON | construida |
| M1 | `helix-mcp`: un servidor MCP, para que un agente de IA vea y proponga | construida |
| D3 | Interrupciones para los drivers (MSI-X), en lugar de sondear | construida, sin probar en una máquina (2026-12-11) |
| D4 | Sonido: `virtio-snd` y un servidor de sonido | construida |
| D5 | USB (xHCI): teclado y ratón de verdad | construida |
| P1 | El canal de la persona: aprobar lo que propone un agente (R3) | construida |

La mejora 13 (varias CPUs, en la rama `m13`) cambia el APIC, las interrupciones y el planificador.
Por eso D3 va después, y las demás piezas no tocan esas partes.

## D1 · NVMe

Hoy el único disco que conoce Hélix es `virtio-blk`, el de las máquinas virtuales. Los PCs de hoy
llevan discos NVMe.

**Diseño**:
- `nvme`, un driver del anillo 3 con solo su dispositivo, como `virtio-blk` (N5). Habla con `fs`
  el mismo protocolo (`block-protocol.rs`): `fs` no sabe qué disco tiene debajo.
- Por la especificación NVMe 1.4: la cola de administración, *Identify* del controlador y del
  espacio de nombres 1, y una cola de E/S. Lee, escribe y vacía la caché del disco (*Flush*), con
  sectores de 512 o de 4096 bytes.
- Sondea, como los demás drivers, hasta D3.
- El núcleo busca primero `virtio-blk`, y si no está, un controlador NVMe (clase 01, subclase 08,
  interfaz 02).

**Cómo se probará**:
- El disco de N5 a N11, en un NVMe de QEMU en lugar de `virtio-blk`: `fs` lo monta, el sello cuadra,
  `VERIFY` da todos los ficheros por buenos, y los casos de N5 a N9 dan lo mismo que con
  `virtio-blk`.
- El disco escribible de la mejora 7, en un NVMe: escribir, `fsync`, y lo escrito está tras
  arrancar otra vez.
- El driver, como `virtio-blk` en N5.1: si lee fuera de sus registros, se para; si se para a mitad
  de una lectura, el núcleo lo arranca otra vez y la lectura acaba bien.
- Medido frente a `virtio-blk` y frente a Linux con el mismo NVMe: leer el disco entero.

**Construida (2026-11-07)**: `helix-user/src/bin/nvme.rs`, y el núcleo la arranca si no hay
`virtio-blk` (`storage::find_device`, por la clase PCI). En un arranque de desarrollo
(`DISK=nvme ONLY=M10 RUNS=1 bash kernel/run.sh`), con el disco sellado en un NVMe de QEMU, `fs` lo
montó, el sello cuadró y la mejora 10 pasó entera, leyendo y escribiendo por él. No cuenta: falta
su tanda.

## D2 · e1000

**Diseño**:
- `e1000`, un driver del anillo 3, para la tarjeta Intel 82540EM (la de QEMU por defecto) y sus
  hermanas de la misma familia. Habla con `net` el mismo protocolo que `virtio-net`
  (`net-protocol.rs`): la pila no sabe qué tarjeta tiene.
- Sus anillos de recibir y enviar, en memoria DMA. Sondea hasta D3.
- El núcleo busca primero `virtio-net`, y si no está, una e1000.

**Cómo se probará**: los criterios de N15 que no son del driver (R2 a R5), con `-device e1000` en
lugar de `virtio-net`, y lo de R1 para el driver nuevo.

**Construida (2026-11-07)**: `helix-user/src/bin/e1000.rs`, para la 82540EM, la 82545EM y la 82574L,
con los descriptores de siempre. El núcleo la arranca si no hay `virtio-net` (`net::find_device`).
En un arranque de desarrollo de N15 con `NIC=e1000` (`NIC=e1000 ONLY=N15 RUNS=0 bash kernel/run.sh`),
en Hélix pasaron N15.1 (el driver que lee fuera de sus registros, parado; parado a mitad de una
descarga, arrancado otra vez), N15.3 y N15.6, y desde fuera R2, R4 y R5. `wget` bajó los 64 MiB a
25,9 MiB/s, y `urllib` a 12,7. R3 y R8 fallaron por el lado de Linux, que no cargó el driver de la
e1000 en ese arranque: no hubo con qué comparar. No cuenta: falta su tanda, con Linux.

## S1 · El gestor del sistema

Hoy `helix-launch` (mejora 9) lo lanza la prueba de arranque.

**Diseño** (cambiado el 2026-11-07, antes de construirlo: lo de abajo, tachado en lo que cambió):
- El núcleo lo arranca cuando el disco está listo, como el primer proceso de Linux del sistema,
  **en un arranque de sistema** (el fichero de arranque `system`), no en los de prueba: estos
  cuentan las tareas de Linux que quedan, y un gestor en marcha las cambiaría. Si termina, el núcleo
  lo arranca otra vez. Los servicios propios del núcleo (el driver del disco y `fs`) siguen siendo
  del núcleo.
- Lee `/etc/helix/services` y, además, cada fichero de `/etc/helix/services.d/`. Los servicios del
  sistema (A2 y M1) van ahí, y el fichero de la mejora 9 no cambia.
- `helix-launchctl`, para pedirle cosas: `list` (cada servicio, cómo está, su proceso y cuántas
  veces arrancó), `start NOMBRE`, `stop NOMBRE` y `status NOMBRE`. Habla con el gestor por un
  socket de control, ~~`/run/helix/launch.sock`~~ **`/tmp/helix/launch.sock`**.
- Lo que digan los servicios por su salida estándar y su error va a ~~`/var/log/helix/NOMBRE.log`~~
  **`/tmp/helix/log/NOMBRE.log`**.
- Un servicio bajo demanda puede escuchar también en TCP, solo en 127.0.0.1 (`on-demand
  tcp:127.0.0.1:PUERTO`), con el mismo contrato de systemd.

Por qué `/tmp/helix`: en el sistema sellado (N11) solo se escribe en sus sitios de datos (`/tmp`,
`/w` y `/wine`). `/run` y `/var` no lo son, y hacerlos sitios de datos cambiaría lo que N11 fijó.

**Cómo se probará**: en un arranque de sistema, sin que la prueba lance nada, `helix-launchctl list`
da los servicios del disco; `stop` para uno y `start` lo vuelve a arrancar; y su registro tiene lo
que escribió.

**Construida (2026-11-07)**: `kernel/helix-launch` (el gestor, y `src/bin/helix-launchctl.rs`), el
arranque del sistema en el núcleo (`helix-kernel/src/system.rs`, con su guardián) y la prueba
`tests_sys.rs` (`ONLY=SYS RUNS=1 bash kernel/run.sh`). En el primer arranque de desarrollo pasaron
las cuatro comprobaciones: el núcleo arrancó el gestor y `list` dio los cinco servicios del disco;
`start saludo` lo arrancó y su registro tenía su línea; `stop latido` lo paró sin que volviera
(código 143, `SIGTERM`) y `start latido` lo devolvió; y, muerto el gestor con `SIGKILL`, el núcleo lo
arrancó otra vez y contestó. No cuenta: falta su tanda.

## A1 · `/proc/helix`

**Diseño**: ficheros de texto, de solo lectura, que da la personalidad como `/proc/self`, una línea
por cosa y campos separados por espacios (fáciles de leer para un programa y para una persona):
- `tasks`: cada tarea, su número, su nombre, su personalidad y su estado;
- `law`: las reglas de la ley, y cuántos actos ha bloqueado;
- `immune`: lo que hace el sistema inmune (parado, aprendiendo o vigilando), y lo que ha decidido;
- `profiles`: los perfiles de la mejora 10, y cuántos actos han negado;
- `seal`: el sello y lo que se ha comprobado (N11);
- `disk` y `net`: el disco y la red.

**Cómo se probará**: cada fichero se lee con el `cat` de BusyBox y dice lo mismo que el núcleo por el
puerto serie.

Se añadió también `system`: la versión, lo que lleva en marcha, la memoria, las tareas y el gestor de
servicios.

**Construida (2026-11-07)**: en `helix-kernel/src/procfs.rs` (`helix_file`). En el arranque de
desarrollo del sistema (SYS.5), `ls /proc/helix` dio sus 8 ficheros, y cada uno lo que el núcleo
sabía: el gestor y su proceso, la tarea `helix-launch`, el driver del disco, el sello, el perfil de
`caja`, la ley, el sistema inmune parado y la red apagada. No cuenta: falta su tanda.

## A2 · `helix-api`

**Diseño**:
- Un servicio de `helix-launch`, bajo demanda, en Rust (biblioteca estándar, nada de fuera), sobre
  la personalidad Linux.
- HTTP/1.1 y JSON, solo en un socket local (~~`/run/helix/api.sock`~~ **`/tmp/helix/api.sock`**,
  por lo mismo que S1) y en 127.0.0.1:7070. **Nunca en otra dirección**, y no sale a ninguna parte
  (R9).
- Lee: `GET /v1/system`, `/v1/tasks`, `/v1/services`, `/v1/law`, `/v1/immune`, `/v1/profiles`,
  `/v1/seal`, `/v1/disk`, `/v1/net`, `/v1/logs/NOMBRE`.
- Cambia, solo los servicios: `POST /v1/services/NOMBRE/start` y `.../stop`, por `helix-launchctl`.
- Lo que relajaría la seguridad (la ley, el sistema inmune, los perfiles) **no se cambia por la
  API**: se propone (`POST /v1/proposals`) y lo aprueba la persona. Es R3: relajar exige a una
  persona.

**Cómo se probará**: desde Hélix, con el `wget` de BusyBox, cada ruta da su JSON; desde fuera de la
máquina no se llega.

**Construida (2026-11-07)**: `kernel/helix-api` (`src/main.rs`, con `json.rs`, `http.rs` y
`system.rs`, sin nada de fuera), y sus servicios en `kernel/services.d/sistema`. En el arranque de
desarrollo (SYS.6), la primera conexión a 127.0.0.1:7070 la arrancó; `/v1/system`, `/v1/tasks` y
`/v1/services` dieron su JSON, `POST /v1/services/saludo/start` arrancó el servicio, su registro se
leyó por `/v1/logs/saludo`, y una ruta que no hay dio 404. Que desde fuera no se llega aún no se ha
probado: ese arranque no tiene red. No cuenta: falta su tanda.

## M1 · `helix-mcp`

**Diseño**:
- Un servidor MCP (Model Context Protocol: JSON-RPC 2.0), en Rust, ~~sobre `helix-api`~~ **con la
  misma biblioteca que `helix-api`** (cambiado antes de construirlo: así no habla HTTP consigo
  mismo). Por la entrada y la salida estándar (un agente que corre en Hélix) y por HTTP en
  127.0.0.1:7071 (y en `/tmp/helix/mcp.sock`), un mensaje por `POST /mcp`.
- Herramientas que leen: el estado del sistema, las tareas, los servicios, la ley, lo que hace el
  sistema inmune, los perfiles, el sello y los registros.
- Herramientas que actúan: arrancar y parar servicios.
- Herramientas que proponen: cambiar la ley o un perfil, aislar o soltar una tarea. Lo que proponen
  queda pendiente hasta que la persona lo aprueba. **Ningún agente puede relajar nada por sí
  solo.**

**Cómo se probará**: un cliente MCP de prueba hace `initialize`, `tools/list` y una llamada a cada
herramienta, y cada respuesta dice lo mismo que `helix-api`; una propuesta no cambia nada hasta que
se aprueba.

**Construida (2026-11-07)**: `kernel/helix-api/src/bin/helix-mcp.rs`, con 15 herramientas (13 que
leen o actúan sobre servicios, y `propose_change` y `list_proposals`). En el arranque de desarrollo
(SYS.7), por la entrada y la salida estándar: `initialize` (versión 2025-06-18), `tools/list` con
las 15, `list_services`, una propuesta de ley que quedó pendiente sin que la ley cambiara, y una
herramienta que no hay, rechazada; y por HTTP en 127.0.0.1:7071, `system_status`. Aún no se ha
llamado a cada herramienta una por una, ni se ha comparado con `helix-api`. Aprobar una propuesta
todavía no se puede: falta el canal de la persona. No cuenta: falta su tanda.

## D5 · USB (xHCI): teclado y ratón

Hoy el teclado y el ratón de Hélix son los virtio de QEMU (N12). Los PCs llevan USB, y su
controlador, desde hace años, es xHCI.

**Diseño** (fijado el 2026-11-07, antes de construirlo):
- `xhci`, un driver del anillo 3 por cada controlador xHCI (clase 0C, subclase 03, interfaz 30),
  con solo su dispositivo, como los demás. Sondea hasta D3.
- Por la especificación xHCI 1.2: toma el controlador del firmware (*USB Legacy Support*), lo
  resetea, y le da su anillo de órdenes, un anillo de eventos y los *scratchpads* que pida.
- Los puertos raíz: cada dispositivo conectado se resetea, recibe su ranura y su dirección, se
  leen sus descriptores y se configura. Lo que se conecta después se configura al aparecer, y lo
  que se desconecta se olvida.
- HID por el protocolo de informes y su descriptor (un intérprete pequeño de HID 1.11), no por el
  de arranque: así lo hace Linux, y por el mismo camino van teclados, ratones y la tableta de QEMU
  (posiciones absolutas).
- Lo que dicen llega al núcleo como eventos de evdev, como los da Linux (`hid-input` y su núcleo
  de entrada): `MSC_SCAN` antes de cada tecla o botón que cambia, los mismos códigos, la rueda
  también en alta resolución, nada de lo que no cambió, y un `SYN_REPORT` tras cada informe que
  dijo algo. `input.rs` y los programas (`helix-display`) no saben si el teclado es virtio o USB.
- `input.rs`: un driver puede tener varios dispositivos, y dice de cada uno qué es al aparecer (su
  nombre, sus números de USB, qué eventos da) y cuándo se va. `/dev/input/eventN` sigue numerado
  como en N12 (virtio primero), y los USB detrás, según aparecen. Las llamadas de evdev que
  preguntan qué es un dispositivo (`EVIOCGVERSION`, `EVIOCGID`, `EVIOCGNAME`, `EVIOCGBIT`,
  `EVIOCGKEY`, `EVIOCGABS`) contestan para los USB; para los virtio siguen dando `ENOTTY`, como
  en N12. Leer uno que se fue da `ENODEV`.
- Fuera de D5: los concentradores (*hubs*: solo los puertos raíz), el almacenamiento USB, las
  transferencias isócronas, los LED del teclado y la repetición de teclas (la hace el compositor;
  Linux la hace en el núcleo, y la prueba no deja una tecla pulsada el tiempo de verla). A lo sumo
  8 dispositivos, con 3 interfaces HID cada uno.

**Cómo se probará** (`kernel/d5.sh`, como N12):
- En QEMU, `qemu-xhci` con `usb-kbd`, `usb-mouse` y `usb-tablet`. Por QMP, la misma entrada a
  Hélix y a Linux (el 6.8 de Ubuntu, con sus `xhci-pci`, `usbhid` y `hid-generic`): teclas, con
  mayúsculas; el ratón movido, sus botones y su rueda; la tableta a tres sitios y un clic.
- `linux-check teclas`, el mismo programa en los dos, abre los dispositivos USB de `/dev/input` y
  escribe cada evento (el dispositivo por su nombre, y el tipo, el código y el valor, sin la
  hora): las mismas líneas en los dos, en el mismo orden.
- Conectar en marcha: por QMP, un segundo teclado (`device_add`) aparece en los dos y sus teclas
  llegan; quitado (`device_del`), se va en los dos.
- El driver, como los demás (N5.1): si lee fuera de sus registros, se para, y el resto sigue.

**Construida (2026-11-07)**: `kernel/helix-user/src/bin/xhci.rs` (el driver) y `xhci/hid.rs` (el
intérprete de HID), lo que se dicen el driver y el núcleo en `kernel/input-protocol.rs`, y la
prueba: `tests_d5.rs`, `linux-check teclas`, `kernel/d5.sh`, `d5.py` y `d5-init.sh`
(`ONLY=D5 RUNS=0 bash kernel/run.sh`). En el tercer arranque de desarrollo pasaron las cuatro
comprobaciones de Hélix: el driver en el anillo 3, y el que leyó fuera de sus registros, parado; el
teclado, el ratón y la tableta, configurados al arrancar; la entrada llegó, y el segundo teclado
apareció como el dispositivo d y se fue. Las 104 líneas «D5 ...» de Hélix y de Linux fueron las
mismas, en el mismo orden: los nombres y los números de cada dispositivo, cada tecla con su
`MSC_SCAN`, los movimientos, los botones, la rueda en clics y en alta resolución, y el teclado que
se enchufó y se quitó. No cuenta: falta su tanda.

Por el camino, en esos arranques:
- El nombre y la versión de cada dispositivo son los que da `usbhid`: el fabricante y el producto,
  sin el sufijo de su aplicación, y la versión es el `bcdHID` de su descriptor HID.
- Con un solo puerto libre, QEMU enchufa un *hub* suyo, y el teclado que se enchufa en marcha cuelga
  de él (D5 no lleva hubs). La prueba da al controlador ocho puertos de cada clase.
- Lo que escribe `linux-check teclas` lo pasa el núcleo al puerto serie leyendo su fichero; recortar
  el final de lo leído dejaba la última línea esperando a la siguiente, y el host no veía «D5 ready».

## D3 · Interrupciones para los drivers (construida el 2026-12-11, antes de fijar su prueba)

Hasta D3 cada driver sondeaba. Mientras esperaba a su dispositivo, cedía su turno (`yield_now`) y
volvía a mirar en cuanto le tocaba. Con la mejora 13 ya dentro, D3 da a los drivers las
interrupciones de sus dispositivos (MSI-X, o MSI). Como W1, N20 y N21, se construyó antes de fijar
su prueba, y nada se ha probado aún en una máquina.

**Diseño**:
- **Un vector por dispositivo**: el dispositivo `n` de la lista de PCI tiene el `0x50 + n`, hasta
  el `0x7f` (48 dispositivos; los demás sondean como antes). Van dirigidos a la CPU de arranque.
  Sus entradas en la IDT van en `.text`, no en `.text.hot.0`: las llamadas al sistema no se mueven
  de su página.
- **El núcleo enciende las interrupciones** (`IRQ_ENABLE`, `irq.rs` y `pci.rs`), porque solo él
  escribe el espacio de configuración:
  - el MSI-X del dispositivo, con cada entrada de su tabla enmascarada; si no tiene, su MSI,
    escrito entero;
  - y apaga la línea de interrupción vieja (INTx).
- **Con MSI-X, la entrada de la tabla la escribe el driver**, en la BAR que ya mapea. El núcleo le da
  la dirección y el dato del mensaje. Un driver ya puede escribir por DMA donde quiera (no hay
  IOMMU), así que esto no le da nada nuevo, y el núcleo no tiene que mapear BARs por encima de
  4 GiB en su mitad.
- **Una interrupción** (`irq::fired`) marca su dispositivo y despierta a su driver si espera.
- **El driver espera con `IRQ_WAIT` y un plazo de un tic**:
  - si la interrupción no llega (un dispositivo sin ellas, o una mal puesta), mira cada tic: no se
    queda colgado;
  - si el dispositivo no tiene interrupciones, sigue con `yield_now`, como antes.

  Así nada depende de que lleguen: solo ahorran el sondeo.
- **Los drivers que las usan**. Todos escriben su entrada 0 con el mismo código
  (`Interrupts::with_entry_zero`, `helix-user/src/irq.rs`), que mapea la BAR de la tabla donde los
  drivers mapean sus BARs y nunca hace fallar al driver.
  - `virtio-blk`: la cola 0 en la entrada 0. El anillo deja de decir «sin interrupciones»
    (`VIRTQ_AVAIL_F_NO_INTERRUPT`) solo si el dispositivo aceptó el vector.
  - `virtio-net`: la cola de recibir. Lo enviado sigue sondeado.
  - `virtio-snd`: la cola de enviar, así que un periodo tocado despierta al driver. Las peticiones
    de control siguen sondeadas.
  - `nvme`: la cola de completar de administración, que siempre usa el vector 0, y la de E/S,
    creada con `IEN` solo si el mensaje está en su sitio.
  - `xhci`: el interruptor 0 (`IMAN.IE`) y el controlador (`USBCMD.INTE`). Antes de esperar borra
    `IMAN.IP` y `USBSTS.EINT`, que si no impiden la siguiente interrupción. Espera tanto en su
    bucle como en `wait_event`, y en el almacenamiento USB de D8.
  - `ahci`: el puerto que sirve (`PxIE`) y el controlador (`GHC.IE`), una vez elegido el puerto.
    Antes de cada orden borra `PxIS` e `IS`.
  - Siguen sondeando:
    - `e1000`: la de QEMU no tiene MSI;
    - `hda`: su control de interrupciones toca sus propias corrientes y el CORB/RIRB;
    - los de solo leer de la mejora 14 (`nvme-read`, `ahci-read`);
    - los drivers de Linux y de Windows (`linuxkpi`, `ndiskpi`).
- **Al terminar un driver**, el núcleo dice cuántas interrupciones tuvo su dispositivo
  (`HELIX-KERNEL: irq: ... had N interrupts`). Ninguna quiere decir que sondeó.

**Cómo se probará** (la propuesta):
- Los arranques de siempre (N5, N15) pasan igual. En el puerto serie, los dos drivers dicen que
  tienen interrupciones, y sus dispositivos tuvieron alguna.
- La CPU de un arranque con el disco y la red quietos: menos que con sondeo.
- Un dispositivo cuya interrupción se pierde a propósito (la entrada sin escribir): el driver sigue
  funcionando, a un tic por mirada.

**Lo que D3 no cubre**: el resto de drivers; repartir las interrupciones entre las CPUs (van todas
a la de arranque); y varios vectores por dispositivo.

## D4 · Sonido: `virtio-snd` y un servidor de sonido

Hoy Hélix no suena. QEMU tiene `virtio-sound` desde la versión 8.2, y Linux lo lleva desde el 5.13
(`virtio_snd`).

**Diseño** (fijado el 2026-11-08, antes de construirlo):
- `virtio-snd`, un driver del anillo 3 con solo su dispositivo (virtio 1.2, 5.14), como los demás.
  Sondea hasta D3. Lee cuántos *streams* hay, pregunta qué sabe hacer cada uno (`PCM_INFO`) y usa
  el primero de salida. Grabar (los de entrada) queda fuera.
- El búfer del sonido son páginas de DMA del driver que comparte con el núcleo, como `virtio-net` las
  comparte con `net`: una página de control y hasta 64 KiB de muestras. El núcleo copia ahí lo que
  escribe el programa y apunta en la página de control hasta dónde llega. El driver manda al
  dispositivo cada periodo entero en cuanto lo tiene, como el `virtio_snd` de Linux, y le dice al
  núcleo por mensajes cuánto se ha tocado ya.
- Lo que hace el dispositivo lo pide el núcleo con mensajes: fijar los parámetros, preparar (antes,
  soltar lo que quedara si hacía falta), arrancar y parar.
- El núcleo (`sound.rs`) da a la personalidad Linux el dispositivo PCM de ALSA,
  `/dev/snd/pcmC0D0p`, con las llamadas de `asound.h` para reproducir escribiendo (no por `mmap`):
  `PVERSION`, `INFO`, `HW_REFINE`, `HW_PARAMS`, `HW_FREE`, `SW_PARAMS`, `PREPARE`, `START`, `DROP`,
  `DRAIN`, `DELAY`, `HWSYNC` y `WRITEI_FRAMES`. Sigue los estados de ALSA y lo que hace en cada uno:
  - arranca al pasar el umbral de `SW_PARAMS` (por defecto, con la primera muestra);
  - un `write` cuando el dispositivo se quedó sin nada que tocar da `EPIPE`, hasta otro `PREPARE`;
  - `DRAIN` espera a que suene todo, y completa con silencio el último periodo, como Linux 6.8;
  - `DROP` para en el acto.
- Lo que ofrece el dispositivo es lo que pondría el `virtio_snd` de Linux con lo que dice el
  dispositivo: sus formatos, sus frecuencias (de las de ALSA, de 5512 a 192000 Hz), sus canales, de 2
  a 16 periodos y los mismos tamaños de periodo. El búfer de Hélix es de 64 KiB como mucho.
- Se abre de uno en uno, como en Linux: con `O_NONBLOCK`, el segundo que lo abre recibe `EBUSY`, y sin
  él espera a que el primero lo cierre.
- `helix-sound`, el servidor de sonido, en Rust con la biblioteca estándar, sobre la personalidad
  Linux:
  - escucha en `/tmp/helix/sound.sock`. Es un servicio de `helix-launch` bajo demanda
    (`/etc/helix/services.d/sonido`), con el mismo arranque bajo demanda que `helix-api`; también
    se puede arrancar a mano;
  - cada cliente manda una cabecera (frecuencia, canales y bits) y luego sus muestras. El servidor
    acepta 48000 Hz, 16 bits, 1 o 2 canales, y no remuestrea;
  - las mezcla (suma con saturación) en estéreo y las escribe en el dispositivo, que abre cuando
    llega el primer cliente y suelta, tras `DRAIN`, cuando no queda ninguno;
  - a un cliente que se retrasa le falta lo suyo, que suena a silencio, y los demás siguen.
- `helix-play FICHERO.wav` reproduce un WAV (PCM de 16 bits, 48000 Hz, 1 o 2 canales) por el
  servidor, y termina cuando el servidor ha escrito todo lo suyo en el dispositivo.
- Fuera de D4:
  - grabar, el `mmap` del búfer y el control (`/dev/snd/controlC0`, el volumen);
  - `alsa-lib`, y con ella `aplay` y el sonido de Wine, que necesitan todo lo anterior;
  - remuestrear y otros formatos en el servidor;
  - más de un dispositivo de sonido.

**Cómo se probará** (`kernel/d4.sh`, como D5):
- En QEMU, `virtio-sound-pci` con su salida a un fichero WAV (`-audiodev wav` a 48000 Hz, estéreo
  y 16 bits, para que QEMU no remuestree). Primero Hélix, y luego Linux en la misma máquina. Linux
  es el 6.8 de Ubuntu, con `snd-pcm` y `virtio_snd`; éste viene en el paquete
  `linux-modules-extra`, que se baja con su SHA-256 fijado.
- `linux-check sonido`, el mismo programa en los dos, que habla con ALSA directamente, sin
  `alsa-lib`:
  - abre el dispositivo, y una segunda vez con `O_NONBLOCK`, que da `EBUSY`;
  - pregunta qué ofrece (formatos, frecuencias y canales) y la versión del protocolo;
  - fija S16_LE, 48000 Hz, 2 canales, un periodo de 1024 muestras y un búfer de 4096;
  - toca una señal fija de 98304 muestras, unos 2 s (pseudoaleatoria y sin ceros), y espera con
    `DRAIN`;
  - escribe dos periodos, deja que el dispositivo se quede sin nada, escribe otra vez (`EPIPE`) y
    hace `PREPARE`.

  Las líneas «D4 ...» que escribe son las mismas en los dos.
- En el WAV de cada uno está la señal entera, muestra a muestra y seguida: sin huecos ni cambios.
- El servidor, en Hélix: `helix-sound`, y dos `helix-play` con dos señales fijas; el segundo empieza
  con el primero ya sonando. Los dos terminan bien, y en el WAV está, muestra a muestra, el primero
  solo, luego la suma de los dos, y luego el segundo solo.
- El driver, como los demás (N5.1): si lee fuera de sus registros, se para.

**Construida (2026-11-08)**:
- El driver está en `kernel/helix-user/src/bin/virtio-snd.rs`, y lo que se dicen el driver y el
  núcleo, en `kernel/sound-protocol.rs`. El dispositivo de ALSA es `helix-kernel/src/sound.rs`.
- `kernel/helix-sound` tiene el servidor, `helix-play` y `alsa.rs`, que usa también
  `linux-check sonido`; el servicio está en `kernel/services.d/sonido`.
- La prueba es `tests_d4.rs`, `kernel/d4.sh`, `d4.py` y `d4-init.sh`
  (`ONLY=D4 RUNS=0 bash kernel/run.sh`).

En el segundo arranque de desarrollo pasó todo:
- las tres comprobaciones de Hélix: el driver en el anillo 3, y el que leyó fuera de sus
  registros, parado; lo que hizo `linux-check sonido`; y el servidor con dos `helix-play` a la vez,
  que terminaron bien, sin ningún vaciado del dispositivo;
- las 14 líneas «D4 ...» de Hélix y de Linux fueron las mismas. Son la apertura, el `EBUSY` de la
  segunda, la versión 2.0.17, el nombre, lo que ofrece, los parámetros, la señal escrita, `DRAIN`,
  y el `EPIPE` tras quedarse sin nada;
- en el WAV de cada uno está la señal entera, muestra a muestra;
- en el de Hélix, el primer cliente solo, la suma de los dos desde 52224 muestras después, y el
  segundo solo hasta su final, muestra a muestra.

No cuenta: falta su tanda. Arrancar `helix-sound` como servicio bajo demanda no se ha probado: la
prueba lo arranca a mano.

Por el camino, en el primer arranque, una línea fue distinta. Linux ofrecía frecuencias hasta
384000 Hz, y Hélix hasta 192000. El diseño decía «de 5512 a 192000 Hz» porque lo saqué del código
de la 6.8 de kernel.org. Pero el Linux con el que se compara, el 6.8.0-149 de Ubuntu, también usa
la de 384000 del dispositivo. Hélix ofrece ahora lo mismo que ese Linux, que es lo que pedía el
diseño.

## P1 · El canal de la persona

Hoy un agente puede proponer por `helix-api` o `helix-mcp` (A2, M1), pero nadie puede aprobar: lo
propuesto se queda en `/tmp/helix/proposals` para siempre. Es R3, «relajar exige a una persona»,
llevado al sistema: hace falta un camino por el que llegue la persona, y por el que no pueda llegar
ningún programa, tampoco el agente.

**Diseño** (fijado el 2026-11-08, antes de construirlo):
- Las propuestas van al núcleo, por `/dev/helix/proposals`, de la personalidad como `/dev/fb0`:
  - un `write` hace una propuesta: su tipo, su objetivo, por qué y su texto;
  - leer el fichero da todas, con su estado.

  Quién la hace (el proceso y su programa) lo anota el núcleo, no quien escribe. `helix-api` y
  `helix-mcp` proponen y leen por ahí, no por `/tmp/helix/proposals` (cambia A2 y M1).
- Lo que hace cada tipo si la persona lo aprueba:
  - `law`: la ley entera, nueva. Si no se entiende, se rechaza al proponerla;
  - `isolate N`: aísla la tarea N;
  - `release N`: la suelta, deshaciendo las medidas del sistema inmune (`Engine::revert`, con la
    `HumanAuthorization` de R3);
  - `profile` y `other`: se anotan aprobadas o rechazadas, y nada más (los perfiles aún no cambian
    en marcha).
- La persona llega por la consola de la persona, del núcleo. Solo se abre con Ctrl+Alt+H en un
  teclado: el núcleo lo ve en lo que le dan los drivers, antes que ningún programa. Mientras está
  abierta:
  - el núcleo dibuja en la pantalla su recuadro, con su propia letra, y al cerrar devuelve lo que
    tapó;
  - no corre ningún programa de Linux, así que nadie puede taparla ni imitarla;
  - sus teclas no llegan a ningún programa.
- La consola muestra la propuesta pendiente más antigua: quién la hizo, por qué y qué cambiaría.
  De una ley, las reglas que se van y las que llegan; de una tarea, cuál es y cómo está. A aprueba,
  R rechaza, N pasa a la siguiente y Esc cierra. El puerto serie dice lo mismo.
- Ningún programa puede aprobar: no hay llamada para eso, y un programa no puede escribir en
  `/dev/input`.
- R3 en el núcleo: solo `helix-kernel/src/person.rs` crea una `HumanAuthorization`. `check.sh` lo
  busca también en `kernel/`.
- Fuera de P1: una consola de texto para todo, aprobar desde otra máquina, y saber quién es la
  persona (no hay usuarios ni contraseñas: es quien tiene el teclado).

**Cómo se probará** (`kernel/p1.sh`, en Hélix: Linux no tiene nada igual):
- En QEMU, con su teclado virtio, la pantalla y QMP. El arranque pone una ley de dos reglas y deja
  corriendo dos programas que apuntan la hora cada 50 ms: uno será el objetivo y el otro, el
  testigo. Un tercero lee el teclado.
- Un agente, `helix-mcp` por su entrada estándar, propone:
  1. la ley sin una de sus reglas;
  2. aislar el objetivo;
  3. una ley con una regla más.

  Un programa intenta aprobar escribiendo en `/dev/helix/proposals`, y escribir en
  `/dev/input/event0`; las dos cosas se rechazan. Hasta aquí no cambia nada: la ley es la misma y
  el objetivo sigue apuntando.
- Por QMP, la persona pulsa Ctrl+Alt+H, A, A, R y Esc. Después:
  - la ley es la de la propuesta 1, regla a regla;
  - el objetivo está aislado: no apunta nada más;
  - la propuesta 3 está rechazada y no cambió nada;
  - el testigo no apuntó nada mientras la consola estuvo abierta;
  - el lector del teclado no vio ni la H, ni la A, ni la R, ni el Esc.
- El agente propone soltar el objetivo, y la persona lo aprueba (Ctrl+Alt+H, A, Esc). El objetivo
  vuelve a apuntar, y su nivel en el sistema inmune vuelve a ser normal.
- La pantalla, con capturas de QMP: con la consola abierta se ve su recuadro, y al cerrarla queda
  como estaba antes, píxel a píxel.

**Construida (2026-11-08)**:
- Las propuestas y la consola están en `helix-kernel/src/person.rs`, y la letra del núcleo, en
  `helix-kernel/src/font.txt`: 95 letras de 5 por 7 puntos, dibujadas para Hélix.
- La consola se abre desde `input.rs`. La pausa de los programas está en `sched.rs`
  (`sched::PERSON`), y aislar y soltar, en `immune.rs`.
- `/dev/helix/proposals` es de `linux.rs`, y `helix-api` y `helix-mcp` proponen y leen por ahí.
- La prueba es `tests_p1.rs`, `kernel/p1.sh` y `p1.py` (`ONLY=P1 RUNS=0 bash kernel/run.sh`).

En los dos arranques de desarrollo pasó todo:
- las cuatro comprobaciones de Hélix:
  - las tres propuestas del agente quedaron pendientes, y la ley y el objetivo no cambiaron;
  - la aprobación que escribió un programa dio `EINVAL`, y su tecla en `/dev/input/event0`,
    `EBADF`;
  - con la consola abierta unos 5,5 s, el testigo no apuntó nada, y el lector del teclado vio el
    Ctrl pero ni la H, ni la A, ni la R, ni el Esc;
  - la ley pasó a ser la de la propuesta 1, el objetivo quedó aislado y la propuesta 3, rechazada;
  - al aprobar soltarlo, el objetivo volvió a apuntar y su nivel volvió a ser normal;
- la pantalla: la consola cambió 225 792 píxeles, y al cerrarse todos volvieron a ser los de antes.

El arranque del sistema (`ONLY=SYS RUNS=1`) volvió a pasar SYS.1 a SYS.7 con las propuestas en el
núcleo. No cuenta: falta su tanda.

Por el camino: en el primer arranque, la g, la p, la q y la y no bajaban de la línea y se leían
como mayúsculas pequeñas. En `font.txt`, un `+2` las baja dos puntos.

## La segunda tanda: un sistema de verdad (desde el 2026-11-08)

El 2026-11-08 Marcos pidió seguir «hasta que esté a la altura de un sistema operativo real». Lo que
le falta a Hélix para eso, en el orden en que se construye (cada pieza, como las de arriba, con su
diseño y su prueba antes):

| Pieza | Qué es | Estado |
|---|---|---|
| G1 | Grupos de procesos y sesiones, y procesos parados y reanudados | construida |
| Y1 | Pseudoterminales (`/dev/ptmx`) y la disciplina de línea de Linux | construida |
| K1 | `helix-term`: una terminal en la pantalla, y el sistema arranca en ella | construida |
| E1 | Apagar y reiniciar de verdad (ACPI) | construida |
| V1 | Un `/home` que se guarda entre arranques | construida |
| U1 | Usuarios: cuentas, contraseñas, dueños y permisos, e inicio de sesión | construida |
| D6 | AHCI: los discos SATA | construida |
| D7 | El teclado PS/2 (i8042), el de los portátiles | construida |

El orden cambió el 2026-11-08, antes de construirlos: D7 y D6 van antes que V1 y U1. Son drivers
como los de la primera tanda, y V1 y U1 piden antes decidir cómo se monta un segundo disco.

Lo que sigue a esta lista (un instalador, más tarjetas de red, el sonido de Wine) se fija cuando
llegue. Los nombres no son los de N11, cuyos arranques T1 y T2 son otra cosa.

## La tercera tanda (desde el 2026-11-14)

Con la segunda tanda construida, sigue lo que le falta a un sistema que alguien usa a diario. Se
deja lo que ya llevan otras líneas de trabajo: varias CPUs (mejora 13, rama `m13`) y el PC de
Marcos, con sus drivers de NVMe, AHCI, USB y el I219-V (mejora 14, rama `m14`). Tampoco D3, las
interrupciones, hasta que la mejora 13 llegue a `main`.

| Pieza | Qué es | Estado |
|---|---|---|
| A1 | Programas instalados: corre lo que la persona aprueba, sin romper el sello | construida |
| R1 | La red como servicio: el cable, encenderla, y que los programas la vean | construida |
| R2 | El escritorio con la red: su indicador y su panel | pasa a la cuarta tanda |
| L1 | Entrar desde el escritorio: la pantalla de entrada, con los perfiles de U1 | pasa a la cuarta tanda |
| U2 | Cambiar la contraseña, y cuentas nuevas con la aprobación de la persona | pasa a la cuarta tanda |
| I1 | Un instalador: el sistema sellado y el volumen de datos, a un disco vacío | pasa a la cuarta tanda |
| W1 | El sonido de los programas de Windows (Wine, por el servidor de D4) | construida, sin probar en una máquina (2026-12-11) |

El 2026-11-14 Marcos miró Hélix en la vista previa (`ONLY=PREVIEW`): la red no se ve y el cable
no se detecta, y queda mucho por hacer en servicios. R1, R2 y L1 van antes que U2, I1 y W1.

Las piezas que se comparan con Linux usan un arranque común, `kernel/both.sh PIEZA ORDEN`: Hélix
corre la orden en un arranque con el fichero `both.boot`, y Linux (el 6.8 de Ubuntu, con un init
de BusyBox) la misma. Las líneas que empiezan por «PIEZA » tienen que ser las mismas en los dos
(`ONLY=BOTH PIECE=G1 RUN="linux-check grupos" RUNS=0 bash kernel/run.sh`).

## La cuarta tanda: que arranque como un sistema de verdad (desde el 2026-11-14)

El 2026-11-14 Marcos vio que el núcleo propio solo enseña una consola, y lo dijo claro: «buscamos
hacer un sistema operativo y tiene que cargar apropiadamente, no me vale que solo levante una
consola». El escritorio sobre el núcleo propio (N13) sigue parado en el proceso de red de WebKit, y
sin él nada de lo que va encima se ve. Pidió construirlo todo a la vez, con varios agentes en
paralelo, y probarlo al final: arrancar y probar cada pieza por separado lleva demasiado tiempo.

**Cómo se trabaja en esta tanda.** Cambia el procedimiento, no los criterios:
- Cada pieza tiene aquí su diseño y su prueba, fijados antes de construirla, como siempre. El
  diseño detallado lo escribe quien la construye, en su sección, en un commit anterior al código.
- Se construyen a la vez, cada una en su copia (`git worktree`) y en su rama. Mientras tanto solo se
  compila y se prueba lo que corre en el anfitrión: las pruebas de Rust, de Python y Playwright. El
  único arranque en QEMU durante la construcción es el de N13, que hay que ver correr para
  arreglarlo.
- Al final las ramas se juntan en `main` y se corren todas las pruebas. Una pieza está construida
  cuando su prueba pasa, y cumplida solo con su tanda.
- Como en la tercera, se deja lo que llevan otras líneas: varias CPUs (mejora 13), el PC de Marcos
  (mejora 14) y D3. R2, L1, U2 e I1 pasan de la tercera tanda a esta; W1 se queda en la tercera.

| Pieza | Qué es | Estado |
|---|---|---|
| N13 | El escritorio carga sobre el núcleo propio (`docs/nucleo.md`, criterios E1 a E8, sin cambios) | construida (falta su tanda) |
| B1 | Arrancar en el escritorio: el sistema arranca en la pantalla de entrada, y la consola queda detrás | construida (falta su tanda) |
| L1 | Entrar desde el escritorio: la pantalla de entrada con las personas de U1, y la sesión de cada una | construida (falta su tanda) |
| U2 | Cambiar la contraseña, y cuentas nuevas con la aprobación de la persona | construida (falta su tanda) |
| R2 | El escritorio con la red: su indicador y su panel | construida (falta su tanda) |
| S2 | Los ajustes del sistema, de verdad: sonido, fecha y hora, energía, «Acerca de» y el Monitor | construida (falta su tanda) |
| F1 | Archivos y Notas sobre los ficheros de verdad, los de la casa de cada persona | construida (falta su tanda) |
| T1 | Una terminal de verdad en el escritorio: el intérprete de la persona, por un pseudoterminal | construida (falta su tanda) |
| C1 | Ventanas de programas: `helix-display` compone varias, y el escritorio las ve | construida (falta su tanda) |
| I1 | Un instalador: el sistema sellado y el volumen de datos, a un disco vacío, y arrancar de él | construida (falta su tanda) |
| H1 | Sonido en un PC: Intel HD Audio, debajo del servidor de D4 | construida (falta su tanda; falla a veces con el PC cargado) |

## La quinta tanda: los programas de los grandes (desde el 2026-11-21)

El 2026-11-21 Marcos pidió seguir «a por esos 20 millones de líneas de código, para que sea lo más
cercano a un sistema operativo de los grandes». Windows, macOS o Ubuntu no son grandes por su
núcleo: lo son por todo lo que corre encima. Hélix tiene ya su núcleo, sus drivers, su escritorio y
la personalidad de Linux, que corre programas de Ubuntu sin tocarlos. Lo que más lo acerca a los
grandes es que corran encima los programas de verdad, con sus millones de líneas: los de X11, los de
GNOME, los de Windows con ventana, un navegador, las memorias USB e instalar programas. Y que el
escritorio no se coma la CPU, porque sin eso nada de lo demás se puede usar.

**Cómo se trabaja.** Igual que en la cuarta tanda: cada pieza tiene aquí lo que es y su prueba,
fijados antes de construirla, y quien la construye escribe su diseño detallado en su sección, en un
commit anterior al código. Se construyen a la vez, cada una en su copia y su rama; al final se juntan
y se pasan todas las pruebas. Una pieza está construida cuando su prueba pasa, y cumplida solo con su
tanda. Además:
- Los programas de Ubuntu de cada pieza van en su propia lista, `kernel/apps/<pieza>.txt` (el formato
  de `n13-debs.txt`), y el árbol del escritorio los lleva todos.
- Lo de cada pieza en `helix-display` va en su propio módulo (`xwm.rs`, `data.rs`...), con lo mínimo
  en `main.rs`; las llamadas nuevas del núcleo, donde toque en `linux.rs`, con su pieza en el
  comentario.
- La vara de medir sigue siendo Linux 6.8 en la misma máquina emulada, con los mismos programas y la
  misma entrada, cuando la pieza tiene con qué compararse.
- Se deja lo de otras líneas: varias CPUs (mejora 13), el PC de Marcos (mejora 14) y D3.

| Pieza | Qué es | Estado |
|---|---|---|
| Z1 | El escritorio, ligero: que pintarlo no se coma la CPU | construida (falta su tanda) |
| X1 | Programas de X11: Xwayland, y `helix-display` como gestor de ventanas X | construida (falta su tanda) |
| W2 | Programas de Windows con ventana: Wine en el escritorio | construida (falta su tanda) |
| O1 | Aplicaciones de GNOME de verdad: el editor y la calculadora, con su bus y el portapapeles | construida (falta su tanda) |
| J1 | El navegador de Hélix: páginas de verdad, por HTTPS | construida (falta su tanda) |
| D8 | Memorias USB: almacenamiento masivo, FAT32 y exFAT | construida (falta su tanda) |
| A3 | Instalar programas de Ubuntu, con la firma del archivo y la aprobación de la persona | construida (falta su tanda) |

### La pasada final de la cuarta y la quinta tanda (2026-11-21 y 22)

Con las siete piezas de la quinta tanda juntadas en `tanda5` (que lleva la cuarta), se pasaron todas
las pruebas de las dos, una detrás de otra, en una copia del repositorio solo para eso
(`helix-os-t4test`) y sin agentes construyendo al lado. Primero con el código de `426cacc` (de 20:06 a
22:47); lo que falló, otra vez con los arreglos de las pruebas (`addff10`, de 23:01 a 00:54, y
`70cd28d` y `5b9c302` después). No es la tanda de ninguna pieza: es una pasada. Y el PC no estaba en
reposo: Discord, Steam y Epic abiertos, y en la segunda mitad un juego (Risk of Rain 2), con la CPU
del PC en torno al 20 %.

- **Pasaron a la primera, enteras**: N13 (E1, y E2 por primera vez; `docs/nucleo.md`), Z1, X1, O1,
  A3, D8, I1, U2, R2 y S2.
- **Fallaron por sus pruebas, no por Hélix, y pasaron enteras con el arreglo**: N10.1 (el Linux de la
  vara de medir no cabía en 1 GiB con el árbol de Wine de W2), W2 (el Linux sin los programas de X1
  en Inicio), C1.2 (la última foto), J1.3 (una barra de desplazamiento a medio borrar), B1.1 (la
  pantalla de arranque con la barra vacía) y L1.5 (cerrar sesión antes de que el escritorio volviera
  tras desbloquear). Cada arreglo, con su nota en su sección; ningún criterio cambia. W2 y J1
  pasaron otra vez con la espera de la última foto, como C1 (`5b9c302`).
- **H1**: en la primera, el WAV de Hélix no tenía el fichero entero; en la segunda, sin tocar nada, sí.
  Con el PC cargado falla a veces (su sección).
- **El arranque completo (`RUNS=1`)**: todo pasa menos **M11.1**, una medida: 625 608 y 539 145 ciclos
  por apertura, y el límite es 450 000; M12.3 cae con ella. Medida después tres veces seguidas en la
  misma copia y con el PC igual, `main` (sin la cuarta ni la quinta tanda) **también falla**: 519 048,
  y `tanda5`, 599 184 y 532 433. La diferencia entre las dos de `tanda5` es mayor que la que hay con
  `main`: lo que la hace fallar es la máquina, no estas piezas. Lo que no se sabe es si las piezas la
  suben unos pocos por ciento; eso lo dirá la tanda, con el PC libre (`docs/nucleo.md`, la nota de la
  mejora 11).
- **Sin prueba de arranque todavía**: F1.2, la parte del núcleo de F1.3, y T1.3 (`session_check.py`
  está en el disco, pero no lo corre ningún arranque). Sus pruebas del anfitrión pasan. Desde el
  2026-11-28 tienen su arranque (`ONLY=F1`), y pasa (en F1).

Las líneas PASS y FAIL de todas las ejecuciones, en
[`evidence/pasada-final/2026-11-21/summary.txt`](evidence/pasada-final/2026-11-21/summary.txt); lo
que importa de cada una está en su sección. Con esto, `tanda4` y `tanda5` se
juntan en `main` (2026-11-22). Ninguna pieza está cumplida: falta la tanda de cada una.

### Z1 · El escritorio, ligero

Bajo emulación, el proceso web de WebKit tiene el 99 % de la CPU pintando el escritorio (la nota del
2026-11-15 en `docs/nucleo.md`, N13), en Hélix y en Linux por igual: el asistente del primer arranque
sale minutos después de entrar, y una tecla tarda segundos en verse. Un escritorio que no hace nada
no debe gastar nada: que pinte solo lo que cambia, sin animaciones que no paran ni efectos caros
cuando pinta la CPU, y sin rehacer la página entera en cada consulta.

**Cómo se probará:**
- **Z1.1 En reposo.** En un contenedor de Ubuntu 24.04 a velocidad nativa, el escritorio cargado
  (`helix-display` o el compositor de `c1-host.sh`, el quiosco con las reglas de Hélix: sin JIT,
  Skia en la CPU), 60 s sin tocarlo: el proceso web y el quiosco gastan menos del 2 % de un núcleo
  entre los dos (de `/proc/<pid>/stat`). Se mide y se anota antes de cambiar nada.
- **Z1.2 Se puede usar antes.** En Hélix (QEMU sin KVM), en la sesión de L1: de «shell loaded» a la
  petición del asistente (`GET /setup`), 60 s como mucho (en la cadena 7, 189 s).
- **Z1.3 Responde.** En el arranque de desarrollo de `kernel/wakes.sh`, con la misma entrada, la nota
  dice «hola» 5 s después de la ráfaga, en Hélix y en Linux (hoy, entre 10 y 60 s).
- **Z1.4 Lo demás, igual.** `desktop_test.py`, `greeter_test.py` y `settings_test.py` pasan, y E1 de
  N13 sigue: las fotos del escritorio de Hélix y de Linux, iguales byte a byte.

**Diseño** (fijado el 2026-11-21, antes de construirlo):

*Lo medido antes de cambiar nada (Z1.1).* `bash kernel/z1-host.sh` (nuevo, como `c1-host.sh`): en el
contenedor `helix-c1-desktop` (Ubuntu 24.04, con la misma WebKitGTK 2.52.6 que el árbol de N13) y con
**una sola CPU** (`--cpuset-cpus`), como la máquina emulada, `helix-display` con la pantalla en un
fichero de 1280×800, `serve.py` y `helix-kiosk` con las reglas de Hélix (las de `kernel/desktop.sh`),
la página que el quiosco enseña por defecto (`/?unlock&open=security`, la del arranque de `wakes.sh`)
y el primer arranque hecho. Tras su `GET /apps` y 10 s, 60 s sin tocarlo, y la CPU del proceso web y
del quiosco de `/proc/<pid>/stat`; luego un clic en la nota rápida, «hola», y la CPU de los 10 s
siguientes. Cada variante cambia una sola cosa (una regla de CSS añadida al final de `shell.css`, algo
de JS al final de `shell.js`, el entorno, o un sistema inmune en marcha). El PC lo comparten otros
agentes y las cifras bailan con su carga (la página tal cual dio de 3,8 a 7,0 % el mismo día): lo de
después se mide alternando con la página de antes (la variante `before`, con `Z1_BEFORE`).

| Variante (lo único que cambia) | Parado 60 s: web + quiosco | 10 s escribiendo «hola» |
|---|---|---|
| `desktop`: la página tal cual (tres pasadas) | 4,6 %, 3,8 % y 7,0 % de un núcleo: **Z1.1 no** | 0,70, 0,69 y 2,07 s de CPU |
| `still`: sin animaciones ni transiciones (`?still`) | 3,9 % | 0,77 s |
| `no-timers`: ningún `setInterval` | **0,1 %** | 0,31 s |
| `no-helix`: sin la hélice del fondo | 3,9 % | 0,55 s |
| `svg-no-blur`: la hélice, sin su desenfoque | 3,6 % | 0,51 s |
| `png`: la hélice como PNG (`data:`) | 3,4 % | 1,00 s |
| `no-timers-png`: ningún `setInterval`, y la hélice en PNG | 0,1 % | **0,10 s** |
| `no-ground`: sin hélice ni auroras | 2,6 % | 0,49 s |
| `no-shadows`: sin ninguna sombra | 2,8 % | 0,62 s |
| `threads0`: `WEBKIT_SKIA_CPU_PAINTING_THREADS=0` | 4,4 % y 5,3 % | 0,71 y 0,89 s |
| `compositing`: con el compositing de WebKit | 4,8 % | 1,09 s |
| `calm`: el sistema inmune en marcha y en calma (dos pasadas) | **98,8 % y 98,6 %** | 9,9 s (toda la CPU) |
| `calm-still`: lo mismo, sin animaciones | 8,6 % | 1,0 s |
| `calm-no-helix`: en calma, sin la hélice | 96,3 % | 9,7 s |
| `full`: los efectos completos (`?fx=full`) | 95,7 % | 9,6 s |

(Con el sistema inmune conectado, el widget del núcleo es más alto y el clic en la nota caía en él: en
`calm` y `calm-still` la nota no guardó «hola», pero por eso. `z1-host.py` hace ahora el clic donde
está la nota en cada caso: más abajo con el sistema inmune conectado.)

Lo que dicen:
- **A velocidad nativa ya no cumple**: parado, entre 3,8 y 7,0 % de un núcleo; escribir cuatro letras,
  0,7 s de CPU (2,1 en la pasada más cargada). Bajo QEMU sin KVM este código (Skia, con SIMD que TCG emula) va decenas de veces más
  lento: eso es toda la CPU, y de ahí el «h» a los 10 s y el «hola» a los 60 s.
- **Parado, casi todo lo gastan los temporizadores, y lo que repintan.** Sin ningún `setInterval`,
  0,1 %, y escribir, 0,31 s. Cada 2 s, `poll` → `renderTray` → `renderWidgets` vuelven a poner el
  icono del escudo (un SVG nuevo), los textos del núcleo inmune y sus cifras aunque digan lo mismo: un
  repintado cada 2 s con la página quieta, y en cada repintado se pinta otra vez todo lo que hay
  debajo: las auroras, la hélice y las sombras (sin auroras ni hélice, 2,6 %; sin sombras, 2,8 %).
  Igual el asistente del primer arranque (`drawImmune`, cada 2 s) y el reloj de la pantalla de
  bloqueo (cada 10 s).
- **La hélice del fondo pesa en cada repintado, por pequeño que sea.** `--helix` es un SVG con un
  desenfoque gaussiano (`feGaussianBlur`). WebKit pinta un fondo SVG dibujándolo entero en un búfer
  nuevo cada vez que pinta cualquier trozo de él (`SVGImage::drawPatternForContainer`), desenfoque
  incluido: una letra de la nota, o el cursor de texto que parpadea, cuestan un SVG de 1600×900 con
  dos desenfoques. La misma hélice en PNG, sin temporizadores, deja escribir en 0,10 s en vez de 0,31.
  Con los temporizadores, la variante `png` dio 1,00 s: no lo explico (en esa pasada el PC estaba
  más cargado); se mide otra vez con el cambio hecho, contra la página de antes.
- **Las animaciones que no paran se lo comen todo.** Con un sistema inmune en marcha y en calma (como
  en una máquina con `helix watch`), los núcleos respiran (`breathe`, `ripple`) y el punto de la barra
  late, para siempre: el proceso web y el quiosco gastan el 98,6 % de un núcleo **a velocidad
  nativa**. Sin compositing, cada fotograma de una animación repinta su zona y lo que hay debajo; sin
  la hélice sigue en el 96 %: lo caro son los fotogramas. Sin animaciones (`calm-still`) baja al
  8,6 %: con el sistema inmune conectado, cada 2 s se rehacen también sus cifras. En Hélix hoy el
  sistema inmune no está conectado y los núcleos se apagan («off», quietos) en cuanto corre
  `shell.js`; pero el HTML los trae en calma, así que mientras la página carga sus módulos respiran, y
  el hilo principal pinta a ritmo de fotogramas en vez de cargar: las oleadas de módulos de 30–40 s de
  la sesión de Ana.
- **Las sombras grandes** (`--shadow`, 60 px de desenfoque; el brillo del núcleo, 26 y 64 px) se
  calculan otra vez en cada repintado que las toca.
- **Lo que no cambia nada**: `WEBKIT_SKIA_CPU_PAINTING_THREADS=0` (con una CPU, los hilos de pintar no
  ayudan ni estorban).
- **El compositing de WebKit, peor** (4,8 % parado y 1,09 s escribiendo): con él, WebKit compone las
  capas con OpenGL, que aquí es el `softpipe` de Mesa (llvmpipe necesitaría JIT, y el sello no lo
  deja).

*Los cambios.* El aspecto del escritorio se queda: las mismas capas, colores y formas.
1. **La hélice, una imagen.** El SVG sale de `shell.css` a `ui/helix.svg` (el dibujo, sin cambiar), y
   `kernel/z1-helix.py` lo pinta una vez, a su tamaño y con su transparencia, en `ui/helix.png`
   (herramienta del ordenador de desarrollo: Edge sin GPU, por Playwright, como las pruebas de `ui/`).
   `--helix` es `url("/helix.png")`: WebKit la descodifica una vez y luego solo copia la zona que
   repinta. `serve.py` sirve `.png` (una línea en `STATIC`; lo demás, igual: solo de `ui/`).
2. **Nada se mueve para siempre salvo con efectos completos.** Las animaciones infinitas (`breathe` y
   `ripple` de los núcleos, el punto de la barra, `.lock-who .muted`) van solo bajo
   `:root[data-effects="full"]`, la opción «Completos (cristal y auroras en movimiento)» de Ajustes.
   Con los ligeros (los de siempre por defecto), el núcleo brilla quieto, con su anillo. Un aviso
   (`alert`) late unas pocas veces al llegar (animación finita) y se queda quieto en rojo. Así no se
   mueve nada mientras carga la página: `data-effects` no es `full` hasta que `shell.js` lee la
   composición. Con efectos completos, lo que tapa la pantalla de bloqueo o el asistente se para
   (`animation-play-state: paused`). `prefers-reduced-motion` y `?still` siguen parándolo todo.
3. **Solo se pinta lo que cambia.** `renderTray` y `renderWidgets` comparan antes de poner: el icono
   del escudo y las cifras, por una clave (`data-drawn`, como ya hacen la red y el sonido); los textos
   y las clases, solo si son otros. Igual `drawImmune` del asistente y el reloj del bloqueo.
4. **El reloj, al minuto.** La barra y el widget dicen horas y minutos: `datetime.js` se despierta al
   empezar cada minuto, no cada segundo; cada segundo solo mientras está abierto un panel que enseña
   los segundos (Ajustes › Fecha y hora). Sigue preguntando la hora al servidor cada minuto.
5. **Sombras más cortas con los efectos ligeros.** `--shadow` (ventanas, widgets, la barra, menús,
   avisos) y `--glow` se quedan como están con los efectos completos; con los ligeros, el mismo color
   con menos desenfoque (24 px en vez de 60, 12 en vez de 32), que sobre el fondo oscuro casi no se
   distingue y que cuesta menos cada vez que se repinta una ventana que se abre o se mueve. El brillo
   del núcleo se queda: es lo que es, y con el punto 3 ya no se repinta cada 2 s. `z1-host.py` mide
   también arrastrar una ventana 300 px (su CPU de esos 5 s), para ver lo que cambia.
6. **Lo primero, a la vez.** Al arrancar, `main()` espera una tras otra cinco respuestas que no
   dependen unas de otras (`/vfs`, `/files/info`, `/pty`, `/notifications`, `/composition`): bajo
   emulación, cada ida y vuelta eran segundos. Van a la vez (`Promise.all`); la cerradura (`/lock`)
   sigue antes que nada, y el asistente, después de saber cómo está el sistema inmune, como ahora.
7. **Las mismas reglas de WebKit en todas partes.** `kernel/desktop.sh` (Hélix y Linux en `wakes.sh`,
   la vista previa) y `KIOSK_ENV` de `helix-session` no ponían `WEBKIT_SKIA_CPU_PAINTING_THREADS=0`,
   que sí ponen `n13-steps.sh` y `c1-steps.sh`: con una CPU da lo mismo (medido), y con él las cuatro
   dicen lo mismo. Se quedan, con su porqué: sin JIT (el sello), Skia en la CPU, sin DMA-BUF, y sin
   compositing (medido arriba: componer con `softpipe` es más caro).

*Las medidas, como líneas que se juzgan.*
- **Z1.1**: `bash kernel/z1-host.sh` dice `Z1.1 PASS|FAIL: ... % of a core`, con su variante
  `desktop` (la página tal cual); las demás variantes siguen ahí para ver qué cuesta cada cosa.
- **Z1.3**: el arranque de `wakes.sh` (Hélix, `wakes.rs`) y su lado de Linux (`wakes-init.sh`) dicen
  por el puerto serie lo que guarda la nota rápida cada cuarto de segundo, cuando cambia
  (`WAKES <ms> note: "..."`, de `/tmp/ui/vfs.local.json`). `wakes.py` mira esas líneas desde que manda
  la ráfaga y dice `[wakes] Z1.3 the note keeps «hola» X s after the burst` (o que no). Que la nota lo
  guarde es más que que se vea: la página lo escribe 400 ms después de la última tecla (`vfs.js`), por
  `PUT /vfs`. Nada de eso hace más lento el arranque: en Hélix lo lee el núcleo; en Linux, el cuarto
  de segundo es un `read -t` del propio shell sobre una FIFO y el fichero se lee con `read`, sin
  lanzar ningún programa (antes, un `busybox sleep` por segundo).
- **Z1.2**: `tests_l1.rs` anota la hora del núcleo al ver «shell loaded» y al ver `GET /setup` en el
  registro de la sesión de Ana, y dice `HELIX-L1: Z1.2: N ms from «shell loaded» to GET /setup`
  (cada medio segundo, como ya mira).
- **`ONLY=Z1 RUNS=0 bash kernel/run.sh`** (`kernel/z1.sh`): el arranque de `wakes.sh` en Hélix, el
  mismo en Linux (`wakes-linux.sh`) y el de L1 (`l1.sh`, salvo con `Z1_L1=0`), uno tras otro; y de sus
  líneas, `Z1.3 Hélix`, `Z1.3 Linux`, `Z1.2` y el veredicto. La parte de Hélix es la de `wakes.rs` (su
  fichero de arranque, `wakes.boot`): no hace falta otro `tests_z1.rs`. Z1.1 y Z1.4 corren en el
  anfitrión (`z1-host.sh`, las pruebas de `ui/` y `ONLY=N13` para E1).

**Nota** (2026-11-21, tras el primer arranque de `ONLY=Z1`, antes de cambiar más):
- **Medido en el anfitrión con el cambio hecho**, alternando con la página de antes (`before`) en la
  misma pasada (el PC muy cargado: el núcleo compilándose al lado): parado, antes 9,5, 7,9 y 9,3 %;
  después 0,38, 0,43 y 0,47 % (**Z1.1 PASS**, 0,43 % de media). Escribir «hola», de 0,9–1,5 s de CPU a
  0,19 s; arrastrar una ventana, de 2,3–2,9 s a 0,9–2,0 s. Con el sistema inmune en calma, de 98,4 % a
  0,58 %. Los efectos completos siguen en el 95 %: se mueven porque la persona lo pidió.
- **En QEMU**: Z1.2, **23,8 s** de «shell loaded» a `GET /setup` (eran 189 s): PASS. Z1.3, Linux
  **4,3 s** (PASS) y Hélix **9,0 s** (no). En Hélix, del arranque del quiosco a `GET /apps` 71 s
  (eran 276). Las líneas de CPU del núcleo: parado, un 72 % del tiempo sin nadie; durante la ráfaga,
  todo ocupado, la mitad el hilo principal del proceso web (en Skia) y una cuarta parte el quiosco.
  `helix-display` recogió las 16 teclas juntas 1,6 s después de llegar la primera al núcleo. El
  mismo trabajo cuesta en Hélix unas dos o tres veces la CPU que en Linux (el proceso web de Linux
  gastó ~1,4 s en las cuatro teclas): eso es del núcleo, no del escritorio, y queda dicho aquí para
  quien lo mire.
- **La hélice no estaba en el disco**: `kernel/n13-tree.sh` copia de `ui/` solo `*.html`, `*.css`,
  `*.js`, `*.py` y `*.json`, así que `GET /helix.png` daba 404 y las fotos salieron sin hélice (en los
  dos sistemas igual). Ahora copia también `*.png`.
- **Lo que se añade**, para que Hélix tenga menos que hacer mientras se escribe:
  - el `poll` de `shell.js` pregunta cada 2 s solo si hay sistema inmune conectado o el Monitor está
    abierto; si no, nada de lo que trae cambia, y pregunta cada 10 s. Parado, en el anfitrión, de
    0,4 a 0,2 %; en Hélix era lo que ocupaba buena parte de ese 28 % parado (el proceso web, su
    proceso de red y `serve.py`, en cada respuesta). El Monitor se pinta en cuanto llega su lista de
    procesos, no al siguiente `poll`.
  - Probado y quitado: que el cursor de texto no parpadee (`gtk-cursor-blink` a falso en el
    quiosco). WebKit deja de repintarlo, pero su proceso web pasa a gastar ~5 % de un núcleo mientras
    un campo tiene el foco, y escribir cuesta el doble. El parpadeo cuesta poco (en Hélix, ~10 %
    mientras la nota tiene el foco): se queda.

**Nota** (2026-11-21, el segundo arranque de `ONLY=Z1`, con lo de arriba y la hélice ya en el disco):
- **Z1.3**: Linux **2,5 s** (PASS); Hélix **6,3 s** (no; eran 60 s antes de Z1 y 9,0 en el primer
  arranque). Del «shell loaded» a `GET /apps`, 25 s en Linux y 29 s en Hélix. En Hélix, parado, la CPU
  está libre el 88 % del tiempo (era el 72 %).
- **Lo que queda en Hélix es del núcleo, no de la página** (para quien lo mire; no se toca en Z1):
  - las teclas llegan a `helix-display` tarde: el núcleo las recibe (`WAKES ... key 35 1 reached the
    kernel`) y `helix-display` las lee 0,8–0,9 s después (`took N events of device 0`), en los dos
    arranques, con la CPU medio libre; un clic del ratón (dispositivo 1) lo lee a los 20–60 ms. Es lo
    que la nota de N13 del 2026-11-14 vio como «la entrada llega tarde a veces». El detector de
    despertares perdidos no lo marca (mira cada medio segundo, dos veces seguidas);
  - el mismo trabajo de WebKit cuesta en Hélix unas dos o tres veces la CPU que en Linux.
  Sin ese retraso de las teclas, Hélix quedaría en torno a 5,4 s.

**Nota** (2026-11-21, con `tanda5` juntada, 709b3c5: A3, D8, W2 y J1). Lo que se vio y se arregló:
- **`ui/windows.js` (de J1) rompía el arranque de las ventanas**: su `let tell` del módulo lo tapaba
  la función `tell` de `initWindows` (la que dice a `helix-display` las zonas de la página), y
  `tell = notify` sustituía a esa. `watchRegions` acababa en una excepción: la página no decía sus
  zonas a `helix-display`, nunca pedía `GET /apps` (Inicio sin «Programas de este equipo», y
  `launchNative` sin nada que abrir) y los avisos de J1 no salían. Visto porque `wakes.py` esperaba
  ese `GET /apps`; arreglado con otro nombre (`warn`). `wakes.py` espera ahora el final del
  arranque por `GET /setup` (siempre está) o `GET /apps`, 10 minutos como mucho.
- **El retraso de las teclas en Hélix ya no está**: con `tanda5` juntada, `helix-display` lee cada
  tecla ~20 ms después de que llegue al núcleo (antes, 0,8–0,9 s). No he buscado qué lo cambió.

**Construida** (2026-11-21): **`ONLY=Z1 RUNS=0 bash kernel/run.sh` dice `Z1.3 PASS` y `Z1.2 PASS`**
(`run.sh exit 0`); las líneas, en [`evidence/z1/2026-11-21/`](evidence/z1/2026-11-21/):
- **Z1.1 PASS**: `bash kernel/z1-host.sh` con la rama juntada, alternando con la página de antes:
  parado, **0,27 y 0,22 %** de un núcleo (la de antes, 5,5 y 4,7 %), 0,24 % de media; con el sistema
  inmune en calma, 0,32 % (la de antes, 98,8 %). Escribir «hola», 0,13 s de CPU (antes 0,75–0,92);
  la nota con el foco, 0,04 s en 5 s (antes 0,40–0,48); arrastrar una ventana, 0,7 s (antes 1,6–1,7).
- **Z1.2 PASS**: **16,3 s** de «shell loaded» a `GET /setup` en la sesión de Ana (eran 189 s).
- **Z1.3 PASS**: la nota guarda «hola» **1,8 s** después de la ráfaga en Hélix y **2,1 s** en Linux
  (eran entre 10 y 60 s); en la foto de Hélix de los 5 s ya se lee «hola». Del «shell loaded» al
  final del arranque, 21 s en Hélix y 23 s en Linux (antes de Z1, 258 y 305 s hasta `GET /apps`).
- **Z1.4**: `desktop_test.py` PASS entero (H1 a H6, I7 y J5; H4, la que falla a veces, pasó),
  `greeter_test.py` PASS (11) y `settings_test.py` PASS (9), los tres con `tanda5` juntada. **E1 de
  N13: las fotos de Hélix y de Linux, iguales byte a byte** (`[n13] E1: ... yes`), y también E2
  (que no pasaba: la nota guarda «hola» y Archivos se abre en los dos) y E5; con la rama antes de
  juntar `tanda5` (8a5b179). El lado de Linux de `n13.sh` no arranca en una copia nueva del
  repositorio (`No working init found`: busybox y los demás llegan 0644 desde la carpeta de
  Windows, la nota de papercuts del 2026-11-15); se corrió a mano como `wakes-linux.sh`, con
  `chmod 755` en una copia del árbol. No se tocó `n13.sh`.
- **Lo que no es de Z1 y queda dicho**: en el arranque de L1, L1.3 dice `hers (FAILED)` porque lee
  el `ls -ln` de `linux-check entra` como una sola línea con `\n` dentro; L1.4 y L1.5 fallan porque
  Super (Super+L, y Super solo para Inicio) no llega a la página como `Meta` (las demás teclas, sí);
  no lo he tocado. E6 de Linux dio 5,7 s (máximo 5) en esa pasada, con el PC muy cargado.

### X1 · Programas de X11

Muchos programas de Linux solo hablan X11. Xwayland de Ubuntu, sin tocar, sobre `helix-display`, y
`helix-display` haciendo de gestor de ventanas X, como hace el de Weston: cada ventana X es una
ventana del escritorio, con su marco, el foco, moverla y cerrarla. Y una idea propia: cada programa
de X11 que se abre desde Inicio tiene su propio servidor X, así que uno no puede leer las ventanas
ni las teclas de otro, como sí permite X11 cuando comparten servidor.

**Cómo se probará** (`kernel/x1.sh`, Hélix y Linux 6.8 con el mismo `helix-display`, el mismo
Xwayland y la misma entrada):
- **X1.1 Se ve.** `xterm` y `xeyes` de Ubuntu, abiertos desde Inicio, salen en su ventana con marco y
  en la barra de tareas; las fotos, iguales byte a byte en Hélix y en Linux.
- **X1.2 La entrada.** `xev` escribe los mismos eventos en los dos (salvo los tiempos), con las
  teclas y el ratón; en `xterm`, `echo hola > ~/x1.txt` y el fichero dice «hola».
- **X1.3 Mover, foco y cerrar**, con el ratón de QMP, como en C1: las fotos iguales en los dos, y el
  botón de cerrar cierra el programa (`WM_DELETE_WINDOW`).
- **X1.4 Cada uno el suyo.** Con `xterm` y `xeyes` abiertos desde Inicio, `xwininfo -root -tree` en
  el servidor de uno no ve la ventana del otro, y son dos Xwayland distintos.

**Diseño** (fijado el 2026-11-21, antes de construirlo). Antes se miró Xwayland 23.2.6 de Ubuntu 24.04
en un contenedor, sobre el `helix-display` de C1 (`strace` y `WAYLAND_DEBUG`):
- con `-listenfd`, Xwayland no hace sus propios sockets (ni `/tmp/.X11-unix/XN` ni el abstracto) ni
  el fichero de cerrojo; con `-wm FD`, no empieza a aceptar clientes hasta que el gestor de ventanas
  coge la selección `WM_S0`, y termina cuando se cierra la conexión del gestor;
- con `-rootless -shm` usa memoria compartida (`memfd_create`, `fallocate`) y no busca `/dev/dri`
  para dibujar; con la extensión GLX encendida carga el `swrast` de Mesa, que no hace falta;
- compila el mapa de teclado que le da `helix-display` con `xkbcomp` (lo lanza por `/bin/sh -c`) y
  deja el resultado en `$XDG_RUNTIME_DIR`; para el mapa de arranque lee `/usr/share/X11/xkb`;
- la libxcb de Ubuntu 24.04 (1.15) solo entiende `DISPLAY=:N`: prueba primero el socket abstracto
  `@/tmp/.X11-unix/XN`, y si se lo rechazan (o no existe), la ruta `/tmp/.X11-unix/XN`.

*Las piezas.*
- **`helix-display` es el gestor de ventanas X de cada Xwayland**, como el `xwm` de Weston: habla
  X11 por la conexión `-wm` de cada uno. El protocolo X11 lo escribimos nosotros, en Rust y sin nada
  de fuera: `x11proto.rs` (cómo van los bytes: el saludo, las peticiones, las respuestas, los
  eventos y los errores, con pruebas en el anfitrión) y `xwm.rs` (qué hace el gestor). En `main.rs`,
  solo los enganches.
- **`helix-display x11 PROGRAMA [ARGUMENTOS...]`** es el mismo programa como ayudante, como
  `helix-display ctl`: arranca un Xwayland para ese programa, el programa con su `DISPLAY`, y quita
  el Xwayland cuando el programa termina. Lo lanza quien abre el programa (`serve_windows.py`), y
  corre como la persona. Así `serve.py` no gana ningún sitio nuevo donde se ejecuten programas: sigue
  siendo el `POST /launch` de C1.

*Un Xwayland por programa* (la idea propia, X1.4). El ayudante, en este orden:
1. **Elige el número de pantalla N**, el primero desde 1 libre, y lo reserva atando el nombre
   abstracto `@/tmp/.X11-unix/XN` a un socket que no escucha: nadie más puede hacerse con ese nombre
   (en Linux y en Hélix cualquier proceso puede atar uno abstracto, y libxcb lo prueba primero), y
   quien se conecta ahí recibe `ECONNREFUSED` y libxcb pasa a la ruta. Si está cogido, N+1.
2. **El socket de verdad** va en la carpeta de la persona: `$XDG_RUNTIME_DIR/x11/XN` (la carpeta, 0700),
   escuchando; y `/tmp/.X11-unix/XN` (la carpeta, 1777, si no está) es un enlace simbólico a él.
   Otra cuenta no llega: el enlace pasa por la carpeta 0700. Si el enlace ya estaba y no lleva a un
   socket vivo, se rehace.
3. **El programa**, con `DISPLAY=:N`, sin `WAYLAND_DISPLAY` ni `WAYLAND_SOCKET` (un programa de X11
   no habla con `helix-display`), en su sesión (`setsid`). Va antes que Xwayland: su conexión espera
   en la cola del socket hasta que el gestor está listo. Si el núcleo no lo deja correr (A1, `EACCES`),
   el ayudante lo dice y termina, sin Xwayland.
4. **Dos pares de sockets** (`socketpair`): uno para Wayland y otro para el gestor. Un extremo de cada
   uno va a `helix-display` por su conexión de control, con la orden `xwayland :N` y los dos
   descriptores al lado (`SCM_RIGHTS`); contesta `ok`. En una sesión (L1) la conexión de control es la
   que el gestor de sesiones le da a `serve.py`, y el ayudante la hereda (`HELIX_DISPLAY_CTL_FD`).
5. **Xwayland**: `Xwayland :N -rootless -shm -terminate -extension GLX -listenfd L -wm W`, con
   `WAYLAND_SOCKET` (el otro extremo del par de Wayland) y sin `WAYLAND_DISPLAY`.
6. **Espera al programa.** Cuando termina, `SIGTERM` a Xwayland (y `SIGKILL` a los 5 s), y quita el
   socket y el enlace. Si al ayudante le llega `SIGTERM` o `SIGHUP`, se lo pasa al programa. Si se
   cae Xwayland, el programa pierde su servidor y termina. Sale con lo que salió el programa.

Así cada programa de Inicio tiene su servidor X: ni las peticiones de X11 (`QueryTree`, `GetImage`,
`XRecord`, XInput) ni las teclas llegan de uno a otro, porque `helix-display` solo da el teclado
(`wl_keyboard.enter`) a las superficies del Xwayland cuya ventana tiene el foco. Lo que **no** para
X1: un programa de la misma persona que va a buscar a propósito el socket de otro en
`$XDG_RUNTIME_DIR/x11/` (es de la misma cuenta). Cerrar eso es de los perfiles (mejora 10). Y lo que
X1 no hace: los programas de X11 que quieren verse entre sí (uno que abre a otro lo abre en su
mismo servidor, que es lo que necesitan).

*Cómo sabe Inicio que un programa es de X11* (`serve_windows.py`):
- una clave del `.desktop`, `X-Helix-X11=true` (o `false`), manda;
- si no la tiene, se mira el programa del `Exec`: si es un ELF que pide `libX11.so.6` o `libxcb.so.1`,
  y entre todas sus bibliotecas (sus `DT_NEEDED`, una tras otra) no está `libwayland-client.so.0`, es
  de X11. GTK, Qt, SDL o WebKit llevan `libwayland-client` (y se quedan en Wayland, como hasta ahora);
  `xterm` y `xeyes`, no. Lo leído se guarda por ruta y fecha.
- Un guion (`debian-uxterm.desktop`, `uxterm`, un `#!/bin/sh`) no se puede saber: se quita del árbol
  del escritorio, porque desde Inicio no abriría nada.
- `POST /launch` de un programa de X11 lanza `helix-display x11 PROGRAMA...` en vez del programa, y
  lee su primera línea: `x11 :N` (en marcha) o `denied RUTA` (A1: propone `program RUTA` como para
  cualquier otro). `GET /apps` dice `x11: true` de esas.

*El gestor de ventanas* (`xwm.rs`), por cada Xwayland:
- **Al conectar**: el saludo (orden de bytes `l`, 11.0, sin autorización: es la conexión que el propio
  Xwayland abrió para el gestor), los átomos que usa (`InternAtom`, todos de una vez), `SubstructureRedirect`,
  `SubstructureNotify` y `PropertyChange` en la raíz, una ventana suya (solo de entrada) para
  `_NET_SUPPORTING_WM_CHECK` con `_NET_WM_NAME` «helix-display», `_NET_SUPPORTED`, y la selección
  `WM_S0` (y `_NET_WM_CM_S0`). Entonces Xwayland empieza a aceptar a los programas. La línea
  «xwm: :N ready».
- **Una ventana X normal** (hija de la raíz, sin `override_redirect`): con `MapRequest`, el gestor lee sus
  propiedades (`_NET_WM_NAME`/`WM_NAME`, `WM_CLASS`, `WM_PROTOCOLS`, `WM_HINTS`, `WM_NORMAL_HINTS`,
  `WM_TRANSIENT_FOR`, `_NET_WM_WINDOW_TYPE`, `_MOTIF_WM_HINTS`), le quita el borde X, le pone
  `WM_STATE` normal y la mapea. Las vuelve a leer con cada `PropertyNotify`.
- **La ventana X y su superficie de Wayland**: Xwayland hace una `wl_surface` por ventana mapeada, le da
  un número de serie con `xwayland_shell_v1` (`xwayland_surface_v1.set_serial`) y pone el mismo en la
  propiedad `WL_SURFACE_SERIAL` de la ventana. Cuando el gestor tiene los dos números del mismo
  Xwayland, las junta (y también con el mensaje antiguo `WL_SURFACE_ID`, el número de la superficie).
  `xwayland_shell_v1` (versión 1) solo lo ven las conexiones de Wayland que llegaron con `xwayland`.
- **Una ventana X normal es una ventana del escritorio** (`wm.rs`, la misma lógica que una de
  `xdg_toplevel`): su marco (salvo que `_MOTIF_WM_HINTS` diga sin decoración), su título (de
  `_NET_WM_NAME` en UTF-8, o de `WM_NAME` en Latin-1), su `app_id` (la clase de `WM_CLASS`, la segunda
  palabra: `XTerm`, `XEyes`), su sitio (el de C1: la primera en 32,32 del área de trabajo...), los
  límites de `WM_NORMAL_HINTS`, y su padre de `WM_TRANSIENT_FOR` (un diálogo, centrado sobre él). La
  línea «window XTerm at X,Y, WxH», como las de C1.
- **Lo que el gestor de C1 pide se le dice a X11**: el sitio y el tamaño con `ConfigureWindow` (la
  posición de la ventana X es siempre la de su contenido en la pantalla, porque Xwayland calcula con
  ella dónde está el ratón dentro de la ventana); maximizar, volver y pantalla completa, con su
  tamaño y `_NET_WM_STATE`; minimizar, con `_NET_WM_STATE_HIDDEN`. Una vez por vuelta del bucle,
  `helix-display` compara lo que pide `wm.rs` con lo último que le dijo a X11, y manda solo lo que
  cambió (al arrastrar, cada movimiento).
- **`ConfigureRequest`**: antes de mapearla, se hace lo que pide; mapeada, solo su tamaño (el sitio es
  del gestor), y un `ConfigureNotify` sintético con cómo queda, como pide el ICCCM.
- **El foco**: a la ventana que `wm.rs` da el teclado, `wl_keyboard.enter` en su superficie (como a
  cualquier otra), `SetInputFocus` si su `WM_HINTS` no dice que no quiere entrada, el mensaje
  `WM_TAKE_FOCUS` si lo tiene en `WM_PROTOCOLS`, y `_NET_ACTIVE_WINDOW` en la raíz. Si el foco va a
  otra ventana que no es de ese Xwayland, `SetInputFocus` a ninguna.
- **Cerrar** (el botón, Alt+F4 o `close` de la conexión de control): `WM_DELETE_WINDOW` si la ventana lo
  tiene en `WM_PROTOCOLS`; si no, `KillClient`. La línea «xwm: :N asked WINDOW to close
  (WM_DELETE_WINDOW)».
- **Las ventanas `override_redirect`** (menús, avisos, el arrastrar): se ponen ellas mismas en la
  raíz. Son menús de C1 (un `xdg_popup` sin objeto) colgados de la ventana normal de su
  `WM_TRANSIENT_FOR`, o, si no lo dicen, de la que tiene el foco en ese Xwayland, o de la más alta;
  donde X11 dice que están, que es su sitio en la pantalla. Sin ninguna ventana normal de su Xwayland
  en la pantalla, no se ven. No se cierran con `popup_done` (no lo hay en X11): se van cuando el
  programa las quita.
- **Lo que pide el programa**: `_NET_WM_STATE` (pantalla completa, maximizar), `WM_CHANGE_STATE`
  (minimizar), `_NET_ACTIVE_WINDOW` (traerla) y `_NET_WM_MOVERESIZE` (moverla o cambiar el tamaño
  mientras se aprieta el botón, como `xdg_toplevel.move`).
- **Cuando una ventana X se quita** (`UnmapNotify`, `DestroyNotify`), sale del escritorio; Xwayland
  quita su superficie. Si se cierra la conexión del gestor o la de Wayland de un Xwayland, se va todo
  lo suyo.

*La prueba de arranque* (`kernel/x1.sh`, `x1.py`, `x1-steps.sh`, `x1-init.sh`, `tests_x1.rs` con el
fichero de arranque `x1.boot`, y `ONLY=X1` en `run.sh`; como C1: Hélix y el Linux 6.8 de Ubuntu con
OVMF, 2 GiB, el teclado y la tableta virtio y QMP, y los mismos pasos como el usuario 1000):
1. `helix-display`, `serve.py` y `helix-kiosk` como en C1; `xterm` (`debian-xterm.desktop`, el de
   Ubuntu) y `xeyes` (`helix-xeyes.desktop`, nuestro, en `kernel/x1-applications/`) con `POST /launch`;
   cuando los dos están en la pantalla, `helix-display ctl list`, `GET /windows`, y en cada servidor
   `xwininfo -root -tree` (X1.4: en `:1` está `xterm` y no `xeyes`, en `:2` al revés) y cuántos
   Xwayland hay (`pidof`: dos). Foto 1 (X1.1, X1.4).
2. El host hace clic en el contenido de `xterm` y escribe `echo hola > ~/x1.txt` e Intro; el paso
   lee el fichero. Foto 2 (X1.2).
3. El host arrastra `xterm` por su título; foto 3. Un clic en el contenido de `xeyes`; foto 4. Un clic
   en el botón de cerrar de `xeyes`: `WM_DELETE_WINDOW`, `xeyes` termina, su ayudante quita su
   Xwayland y queda uno; foto 5 (X1.3).
4. `xev`, abierto por los pasos con el ayudante (`helix-display x11 xev`) para guardar lo que escribe;
   el host le lleva el ratón, hace clic y escribe `h`, `o`, `l`, `a`; foto 6, y sus líneas, sin los
   tiempos (X1.2).

Se comparan las seis fotos byte a byte y todas las líneas «X1 ...» (lo que dicen el gestor, la lista,
`GET /windows`, `xwininfo`, `xev` y el fichero) entre Hélix y Linux, y `x1.py` mira además en las
fotos de Hélix los marcos de las ventanas X (los colores de C1, con foco y sin él). Dónde hacer clic
sale de las líneas «window ... at».

*Lo que hay que añadir*: los paquetes de Ubuntu en `kernel/apps/x1.txt` (Xwayland, `xterm`,
`x11-apps`, `x11-utils`, `xkbcomp`, `xkb-data`, `xserver-common` y las bibliotecas que no estén ya
en el disco, sacadas de lo que abren de verdad, como `n13-debs.sh`), los `.desktop`, `x1-steps.sh` en
el disco, y lo que le falte al núcleo para Xwayland (en `linux.rs` y `sockets.rs`, con X1 en el
comentario), que se busca con arranques de desarrollo.

*Fuera de X1*: el portapapeles y arrastrar entre X11 y Wayland, los métodos de entrada de X, XRandR
(otra resolución), la aceleración (glamor, GLX), Xwayland con raíz (`rootful`),
`_NET_WM_SYNC_REQUEST`, los iconos de `_NET_WM_ICON` en la barra de tareas, y los programas de X11 que
necesitan compartir servidor con otros abiertos aparte.

**Nota** (2026-11-21, al construirlo, sobre cómo se compara X1.2): `xev` escribe de cada evento su
`serial`, cuántas peticiones de `xev` había hecho ya el servidor cuando llegó. Mientras `xev` arranca,
sus peticiones y las del gestor de ventanas (el sitio, el estado, el foco) se cruzan según lo que tarde
cada sistema: en un arranque de desarrollo, los mismos eventos salieron con `serial 22` en Hélix y
`serial 23` en Linux. Es un tiempo, como `time`. Y el primer número de la línea `keys:` de un
`KeymapNotify` no es ninguna tecla (el evento de X11 empieza en la tecla 8): Xlib no lo rellena, y `xev`
escribe lo que quedaba en su cola (0, 70 o 239). Por eso los eventos de `xev` se comparan sin sus
tiempos, sin su `serial` y sin ese primer número; todo lo demás (qué eventos, en qué orden, en qué
ventana, dónde y con qué teclas) tiene que ser igual, y lo fue.

**Construida en su rama, y su prueba pasa** (2026-11-21):
- **`helix-display`**: `x11proto.rs` (el protocolo X11, escrito aquí desde su especificación: el saludo,
  las peticiones que usa un gestor, las respuestas, los errores y los eventos, y las propiedades de
  ICCCM y EWMH), `xwm.rs` (el gestor de ventanas de cada Xwayland) y `x11run.rs` (`helix-display
  x11`). En `main.rs`, los enganches: el global `xwayland_shell_v1` (solo para las conexiones de
  Wayland de un Xwayland) y sus dos objetos; la orden `xwayland :N` de la conexión de control, con sus
  dos descriptores (la conexión de control lee con `recvmsg`); `Effect::Configure` y `Effect::Close`
  de una ventana X van a X11; y en cada vuelta del bucle, `x11_poll` y `x11_step`. En `main.rs` y
  `seat.rs`, un menú de X11 (un `Role::Popup` sin `xdg_popup`, objeto 0) no recibe `popup_done`.
- **El núcleo**: `select` y `pselect6` con descriptores en la personalidad (`linux.rs`), sobre lo mismo
  que `poll` (`fd_revents`): con ellas espera `xterm`.
- **`ui/serve_windows.py`**: qué programa es de X11 (`X-Helix-X11`, o sus bibliotecas, leídas del
  ELF y de las que pide), `x11` en `GET /apps`, y `POST /launch` de uno de X11 con `helix-display x11`
  y su línea de estado (`x11 :N`, o `denied RUTA` para A1).
- **Los programas**: `kernel/apps/x1.txt`, 24 paquetes de Ubuntu noble, los dueños de lo que abrieron
  Xwayland, `xterm`, `xeyes`, `xev` y `xwininfo` en un contenedor (`kernel/x1-probe.sh`, que deja
  `docs/evidence/x1/abiertos.txt`, y `kernel/x1-debs.sh`, que hace la lista quitando lo que el árbol
  del escritorio ya tiene). `kernel/x1-applications/helix-xeyes.desktop` («Ojos»); el de `xterm` es
  el de Ubuntu. `n13-tree.sh` quita `debian-uxterm.desktop`.
- **Las pruebas**: en el anfitrión, `kernel/x1-host.sh` y `x1-host.py`; el arranque, `kernel/x1.sh`,
  `x1.py`, `x1-steps.sh`, `x1-init.sh`, `tests_x1.rs` (en `tests.rs`, con `x1.boot`) y `ONLY=X1` en
  `run.sh`, que pone en el disco `x1-steps.sh` y los `.desktop`.

Lo que cambió al construirlo, y por qué:
- **Xwayland 23.2 solo hace la `wl_surface` de una ventana que el gestor redirige a mano con Composite**
  (`RedirectSubwindows` de la raíz, `Manual`), como piden los gestores de Weston y de wlroots. Sin eso
  las ventanas se mapeaban en X11 y no salían en la pantalla. El gestor pregunta por Composite
  (`QueryExtension`) con los átomos, y lo pide antes de `WM_S0`.
- **El número de serie de la superficie llega en un mensaje al gestor** (`ClientMessage` de tipo
  `WL_SURFACE_SERIAL`, la palabra baja primero), no en una propiedad de la ventana. El gestor toma las
  dos cosas, y una propiedad que no está no borra el número que dio el mensaje.
- **`xev` no tiene `WM_CLASS`**: su `app_id` es entonces el programa de su `WM_COMMAND` (`xev`).
- **`xterm` espera con `pselect6`** (la `select` de glibc): sin ella (`ENOSYS`) terminaba nada más
  abrirse, en el primer arranque de desarrollo. Entran `select` y `pselect6`.
- **`xkb-data` ya estaba en el árbol** (`n13-debs.txt`), y **`xserver-common` no hace falta**: Xwayland
  no abre nada de él. Compila los mapas con `xkbcomp` por el `sh` de BusyBox, en `$XDG_RUNTIME_DIR`.
- **La barra de tareas de la página se entera de las ventanas cuando puede**: bajo emulación, WebKit
  tarda segundos en cada petición, y en el segundo arranque de desarrollo la foto 1 salió con un solo
  botón. Los pasos asientan la página hasta que la barra enseña lo que toca (como mucho 8 veces) y,
  10 s después, una vez más: lo que llegó entretanto (el icono de un botón) pintó solo una parte, y en
  Linux 10 píxeles de las esquinas del buscador salieron ±1 (lo que N13 ya vio). De las líneas
  «settled» del quiosco se compara la última.
- **La barra de tareas enseña los títulos** de las ventanas (`xterm`, `xeyes`, `Event Tester`), no sus
  `app_id`: es lo que hace `windows.js` para cualquier programa.
- **El Linux de la vara de medir monta `devpts` en su `init`**, como todo Linux: sin él `xterm` no tiene
  terminal y termina. En Hélix los pseudoterminales son de la personalidad (Y1). Y su raíz recupera el
  bit de ejecución de BusyBox antes del `cpio` (por la carpeta de Windows llegaba 0644, y Linux no
  encontraba `init`).
- **`xev` se compara sin `serial` ni el primer número de `keys:`** (la nota de arriba).
- **Al juntar `tanda5` (con W2)**: a un Xwayland no se le ofrecen `zwp_relative_pointer_manager_v1` ni
  `zwp_pointer_constraints_v1`. Con el puntero relativo, `xterm` perdía su Ctrl+clic después de que el
  ratón saliera de su ventana y volviera (el menú de `x1-host.sh`): el movimiento relativo de cada paso
  va al cliente que el ratón deja. `helix-display` nunca bloquea el puntero, y X11 tiene el absoluto.

Lo que se probó, en el anfitrión:
- **Las pruebas de Rust de `helix-display`**: 33, las de `x11proto.rs` (6) entre ellas, compiladas para
  Linux y corridas en un contenedor de Ubuntu. Pasan.
- **`kernel/x1-host.sh`**: `helix-display` como gestor de Xwayland de Ubuntu, con `serve.py` abriendo
  `xterm` y `xeyes` como Inicio, la entrada por la FIFO y la pantalla leída píxel a píxel. Pasan las 12
  comprobaciones: Inicio dice cuáles son de X11; los dos con su marco, en los sitios de C1, en `:1` y
  `:2`; `GET /windows`; cada servidor solo con su ventana, dos Xwayland, sus enlaces a
  `$XDG_RUNTIME_DIR/x11`; el foco (el de X11 incluido: `SetInputFocus` y `_NET_ACTIVE_WINDOW`); las
  teclas (`xterm` escribe el fichero); mover (X11 sabe el sitio nuevo); el menú de `xterm`
  (Ctrl+clic, `override_redirect`) bajo el ratón; maximizar y volver; cerrar `xeyes` con
  `WM_DELETE_WINDOW` (se va con su Xwayland y su enlace); `xev` con el ratón y las teclas; y terminar.
- **`kernel/c1-host.sh`** sigue: 14 de 14.

**El arranque, `ONLY=X1 RUNS=0 bash kernel/run.sh`** (2026-11-21, código de `2f7bf73`, con otras ramas
arrancando a la vez en el mismo PC): Hélix y el Linux 6.8 de Ubuntu, el mismo `helix-display`, el mismo
Xwayland y la misma entrada de QMP. **X1.1 a X1.4 se cumplen**:
- las seis fotos, iguales byte a byte en los dos, y las 301 líneas «X1 ...», iguales;
- el arranque de Hélix: `HELIX-KERNEL: X1.1` a `X1.4: PASS` y `HELIX-KERNEL: PASS` (QEMU sale con 33);
- X1.1: `xterm` y `xeyes`, abiertos con `POST /launch` (`"x11": ":1"` y `":2"`), en sus ventanas con
  su marco (el de `xterm` sin foco, el de `xeyes` con él), en `GET /windows` («XTerm» y «Ojos») y en la
  barra de tareas;
- X1.2: `xterm` escribió `~/x1.txt` con «hola»; `xev` vio los movimientos, el clic y `h`, `o`, `l`, `a`,
  los mismos eventos, en el mismo orden, en los dos;
- X1.3: `xterm` movido por su título (y X11 lo sabe: `xwininfo` dice 332,326), `xeyes` con el foco por
  un clic, y su botón de cerrar: `WM_DELETE_WINDOW`, `xeyes` terminó y su Xwayland con él (queda uno, y
  solo `/tmp/.X11-unix/X1`);
- X1.4: `xwininfo -root -tree` de `:1` tiene la ventana de `xterm` y no la de `xeyes`, y el de `:2` al
  revés; dos Xwayland en marcha.

Los brutos, en [`evidence/x1/arranque/`](evidence/x1/arranque/): lo que dijo `run.sh`, las líneas de los
dos, el SHA-256 de las doce fotos y las fotos 1 y 6 de Hélix.

**Otra vez, con `tanda5` dentro** (2026-11-21, código de `5b8a5d6`: A3, D8, W2, J1 y Z1 juntadas en la
rama de X1): lo mismo. Las seis fotos y las 301 líneas, iguales en Hélix y en Linux; X1.1 a X1.4, sí;
`HELIX-KERNEL: PASS`. Un arranque de antes, con `tanda5` sin Z1, no salió del primer paso en 40 minutos y
se cortó a mano; lo más probable, que el `windows.js` de entonces no mandaba el área de trabajo (el fallo
de J1 que arregló Z1), que los pasos esperan. Los brutos, en
[`evidence/x1/arranque-tanda5/`](evidence/x1/arranque-tanda5/).

Antes, cuatro arranques de desarrollo (que no cuentan): `xterm` sin `pselect6`; Hélix entero con la
barra de tareas a medias en la foto 1; el Linux sin `init` (BusyBox sin su bit de ejecución); y el Linux
sin `devpts`, y luego con los `serial` de `xev` distintos y los 10 píxeles de la foto 1.

Lo que no se ha probado: abrir un programa de X11 desde una sesión de L1 (con `HELIX_DISPLAY_CTL_FD`,
la conexión de control que da el gestor de sesiones), y un programa de X11 que el núcleo no deja
correr (A1, `denied`): el código está, la prueba de arranque usa el modo de prueba de C1.

### W2 · Programas de Windows con ventana

N10 corre programas de consola de Windows con Wine. Faltan los de ventana: Wine sobre `helix-display`
(su driver de Wayland, `winewayland.drv`, o el de X11 sobre X1), con su ventana en el escritorio.

**Cómo se probará** (`kernel/w2.sh`, Hélix y Linux 6.8 con el mismo Wine, el mismo prefijo y la misma
entrada):
- **W2.1 El Bloc de notas.** `notepad.exe` de Wine, desde Inicio, abre su ventana; se escribe «hola»,
  se guarda como `hola.txt` en Documentos, y en la casa de la persona el fichero dice «hola».
- **W2.2 Un programa propio de Win32** (en `windows-check`, compilado con mingw como en N10): una
  ventana con un rectángulo de color y un texto, que dice por su salida el clic y la tecla que
  recibe. Las líneas, iguales en Hélix y en Linux; la foto de su ventana, igual byte a byte.
- **W2.3 Cerrar.** El botón de cerrar del marco le llega como `WM_CLOSE`, el programa termina con 0, y
  no queda ningún proceso de Wine de esa persona salvo `wineserver`, que se va solo.

**Diseño** (fijado el 2026-11-21, antes de construirlo).

*Lo que se miró antes*, en un contenedor de Ubuntu 24.04 con su Wine (9.0~repack-4build3) sobre este
`helix-display`, pintando en un fichero, con la entrada por la FIFO de C1, y leyendo el código de Wine
9.0 (el `wine_9.0~repack.orig.tar.xz` de Ubuntu):
- **El driver de Wayland está en `libwine`**: `x86_64-windows/winewayland.drv` y
  `x86_64-unix/winewayland.so`, con `libwayland-client0`, `libxkbcommon0` y `libxkbregistry0`. No se usa
  si no se pide: la lista de drivers por defecto de Wine 9.0 es `mac,x11` (`programs/explorer/desktop.c`).
  Se elige con la clave `HKCU\Software\Wine\Drivers`, `Graphics` = `wayland`.
- **No arranca sin dos protocolos que `helix-display` no tiene**: `zwp_pointer_constraints_v1` y
  `zwp_relative_pointer_manager_v1` («Wayland compositor doesn't support …», `wayland.c`, y el driver no
  carga). `wl_subcompositor` (de C1) también lo pide. `wp_viewporter` lo usa si está, solo para escalar y
  para la subsuperficie de OpenGL y Vulkan.
- **Con esos dos, funciona**: `notepad.exe` sale en su ventana, recibe el teclado (escribe «hola») y
  Ctrl+S abre «Guardar como» en otra ventana. Se conectan tres procesos de Wine (`explorer.exe`, que
  carga el driver antes que nadie, y el programa entre ellos).
- **Wine dibuja su propio marco**: la superficie es la ventana de Win32 entera, con su barra de título,
  sus botones y sus bordes. No usa `xdg-decoration`, y no manda ni título ni `app_id`. Su barra de título
  pide `xdg_toplevel.move`, sus bordes `resize`, maximizar `set_maximized`, y `xdg_toplevel.close` le llega
  como `SC_CLOSE`, que acaba en `WM_CLOSE`. Con el marco de `helix-display` alrededor salen dos barras de
  título, y la de `helix-display`, vacía.
- **Sin `fonts-wine`** (en Ubuntu es solo una recomendación de `libwine`) los botones del título salen
  como «0 1 r» (falta Marlett) y la letra es DejaVu, no la Tahoma de Wine.
- **Sin las reglas de `xkb-data`** (`/usr/share/X11/xkb/rules/evdev.xml`) Wine no tiene teclado:
  `libxkbregistry` las lee al empezar.
- **Los menús y los avisos** de Wine 9.0 son ventanas de nivel superior como las demás: cada una sale como
  otra `xdg_toplevel`, y `helix-display` la coloca donde coloca las ventanas. Wine no las pone como
  subsuperficies hasta versiones posteriores a la de Ubuntu 24.04.
- **«Guardar como» se abre en la carpeta actual del programa**: en `comdlg32` de Wine 9.0
  (`filedlg.c`, paso 6) la condición va al revés, y con «Documentos» y «Escritorio» existentes acaba en
  la carpeta actual.
- **El nombre de la persona** lo saca Wine de la cuenta de Linux (`USERNAME`, `C:\users\NOMBRE`, y crea
  esa carpeta), pero el registro que hizo `wineboot` dice las carpetas del usuario que lo hizo
  (`TEMP` y las «Shell Folders», en `user.reg`, `system.reg` y `userdef.reg`).

*Las decisiones:*
- **El driver de Wayland, no el de X11.** Basta para W2.1 a W2.3 y no depende de X1, que se construye a
  la vez. El de X11 sobre el Xwayland de X1 colocaría los menús como Wine quiere; queda para cuando
  haga falta, sin tocar nada de esto (otra clave `Graphics`).
- **El marco es el de Wine.** Es el de un programa de Windows, con su título, y es lo que hace su driver;
  el de `helix-display` encima sería un segundo marco, sin título. El botón de cerrar de W2.3 es el de
  la barra de título de Wine. `helix-display` no pone marco a las ventanas de un programa cuyo `.desktop`
  dice que el marco es suyo (abajo).
- **Una conexión al escritorio para cada lanzamiento.** Wine abre varias conexiones, una por proceso con
  ventanas. En la sesión de una persona (L1) el socket de `helix-display` es de la cuenta del sistema, y
  cada programa recibe una sola conexión (`WAYLAND_SOCKET`); con Wine no sirve: los procesos hijos heredan
  la variable, y solo el primero se queda la conexión. Así que `serve.py` hace, para cada programa así,
  un socket que escucha, suyo, en `$XDG_RUNTIME_DIR` (0700), y se lo da a `helix-display` por la conexión
  de control. `helix-display` acepta ahí, y a esos clientes no les pone marco y les da el `app_id` del
  `.desktop` si no dicen el suyo. Sirve igual dentro y fuera de una sesión.
- **El prefijo es de la persona**, en `~/.wine`, y se hace la primera vez desde una plantilla del disco
  sellado, de solo lectura, sin copiar los DLL.

*Lo que se añade:*
- **`helix-display`**:
  - `constraints.rs`: `zwp_pointer_constraints_v1` (versión 1): toma los objetos y no los activa nunca
    (el protocolo lo permite: lo diría con `locked` o `confined`, que no llegan), y el puntero sigue
    siendo de la persona; y `zwp_relative_pointer_manager_v1` (versión 1): `relative_motion` a los
    punteros relativos del cliente que tiene el ratón.
  - `listen.rs`: una orden nueva de la conexión de control, **`listen MARCO APP_ID`**, con el descriptor de
    un socket que escucha (`SCM_RIGHTS`). `MARCO` es `program` (el programa dibuja el suyo) o `helix`;
    `APP_ID`, el de sus ventanas mientras no digan otro, o `-`. Responde `ok` o `error POR QUÉ` (sin
    descriptor, si no escucha, o si esa conexión ya dio uno). Mientras esa conexión de control siga abierta,
    `helix-display` acepta clientes en ese socket; al cerrarla, deja de aceptar (los que ya entraron siguen).
  - En `main.rs`, lo mínimo: los dos globales, sus clases de objeto, el descriptor que llega con una línea
    de control, los sockets de las conexiones de control en el `poll`, y que una `xdg_toplevel` de esos
    clientes vaya sin marco y con ese `app_id`.
- **`serve.py`** (`ui/serve_windows.py`): un `.desktop` con **`X-Helix-Frame=program`** se lanza así: el
  socket `$XDG_RUNTIME_DIR/helix-app-N`, `listen program ID` por una conexión de control propia (en una
  sesión, la que da `helix-session`, como para la barra de tareas), y el programa con
  `WAYLAND_DISPLAY=helix-app-N` y sin `WAYLAND_SOCKET`. Cuando el programa termina, el hilo que lo recoge
  cierra esa conexión y borra el socket. Si `helix-display` no acepta la orden, el programa se lanza como
  hasta ahora.
- **`helix-wine PROGRAMA [ARGUMENTOS...]`** (`/usr/bin/helix-wine`, un guion del `sh` de BusyBox,
  `kernel/helix-wine.sh`), lo que ejecutan los `.desktop`:
  - el prefijo es `~/.wine`. Si no está, o es de otra plantilla (`.helix-template` distinto), lo hace desde
    `/usr/lib/helix/wine-prefix`: `dosdevices` (`c:` a `../drive_c`, `z:` a `/`), las carpetas de `drive_c`
    de verdad y cada fichero un enlace al de la plantilla (en el disco sellado: Wine los lee y carga su
    código desde ahí, nada de la capa escribible), y el registro copiado, con el usuario de la plantilla
    cambiado por el de la persona. «Documentos» de Windows (`C:\users\NOMBRE\Documents`) es un enlace a
    `~/Documentos`. Si cambia la plantilla, rehace los enlaces y deja el registro de la persona;
  - el programa corre en `~/Documentos` (así «Guardar como» empieza ahí, lo mismo que en Windows desde la
    carpeta de la persona), con `WINEPREFIX`, `WINEDEBUG=-all`, y su salida (la del programa y la de Wine)
    a `$XDG_RUNTIME_DIR/helix-wine-NOMBRE.log`, con una última línea `helix-wine: NOMBRE ended with N`.
- **La plantilla del prefijo** (`/usr/lib/helix/wine-prefix`): la hace `lab/wine/prefix.sh` con el mismo
  `wineboot` que el prefijo de N10 (que no cambia): una copia de `/wine/pfx` con la clave `Graphics` puesta
  por el `reg` de Wine, y `.helix-template`. En el disco, todas sus carpetas y solo los ficheros que usan
  las pruebas de W2 (`kernel/w2-prefix.txt`), como hace N10 (`kernel/wine-prefix.txt`).
- **Los ficheros de Wine para las ventanas**: `kernel/w2-files.txt` (SHA-256 y ruta, como
  `wine-files.txt`), lo que abrieron las pruebas de W2 en Linux y no estaba en el árbol de N10, sacado de
  una traza como en N10 (`lab/wine/w2.sh`, con `mintree.py`): `user32`, `gdi32`, `comctl32`, `comdlg32`,
  el driver, las letras... `kernel/wine-tree.sh` los pone en el árbol de Wine. Los paquetes nuevos van en
  `kernel/wine-debs.txt` (`fonts-wine`, `libxkbregistry0` y los de Wayland y `xkb-data`, en las versiones
  de `n13-debs.txt`). La glibc, como siempre, una sola vez.
- **Los dos programas en Inicio** (`kernel/w2-applications/`, en `/usr/share/applications`): «Bloc de
  notas» (`helix-wine notepad.exe`) y «Prueba de Windows» (`helix-wine /w/windows-check.exe window`), los
  dos con `X-Helix-Frame=program`.
- **`windows-check window`**: una ventana de Win32 de 420×300 (`RegisterClassExW`, `CreateWindowExW`),
  que pinta con GDI un rectángulo de color y un texto (Tahoma, la de Wine), y escribe por su salida, una
  línea cada uno: dónde está su área de cliente y su botón de cerrar dentro de la ventana (este, buscado
  con `WM_NCHITTEST`), cada `WM_LBUTTONDOWN` (con el punto), `WM_KEYDOWN` y `WM_CHAR`, y `WM_CLOSE`; con
  `WM_CLOSE` destruye la ventana y termina con 0. `user32` y `gdi32` los carga con `LoadLibraryW` y
  `GetProcAddress` solo en este modo: los casos de N10 siguen con los mismos DLL importados.
- **La personalidad Linux**: lo que pidan las ventanas de Wine y no tenga, como en N10, con W2 en el
  comentario.

*La prueba de arranque* (`kernel/w2.sh`, `w2.py`, `w2-steps.sh`, `w2-init.sh`, `tests_w2.rs` y `ONLY=W2`,
como C1: Hélix con el fichero de arranque `w2.boot` y el Linux 6.8 de Ubuntu con OVMF, los dos con 2 GiB,
el teclado y la tableta virtio y QMP). Los pasos (`w2-steps.sh`), los mismos en los dos, como el usuario
1000 (`helix`), con su casa de `/etc/passwd` (`/wine`):
1. `helix-display` y `serve.py` (sin el quiosco: los criterios son de las ventanas de los programas; lo
   que hace Inicio es `GET /apps` y `POST /launch`, las mismas llamadas); `GET /apps` lista los dos; el
   Bloc de notas con `POST /launch`, hasta que su ventana está en la pantalla. El host escribe «hola» y
   Ctrl+S.
2. Sale «Guardar como»: el host escribe `hola.txt` e Intro.
3. `~/Documentos/hola.txt` dice «hola» (W2.1). El host cierra el Bloc de notas (Alt+F4).
4. «Prueba de Windows» con `POST /launch`, hasta que pinta; la foto. El host hace clic en su área de
   cliente y pulsa `h` (W2.2).
5. El host hace clic en el botón de cerrar de su barra de título: `WM_CLOSE`, termina con 0, y se mira
   que de la persona solo quede `wineserver`, y que luego se va solo (W2.3).

Se comparan todas las líneas «W2 » entre Hélix y Linux, y la foto de la ventana del paso 4, recortada por
donde `helix-display` dice que está, byte a byte. Dónde hacer clic lo calcula `w2.py` de las líneas
«window ... at» de `helix-display` y de las del programa.

*Para probar en el anfitrión*: las pruebas de Rust de `helix-display` (`ctl.rs` con `listen`), y
`kernel/w2-host.sh`: el mismo `helix-display` con el Wine de Ubuntu en un contenedor (la imagen de
`lab/wine/Dockerfile` con `fonts-wine`), la entrada por la FIFO y la pantalla en un fichero, `serve.py`
lanzando los dos programas, y las mismas comprobaciones de W2.1 a W2.3.

*Fuera de W2*: los menús y los avisos de Wine en su sitio (con el driver de X11 sobre X1, o un Wine más
nuevo), el sonido (W1), OpenGL y Vulkan, programas de 32 bits, y el portapapeles con Windows.

**Construida (2026-11-21): `ONLY=W2 RUNS=0 bash kernel/run.sh` pasa.** En su rama, un arranque de Hélix
y uno de Linux 6.8, en la misma máquina emulada:
- **Hélix**: `HELIX-KERNEL: PASS`, con W2.1, W2.2 y W2.3 en PASS (`tests_w2.rs`).
- **`w2.py compare`**: las 47 líneas «W2 ...» de Hélix y las 47 de Linux, iguales; la ventana de la
  prueba (420×300 en 128,128) en la foto 4, igual byte a byte en los dos, con su rectángulo azul y, encima,
  el fondo de `helix-display` (sin marco suyo: el marco es el de Wine). W2.1: «hola» en
  `~/Documentos/hola.txt` (4 bytes). W2.2: `WM_LBUTTONDOWN 50,50`, `WM_KEYDOWN 0x48`, `WM_CHAR 'h'`.
  W2.3: `WM_CLOSE`, `ended with 0`, y de Wine solo quedó `wineserver`, que se fue solo.
- Las fotos y las líneas, en [`evidence/w2/2026-11-21/`](evidence/w2/2026-11-21/). Del lanzamiento del Bloc
  de notas a su ventana en la pantalla (con el prefijo de la persona hecho por primera vez, el servidor de
  Wine y sus servicios), unos 50 s en Hélix y unos 70 s en Linux (no es un criterio; de las horas que dice
  `serve.py`).

Lo que se probó antes, en el anfitrión:
- `bash kernel/w2-host.sh`: las 27 pruebas de Rust de `helix-display` (con `listen`) y 13 de 13
  comprobaciones con el Wine de Ubuntu en un contenedor: Inicio lista los dos, el Bloc de notas sin el
  marco de `helix-display`, su nombre en la barra de tareas («Bloc de notas», por el `app_id` que da el
  socket), «Guardar como», `hola.txt`, Alt+F4, la ventana de la prueba pintada, el clic y la tecla,
  `WM_CLOSE`, nada de Wine después y los sockets borrados.
- `bash kernel/w2-rehearse.sh` (nuevo): los pasos de la prueba de arranque tal cual, sin QEMU, en el árbol
  que lleva el Linux de `w2.sh` (el de N13 y el de Wine que tiene el disco), con la FIFO y el fichero de la
  pantalla (`w2.py rehearse`). Así se vio que el árbol mínimo basta antes del primer arranque.

Lo que cambió al construirlo, y por qué:
- **`select` y `pselect6` sin descriptores duermen** (`linux.rs`). `NtDelayExecution` de Wine duerme así,
  `select(0, NULL, NULL, NULL, &tv)`, una y otra vez hasta su hora; con `ENOSYS` daba vueltas sin dormir.
  En el primer arranque de desarrollo pasaba todo, pero el Bloc de notas salía de 729×546 en Hélix y de
  760×570 en Linux: con la CPU ocupada en esas vueltas, el Bloc de notas preguntaba el tamaño de la
  pantalla antes de que `explorer.exe` lo dijera, y tomaba el de Wine por defecto (1024×768). Con la
  llamada, 760×570 en los dos. Con descriptores sigue dando `ENOSYS` (los programas usan `poll`).
- **El F11 con el que el host dice que mandó la entrada le llega también al programa** (tiene el
  teclado): el paso espera su `WM_KEYDOWN 0x7A`, y así las líneas no dependen de cuándo llega.
- **El registro de la plantilla se copia, no se enlaza**: Wine lo reescribe en su sitio, y con un enlace
  duro la clave `Graphics` pasaba también al prefijo de N10 (`lab/wine/prefix.sh`).
- **La traza de la investigación** (`lab/wine/w2.sh`) no cuenta lo que hacen `serve.py`, los intérpretes y
  BusyBox (el `cp -Rs` de `helix-wine` mira cada fichero de la plantilla): un proceso deja de contar mientras
  su programa es uno de ellos. Lo que Wine alcanza por `dosdevices` y por los enlaces de `~/.wine` se
  traduce a la plantilla. Salieron 83 ficheros y 8 enlaces nuevos para el árbol de Wine (las letras de
  `fonts-wine`, el driver, `comctl32`, `comdlg32`, el Bloc de notas, `libxkbregistry`, `libxml2`, ICU,
  `libstdc++`, `evdev.xml` y la zona `UTC`) y 64 ficheros de la plantilla. El árbol de Wine del disco
  tiene ahora 397 ficheros y 79 enlaces, 292 MiB.
- **El Linux de `w2.sh`** lleva el árbol de N13 sin WebKit ni Mesa (no hay quiosco), para dejarle
  memoria en sus 2 GiB al archivo, a sus ficheros y a Wine (511 MiB sin comprimir); no se probó sin
  quitarlos.

Lo que no se ha probado: la sesión de una persona (L1). Fuera de ella (`w2.sh`, `w2-host.sh`) `serve.py`
habla con `helix-display` por su socket de control; en una sesión, por la conexión que da `helix-session`
(`CTL_FD`), que es directa al mismo socket, así que la orden `listen` llega igual, pero ningún arranque lo
ha recorrido. Tampoco una persona distinta de la de la plantilla (`helix`): `helix-wine` cambia el usuario
del registro (probado en el anfitrión con otra cuenta, no en Hélix).

**Nota** (2026-11-21, en la pasada final; los criterios no cambian). W2 dijo que no por la primera de
sus líneas, la lista de Inicio; todo lo demás era igual. Desde X1, el disco de Hélix lleva también los
`.desktop` de X1 (los ojos, `helix-xeyes`), y el árbol del Linux de `w2.sh` no los llevaba. Ahora sí,
como el disco. En la segunda pasada (`addff10`), W2 entera: sus líneas y la foto de su ventana,
iguales en los dos.

Y, como C1 (2026-11-22, `5b9c302`; no cambia ningún criterio): tras la foto 6 el anfitrión pulsa F12,
y `end` espera esa tecla antes de cerrar nada. Hasta ahora `end` venía nada más decir el arranque
«W2 shot 6», a la vez que la foto: en las pasadas ganó siempre la foto, pero en C1 no.

### O1 · Aplicaciones de GNOME de verdad

Programas de GNOME de Ubuntu, sin tocar, con GTK 4 y libadwaita: el editor de texto
(`gnome-text-editor`) y la calculadora (`gnome-calculator`). Con lo que piden de verdad: un bus de
sesión de D-Bus (el `dbus-daemon` de Ubuntu, de la persona), el portapapeles entre ventanas y con el
escritorio (`wl_data_device` en `helix-display`) y guardar en la casa.

**Cómo se probará** (`kernel/o1.sh`, Hélix y Linux 6.8 con los mismos programas y la misma entrada):
- **O1.1 La calculadora.** `12*34` e Intro con el teclado: su pantalla dice 408; la foto de su ventana,
  igual byte a byte en los dos.
- **O1.2 El editor.** Se escribe «hola», Ctrl+S, el nombre `o1.txt` e Intro: `~/o1.txt` dice «hola».
- **O1.3 El portapapeles.** Ctrl+C del resultado de la calculadora y Ctrl+V en el editor: el editor
  guarda «408»; y de ahí a la nota rápida del escritorio, que lo guarda también.
- **O1.4 El bus es de la persona.** Su socket está en `/tmp/run-<uid>`, de ella y 0700: otra cuenta no
  puede conectarse (`EACCES`), y los dos programas sí.

**Diseño** (fijado el 2026-11-21, antes de construirlo).

*Lo que se miró antes, en un contenedor de Ubuntu 24.04* (Linux como herramienta del ordenador de
desarrollo): `gnome-calculator` 46 y `gnome-text-editor` 46, con GTK 4.14.5 y libadwaita 1.5, sobre el
`helix-display` de C1 sin cambios, con un `dbus-daemon --session` y `dbus-monitor`, `strace` y
`WAYLAND_DEBUG`:
- **Wayland.** Los dos se atan solo a `wl_compositor` 4, `wl_shm`, `wl_seat` 6,
  `wl_data_device_manager` 3, `wl_output` 3, `xdg_wm_base` 2, `wl_subcompositor` y la decoración de KDE.
  Lo demás que GTK 4 conoce (`wp_viewporter`, `wp_fractional_scale`, `xdg_activation`,
  `zwp_text_input_v3`, `wp_cursor_shape`, la selección primaria) es opcional y no les hace falta:
  dibujan su ventana, y la calculadora calcula `12×34 = 408` con el teclado. Las dos piden a la
  decoración de KDE el modo `Client`: dibujan su propia barra (libadwaita), y `helix-display` no les
  pone marco.
- **Lo que falla.** (1) GTK 4 vuelve a hacer un menú sobre la misma superficie («relying on
  remapping», porque `xdg_wm_base` 2 no tiene `reposition`) y `helix-display` echa al programa
  (`get_popup of surface N, which has a role`): pasa con el autocompletado del diálogo de guardar. El
  protocolo deja que una superficie vuelva a tener el papel que ya tuvo. (2) No hay portapapeles. (3)
  Los iconos SVG simbólicos (deshacer, pestaña nueva) salen rotos: falta el cargador SVG de
  gdk-pixbuf (`librsvg2-common`).
- **El bus.** Lo usan los dos: `GApplication` toma su nombre (`org.gnome.Calculator`,
  `org.gnome.TextEditor`); GTK y libadwaita preguntan al portal (`org.freedesktop.portal.Desktop`,
  `Settings.Read`) y GTK al bus de accesibilidad (`org.a11y.Bus`). Sin esos servicios el bus contesta
  `ServiceUnknown` al momento, y siguen.
- **La red.** La calculadora baja al arrancar los cambios de moneda de cuatro sitios (ECB, IMF, UNT,
  BC-TWD) y lo repite cada semana (`refresh-interval`, 604800 s). Con 0 no baja nada. También mira el
  bus del sistema (`/run/dbus/system_bus_socket`, el vigilante de red de GLib), y sin él sigue.
- **El núcleo.** Piden `memfd_create`, `eventfd2`, `clone3` (con alternativa), `inotify_init1`,
  sockets `AF_UNIX` y `AF_NETLINK`, y `SCM_CREDENTIALS` con el primer byte de D-Bus (GDBus);
  `dbus-daemon` pide `SO_PEERCRED`.

*Los programas y sus paquetes.* `kernel/apps/o1.txt`, del formato de `n13-debs.txt`, lo hace
`kernel/o1-debs.sh` como `n13-debs.sh`: en un contenedor, apt instala `gnome-text-editor`,
`gnome-calculator`, `dbus-daemon`, `dbus-bin` (`dbus-send`, para la prueba) y `librsvg2-common`; se
corren los pasos de la prueba con `strace`, y la lista son los dueños de lo que abren, menos los que
ya están en `n13-debs.txt` y los de N6 y N8 (glibc, OpenSSL, coreutils, BusyBox). Lo que generan al
instalarse (los esquemas de GSettings, la caché de los cargadores de gdk-pixbuf) lo hace
`n13-build.sh`, que ya toma las listas de `kernel/apps/`. Los `.desktop` son los de los paquetes
(`org.gnome.Calculator.desktop`, `org.gnome.TextEditor.desktop`): salen en Inicio tal cual, y su
`app_id` (el de `GApplication`) es el nombre de su fichero, así que la barra de tareas los reconoce.

*El bus de sesión, de cada persona.* El `dbus-daemon` de Ubuntu, sin tocar, con su `session.conf`:
- Lo arranca la sesión (`helix-session --session`, L1) antes que `serve.py`: `dbus-daemon --session
  --address=unix:path=/tmp/run-<uid>/bus --nofork --nopidfile --nosyslog`, con `umask` 077, así que
  el socket es de la persona y 0700, dentro de su `XDG_RUNTIME_DIR` (de ella y 0700, de L1). La sesión
  espera a que el socket exista (30 s como mucho), lo vigila como a `serve.py` y al quiosco (otra vez,
  tres veces como mucho) y lo que dice va a su registro (`session.log`).
- `DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/run-<uid>/bus` va en el entorno de todo lo que arranca la
  sesión: `serve.py` y el quiosco, y lo que lanza `serve_windows.py`, que ya pasa su propio entorno a
  los programas de Inicio.
- `helix-session --bus` es lo mismo, solo: prepara `/tmp/run-<uid>` como la sesión y se convierte en
  ese `dbus-daemon` (`execve`). Lo usan la sesión (por el mismo código) y la prueba, que arranca el
  escritorio sin el gestor, como C1.
- Al cerrar la sesión, el `kill(-1, ...)` de L1 lo termina con lo demás de la persona.
- **Sin bus del sistema**: nada de O1 lo necesita de verdad (solo el vigilante de red de GLib, que
  sigue sin él). Ni activación de servicios: no hay `.service` de sesión en el disco.
- **El `machine-id`**: si `dbus-daemon` o GDBus lo piden, uno por arranque en `/tmp` antes que uno
  fijo en el disco sellado, que sería el mismo en todas las máquinas (R9). Se mira al construirlo.

*Lo que piden alrededor, y qué se hace* (va en el entorno de la sesión, con el bus):
- **Accesibilidad (AT-SPI)**: `GTK_A11Y=none`. No hay lector de pantalla en Hélix, ni `at-spi2-core` en
  el disco; un bus de accesibilidad de verdad (otro `dbus-daemon`, el de `at-spi-bus-launcher`) queda
  para después. Sin la variable, GTK 4 avisa una vez y sigue.
- **Portales (`xdg-desktop-portal`)**: ninguno. GTK y libadwaita leen entonces los ajustes de GSettings
  (`org.gnome.desktop.interface`, de `gsettings-desktop-schemas`, ya en el disco), y el diálogo de
  guardar (`GtkFileDialog`) es el propio de GTK, una ventana con padre, que C1 centra sobre él. Un
  portal de ficheros propio de Hélix queda para después.
- **GSettings**: `GSETTINGS_BACKEND=keyfile`, el de GLib: los ajustes de la persona en
  `~/.config/glib-2.0/settings/keyfile`, un fichero de texto suyo. El disco tiene el módulo de dconf
  (`dconf-gsettings-backend`, de N13), pero escribir con él pide `dconf-service` por el bus; el de
  GLib no pide ningún servicio.
- **La red (R9)**: un `override` de los esquemas, `kernel/apps/o1.gschema.override`, pone
  `refresh-interval` de la calculadora a 0: nada sale sin pedirlo. `n13-build.sh` lo copia junto a los
  esquemas antes de compilarlos (una línea), y va también al disco. Además, en Hélix la red está
  apagada hasta que la persona la enciende (R1).
- **GTK 4 pinta con cairo** (`GSK_RENDERER=cairo`): su renderizador de GL pediría EGL y Mesa (con JIT,
  que niega W^X, o con `softpipe`, que interpreta), y sus búferes serían los mismos `wl_shm`.

*El portapapeles: `wl_data_device_manager` 3 en `helix-display`* (en `data.rs`, nuevo, con sus pruebas
en el anfitrión; en `main.rs`, el tipo nuevo de objeto y el reparto de las peticiones):
- **Copiar.** Un programa hace un `wl_data_source`, le dice sus tipos (`offer`, hasta 32 de 255 bytes)
  y lo pone de selección (`wl_data_device.set_selection`). La de antes recibe `cancelled`.
- **Lo que se ofrece.** El programa con el teclado tiene siempre la selección de ahora: al recibir el
  foco (antes de `wl_keyboard.enter`, como Weston y Mutter), al hacer su `wl_data_device`, y cada vez
  que cambia. Por cada `wl_data_device` suyo, un `wl_data_offer` nuevo hecho por el servidor (sus
  números desde 0xff000000, uno tras otro), sus tipos (`offer`) y `selection`; sin selección,
  `selection` vacío. Lo hace con cualquier programa, también con el escritorio, que es un cliente más
  (el quiosco, GTK 3 y WebKit): así pega en la nota rápida.
- **Pegar.** `wl_data_offer.receive(tipo, fd)`: el descriptor va tal cual al dueño de la selección
  (`wl_data_source.send(tipo, fd)`), que escribe en él y lo cierra; `helix-display` no lee ni guarda
  nada de lo copiado. Si la fuente ya no está, cierra el descriptor (el que pega lee vacío).
- **Cuando se va.** Si la fuente se destruye o su programa se va, ya no hay selección, y el programa
  con el teclado recibe `selection` vacío.
- **Arrastrar y soltar**: fuera de O1. `start_drag` contesta `cancelled` a su fuente, y el programa
  deja el arrastre.
- **`helix-display ctl selection`** (una orden más de la conexión de control): pide la selección como
  texto (`text/plain;charset=utf-8`, si no `UTF8_STRING` o `text/plain`) por una tubería, y la
  escribe (4 KiB como mucho, 2 s como mucho), o `none`. Es para quien es la sesión, como las demás
  órdenes: la prueba lee así lo que copió cada programa.

*Lo demás de `helix-display`*:
- **Una superficie vuelve a tener su papel** (`get_popup` y `get_toplevel` sobre una que ya fue menú o
  ventana y ya no lo es): lo que GTK 4 hace al mover un menú sin `reposition`.
- **Los descriptores que van a un programa** (el mapa del teclado, y ahora los de `send`) no se
  pierden si su socket está lleno: hoy `flush` los cierra aunque no hayan salido.
- `xdg_wm_base` sigue en la versión 2: con GTK 4 basta rehacer el menú.

*Guardar en la casa.* `gnome-text-editor` guarda con el diálogo de GTK en la carpeta que le dice
GLib (la de documentos de `user-dirs.dirs`, y si no hay, `$HOME`): `~/o1.txt`, de la persona y con su
`umask` (F1, U1). Nada de O1 cambia permisos.

*La prueba* (`kernel/o1.sh`, `o1.py`, `o1-steps.sh`, `o1-init.sh` y `helix-kernel/src/tests_o1.rs`,
como C1: Hélix con el fichero de arranque `o1.boot`, y el Linux 6.8 de Ubuntu con OVMF, con el árbol
de N13 en su `initramfs` comprimido y `lo` levantado; los dos con 2 GiB, el teclado y la tableta
virtio, QMP y el reloj a una hora fija). Los pasos, los mismos en los dos, como el usuario 1000:
1. `helix-display`, el bus (`helix-session --bus`), `serve.py` y el quiosco en modo de prueba, como
   C1, hasta que el escritorio se asienta; la calculadora, lanzada con `POST /launch`. El host escribe
   `12*34` e Intro. Foto 1 (O1.1). Ctrl+C; `helix-display ctl selection` dice lo que copió: «408».
2. El editor, con `POST /launch`. El host escribe «hola», Ctrl+S, `o1.txt` e Intro. Foto 2;
   `~/o1.txt` dice «hola» (O1.2), y de quién es y sus permisos.
3. El host da el foco a la calculadora con un clic, Ctrl+C, un clic en el editor, Ctrl+A, Ctrl+V y
   Ctrl+S. Foto 3; `~/o1.txt` dice «408» (O1.3).
4. En el editor, Ctrl+A y Ctrl+C; un clic en la nota rápida y Ctrl+V. Foto 4; la nota guardada en la
   carpeta de estado de `serve.py` dice «408» (O1.3).
5. El bus (O1.4): el dueño y los permisos de `/tmp/run-1000` y de su socket; `dbus-send` pregunta al
   bus por sus nombres, y están `org.gnome.Calculator` y `org.gnome.TextEditor`, de 1000
   (`GetConnectionUnixUser`); y `ana` (1001) intenta conectarse a ese socket: `EACCES`. En Hélix
   entra como ana con `linux-check entra` (U1); en Linux, el `init` lo hace con `su`.
- **Para que las fotos puedan ser iguales**: el cursor de texto de GTK no parpadea (`cursor-blink`
  falso en los ajustes de la casa de prueba, como el modo de prueba del escritorio), y cada foto
  espera a que la pantalla se quede quieta.
- **Se compara**: las cuatro fotos, byte a byte, entre Hélix y Linux, y todas las líneas «O1 ...».
- **En el anfitrión, antes**: `kernel/o1-host.sh` (como `c1-host.sh`): las pruebas de Rust de
  `helix-display` (las de `data.rs` también), y `helix-display` con los dos programas, el bus y una
  ventana de GTK 3 en un contenedor, con la entrada por la FIFO: copiar y pegar entre ellos en los dos
  sentidos, guardar, el menú del autocompletado, y que nada salga a la red.
- `ONLY=O1` en `run.sh`, con `O1_TIMEOUT`.

*Fuera de O1*: arrastrar y soltar, la selección primaria (el botón del medio), los métodos de entrada
(`text_input`), la escala fraccionaria, `xdg_activation`, el bus de accesibilidad, los portales, los
programas en español (sus traducciones están en los paquetes de idioma, no en los suyos), y otros
programas de GNOME.

**Nota** (2026-11-21, al construirlo en el anfitrión y antes de arrancarlo en QEMU; los criterios no
cambian). Lo que salió distinto del diseño:
- **El socket del bus**: `dbus-daemon` lo deja en 0777 aunque el `umask` sea 077 (libdbus lo abre a
  todos a propósito). La carpeta, de la persona y 0700, ya deja fuera a todos; además la sesión lo
  cierra a 0700 en cuanto contesta (`bus.rs`).
- **Si el bus se cae tres veces**, la sesión sigue sin él: el escritorio no lo necesita, y cerrar la
  sesión por eso sería peor.
- **`NO_AT_BRIDGE=1`** también, para GTK 3: con el bus, el quiosco buscaba el de accesibilidad.
- **Sin selección, solo se le dice al que tenía una** (`selection` vacío), como Weston: un programa
  que nunca vio una no oye nada nuevo, y `wev` escribe en N12 y C1 lo mismo que antes.
- **La calculadora no toma nombre en el bus** (`GApplication` con `NON_UNIQUE`); el editor sí. La prueba
  mira las conexiones: de cada una, su proceso y su usuario, como los sabe el bus
  (`GetConnectionUnixProcessID` y `GetConnectionUnixUser`, de `SO_PEERCRED`).
- **Las teclas con que el host dice que acabó**: Bloq Despl y Pausa, no F11 y F12 como C1: F11 pone el
  editor a pantalla completa.
- **La lista de paquetes**: sin las carpetas abiertas (`dbus-daemon` abre `/usr/share/dbus-1/services`
  y GTK `/usr/share/icons`, que son de todos los paquetes con algo dentro), sin los ficheros de
  activación de lo que el contenedor tenía instalado (los de systemd o dconf, que `dbus-daemon` lee
  todos), con los dueños de los esquemas (`libgtk-4-common`: el diálogo de guardar pide
  `org.gtk.gtk4.Settings.FileChooser`, y GLib para el programa si no está; lo mismo que le pasó a N13),
  y sin el corrector (aspell y hunspell: no hay diccionarios en el disco, y el editor sigue sin él).
- **`n13-build.sh` pregunta por los cargadores de gdk-pixbuf con las bibliotecas del árbol**
  (`LD_LIBRARY_PATH`): el de SVG necesita librsvg, que solo está en el árbol. Con los paquetes de N13,
  la caché sale igual que antes.
- **En el anfitrión** (`kernel/o1-host.sh`): 33 pruebas de Rust de `helix-display` (6 de `data.rs`), y
  10 de 10 comprobaciones con los programas de verdad: el bus de `helix-session --bus` (la carpeta y
  el socket, de 1000 y 0700), la calculadora (12×34, y su copia dice 408), el editor guarda `~/o1.txt`
  con el diálogo y su autocompletado, de la calculadora al editor, del editor a una ventana de GTK 3 y
  de vuelta, los dos programas en el bus, nada sale a la red (`strace` de la calculadora, sin un solo
  `connect` de `AF_INET`), y ningún cliente echado.

**Construida en su rama** (2026-11-21):
- **`helix-display`**: `data.rs` (el portapapeles y `ctl selection`, con sus pruebas); en `main.rs`,
  el tipo `wl_data_offer`, el reparto de las peticiones de los cuatro objetos, un menú hecho otra vez
  sobre su superficie y los descriptores que esperan con sus bytes si el socket está lleno; en
  `seat.rs`, la selección antes de `wl_keyboard.enter`.
- **`helix-session`**: `bus.rs` (el bus de la persona, y `--bus`); en `main.rs`, arrancarlo y
  vigilarlo en la sesión, su dirección y lo demás del entorno de GNOME, y la carpeta de la persona
  en una función que usan los dos.
- **Los programas**: `kernel/apps/o1.txt` (30 paquetes, de `kernel/o1-debs.sh`) y
  `kernel/apps/o1.gschema.override`; en `n13-build.sh`, el `override` junto a los esquemas y los
  cargadores de gdk-pixbuf con las bibliotecas del árbol; en `run.sh`, los pasos en el disco,
  `ONLY=O1`, `O1_TIMEOUT`, `O1_HELIX_ONLY`, `O1_MEMORY` y rehacer `generated.tar` si cambia un
  `override`.
- **La prueba**: `kernel/o1.sh`, `o1.py`, `o1-steps.sh`, `o1-init.sh`, `tests_o1.rs` y su entrada en
  `tests.rs`; y en el anfitrión `kernel/o1-host.sh` y `o1-host.py`.
- **En el núcleo no hizo falta nada nuevo**: lo que pidieron y no hay (`rseq`, `clone3`,
  `inotify_init1`, `mremap`, `capget`, `pidfd_open`, `sendfile`) tiene alternativa, y siguen sin ello.
  `dbus-daemon` avisa de que no tiene inotify (no ve si cambian sus ficheros de configuración), y
  GLib no vigila ficheros.
- **Un arranque de desarrollo de Hélix solo** (`ONLY=O1 RUNS=0 O1_HELIX_ONLY=1`, que no cuenta): los
  pasos enteros, y el núcleo dice PASS de O1.1 a O1.4 por su cuenta: la calculadora calcula 408 y lo
  copia, el editor guarda `~/o1.txt` («hola», de helix y 644), luego «408», la nota rápida guarda
  «408», la carpeta y el socket del bus son de helix y 0700, los dos programas están en el bus como
  1000, y ana recibe `EACCES`.
- **La primera pasada de `kernel/o1.sh`** (`ONLY=O1 RUNS=0`, 2026-11-21): el arranque de Hélix,
  PASS de O1.1 a O1.4 otra vez (QEMU salió con 33). El Linux no arrancó («No working init found»:
  BusyBox llegaba sin permiso de ejecutar por la carpeta de Windows; ahora `o1.sh` lo pone, y el host
  deja de esperar si Linux se para). Repetido solo el de Linux (`O1_LINUX_ONLY=1`) contra ese arranque
  de Hélix: las 67 líneas «O1 ...» iguales; las fotos 1, 3 y 4 iguales byte a byte; la 2 no, por 198
  píxeles: una raya de 2 píxeles bajo la barra del editor, la que enseña mientras guarda, que en Linux
  aún estaba 15 s después de guardar (en un contenedor se va en 2 s). Así que O1.1, O1.3 y O1.4 se
  cumplieron entre los dos, y O1.2 no, por su foto. Desde entonces cada foto espera a que la pantalla
  se quede quieta (dos iguales a 10 s, como dice el diseño) y los pasos esperan 30 s más tras guardar.
- **La segunda pasada** (completa, Hélix y Linux): Hélix, PASS de O1.1 a O1.4 por su cuenta; las 67
  líneas, iguales; las fotos 1 y 4 iguales, la 2 y la 3 no, por la misma raya, quieta: en Linux la
  barra no se fue. En un contenedor, con las animaciones de GTK apagadas, la barra se queda siempre:
  el editor la quita al acabar su animación. Así que la prueba apaga las animaciones
  (`enable-animations` falso, junto a `cursor-blink`, en los ajustes de la casa de prueba, como el modo
  de prueba del escritorio para sus animaciones): lo mismo en los dos sistemas, sin depender del
  momento.
- **La tercera pasada** (completa, tras juntar Z1): Hélix, PASS de O1.1 a O1.4; las 67 líneas,
  iguales; las fotos 1, 2 y 4 iguales byte a byte, la 3 no, otra vez solo por la barra: con las
  animaciones apagadas, la barra ya no se va, pero sale o no según tarde el guardado (en Hélix salió
  tras guardar la segunda vez y estaba en la foto 3; en Linux salió más tarde, y estaba en la 4, como
  en Hélix). Es del editor bajo emulación, no de un sistema: en las tres pasadas se ha visto de las dos
  maneras en cada uno.

**Nota** (2026-11-21, antes de la última pasada; los criterios no cambian). O1.1 pide la foto de la
calculadora igual byte a byte, y así se compara la foto 1. O1.2 y O1.3 no piden fotos: piden lo que
guardan el editor y la nota, y eso lo dicen las líneas. Las fotos 2 a 4 se siguen comparando byte a
byte, y si difieren, `o1.py` mira si todo lo distinto cae en la barra del editor (las 8 filas bajo su
cabecera, de lado a lado de su ventana); si es así, cuentan como iguales y se dice cuántos píxeles
de la barra eran distintos. Con lo guardado de la segunda y la tercera pasada, así sale todo igual
fuera de la barra.

**La prueba pasa** (2026-11-21, `ONLY=O1 RUNS=0 bash kernel/run.sh`, con `tanda5` en 9bbd426 junta:
Z1, X1, W2, J1, A3 y D8). Lo que dijo:
- Hélix: `HELIX-KERNEL: O1.1` a `O1.4` PASS, `HELIX-KERNEL: PASS`, QEMU salió con 33.
- La comparación: las 67 líneas «O1 ...» de Hélix y las 67 de Linux, iguales; **las cuatro fotos,
  iguales byte a byte** (esta vez sin la barra del editor en ninguna), y O1.1, O1.2, O1.3 y O1.4, sí.
- Las fotos (de Hélix; las de Linux son los mismos bytes), sus SHA-256, las líneas de los dos y lo
  que dijo `run.sh`, en [`evidence/o1/2026-11-21/`](evidence/o1/2026-11-21/). Lo que los programas
  pidieron al núcleo y no hay, en `helix-enosys.txt`: `rseq`, `clone3`, `inotify_init1` e
  `inotify_init`, `mremap`, `sendfile`, `pidfd_open` y `capget`; todas con alternativa.

Lo que queda: su tanda (las tres pasadas seguidas que la cumplen); un bus de accesibilidad y portales
de verdad; arrastrar y soltar, y la selección primaria; inotify en el núcleo (para que `dbus-daemon` y
GLib vean los cambios de ficheros); y los programas en español (sus traducciones, de los paquetes de
idioma). El cambio de `helix-session` (el bus en cada sesión) no lo prueba O1, que arranca el
escritorio sin el gestor: lo usa `--bus`, con el mismo código, y la sesión entera la prueba L1.

### J1 · El navegador de Hélix

Un navegador propio, en C, con GTK 3 y la misma WebKitGTK que ya corre el escritorio: barra de
direcciones, pestañas, atrás y adelante, descargas a `~/Descargas`, y nada que salga sin que se pida
(R9: sin telemetría, sin servicios de terceros por defecto). Por la red de R1, con HTTPS de verdad
(GnuTLS por glib-networking, con las autoridades de `ca-certificates`).

**Cómo se probará** (`kernel/j1.sh`, con un servidor HTTPS fuera de la máquina emulada, en el
contenedor, y su autoridad de prueba en el almacén de Hélix; Hélix y Linux 6.8):
- **J1.1 Una página.** Abre `https://helix-prueba.lan/`: el título de la ventana es el de la página, y
  la foto del contenido es igual byte a byte en los dos.
- **J1.2 Navegar.** Un enlace con el ratón, Atrás y Adelante: los títulos, en orden, los mismos en los
  dos; una descarga deja el fichero en `~/Descargas` con su SHA-256.
- **J1.3 Un certificado malo** (de otro nombre, o caducado): la página de aviso, y nada de la página se
  carga (el servidor no recibe la petición HTTP).
- **J1.4 Sin red, nada.** Con la red sin aprobar (R1), «Sin conexión», y en la captura de QEMU ninguna
  trama del navegador; nada sale al arrancarlo ni con la página en blanco, ni con la red encendida.

**Diseño** (fijado el 2026-11-21, antes de construirlo):

*El programa.* `helix-web`, en C, en `kernel/helix-web/web.c`, con GTK 3 y la WebKitGTK 4.1 de Ubuntu
(la 2.52.6 de `n13-debs.txt`, la misma del quiosco): lo que N13 probó que corre en Hélix. Ni GTK 4 ni
Epiphany. Se compila donde el quiosco, en `kernel/n13-build.sh` (`gcc -Wall -Wextra -Werror` en un
contenedor de Ubuntu), y `n13-tree.sh` lo pone en `/usr/bin/helix-web`, con su
`/usr/share/applications/helix-web.desktop` («Navegador», `Exec=helix-web %U`, `TryExec`) y su icono
(un globo en SVG, el mismo dibujo que el de `ui/icons.js`). Su `app_id` es `helix-web`
(`g_set_prgname` antes de `gtk_init`), así que `serve_windows.py` lo reconoce por su `.desktop`.
`helix-web [URL...]` abre cada dirección en una pestaña; sin ninguna, la página de inicio.

*La ventana*, de arriba abajo:
- una barra con Atrás, Adelante y Recargar (texto: «←», «→» y «↻», de la DejaVu del disco: no hay
  `librsvg`, y los iconos simbólicos de Adwaita son SVG), una etiqueta del cifrado («Cifrada», «Sin
  cifrar» o nada) y la barra de direcciones;
- las pestañas (`GtkNotebook`, siempre a la vista), cada una con su título cortado y su «×», y un
  «+» para abrir otra;
- la página;
- una línea de estado, siempre de la misma altura (para que la página no cambie de tamaño): el
  destino del enlace bajo el ratón, las descargas y lo que se negó.

El título de la ventana es el de la página de la pestaña de delante («Navegador» si no tiene). Teclas:
Ctrl+L (la barra), Ctrl+T y Ctrl+W (abrir y cerrar pestaña; cerrar la última cierra la ventana),
Ctrl+R y F5 (recargar), Alt+← y Alt+→, Ctrl+Tab y Ctrl+Mayús+Tab, y Esc en la barra (vuelve a la
dirección de la página). F11 y F12 no hacen nada (las pruebas las usan de marca).

*La barra de direcciones.* Lo escrito es una dirección si empieza por `http://` o `https://`, o si no
tiene espacios y tiene un punto o es `localhost` (entonces va delante `https://`: HTTPS por defecto).
Si no, es una búsqueda **solo si la persona eligió un buscador**: una línea en
`~/.config/helix-web/search`, una dirección con `%s` (R9: ninguno por defecto). Sin buscador, la
línea de estado dice «No hay buscador: escribe una dirección» y no sale nada. Al abrir, el teclado
pasa a la página.

*Qué se abre.* Solo `http`, `https`, `about`, `data` y `blob` (`decide-policy`); `file:`, `mailto:` y
los demás se niegan y la línea de estado lo dice. Las ventanas nuevas que pide una página
(`target=_blank`, `window.open` tras un clic) son pestañas nuevas (`create`, con la vista
relacionada); `window.close()` cierra su pestaña.

*Nada sale sin pedirlo* (R9, y la regla de N13 de no dar páginas escribibles y ejecutables):
- **JavaScript sí, JIT no**: `helix-web` pone `JSC_useJIT=0` en su entorno antes de crear su contexto
  (los procesos de WebKit lo heredan), siempre, venga de donde venga; y la pintura en la CPU
  (`hardware-acceleration-policy` NEVER, `WEBKIT_DISABLE_DMABUF_RENDERER=1`,
  `WEBKIT_SKIA_ENABLE_CPU_RENDERING=1`, `GALLIUM_DRIVER=softpipe` y `DRAW_USE_LLVM=0`), como el quiosco.
- **Los datos de las webs no se guardan**: el contexto lleva un `WebKitWebsiteDataManager` efímero
  (cookies, almacenamiento, caché e IndexedDB en la memoria, y se van al cerrar). Solo si la persona
  lo elige (existe `~/.config/helix-web/keep`) se guardan, en `~/.local/share/helix-web` y
  `~/.cache/helix-web`. Cookies de terceros, nunca (`NO_THIRD_PARTY`).
- **Sin proxy automático**: `WEBKIT_NETWORK_PROXY_MODE_NO_PROXY`. Así ni GNOME ni libproxy buscan un
  WPAD (que serían preguntas al DNS que nadie pidió).
- **Sin nada especulativo**: fuera `LinkDNSPrefetch`, `LinkPreconnect`, `LinkPreconnectEarlyHints`,
  `SpeculationRulesPrefetch` y `LinkPrefetch` (las *features* de WebKit), `enable-dns-prefetching` y
  la auditoría de enlaces (`<a ping>`, `enable-hyperlink-auditing`), y `PrivateClickMeasurement` (que
  manda informes de anuncios). Ni base de iconos de las webs (no se llama a
  `set_favicon_database_directory`), ni corrector, ni herramientas de desarrollo. WebKitGTK no trae
  «navegación segura» ni ningún otro servicio de fuera: no hay nada que apagar ahí, y no se añade.
- **Lo que pide una página** (cámara y micrófono, ubicación, avisos, el portapapeles, el puntero,
  instalar códecs...): no, siempre (`permission-request` niega), y la línea de estado dice qué pidió y
  qué web. WebRTC, `getUserMedia`, el audio y el vídeo (`enable-media`, `enable-mediasource`,
  `enable-webaudio`, `enable-encrypted-media`) y WebGL, apagados: Hélix no tiene GStreamer con
  plugins ni GPU, y así nada los arranca.
- **Al arrancar no sale nada**: la página de inicio es un HTML del propio programa
  (`load_html`, sin nada de fuera), y no se pide nada hasta que la persona abre una dirección.

*HTTPS.* WebKit habla TLS con GnuTLS por glib-networking (`libgiognutls.so`, ya en el disco), y
GnuTLS se fía de `/etc/ssl/certs/ca-certificates.crt`. Ese fichero no está en ningún paquete: lo hace
el `postinst` de `ca-certificates` (`update-ca-certificates`). `kernel/apps/j1.txt` trae
`ca-certificates` (20260816ubuntu0.24.04.2, el único paquete nuevo), y `n13-build.sh` hace el fichero
como lo haría él: las autoridades de `/usr/share/ca-certificates` en el orden de
`/etc/ca-certificates.conf` (que también hace), y lo deja en `generated.tar` como lo demás que hacen
los paquetes al instalarse.

*Un certificado malo.* La política de WebKit es la de por defecto, fallar (`WEBKIT_TLS_ERRORS_POLICY_FAIL`).
Con `load-failed-with-tls-errors`, `helix-web` enseña su página de aviso con
`load_alternate_html` (título «Conexión no segura»): el nombre, qué pasa con el certificado en
palabras («es de otro nombre», «caducó el ...», «aún no vale», «no lo firma ninguna autoridad que
conozcas», «revocado», «inseguro»), para quién es y quién lo firma, sus fechas y su huella SHA-256. La
conexión ya se cortó en el saludo de TLS: no se manda ni un byte de HTTP. **No hay botón de
«continuar de todos modos».** Seguir solo lo decide la persona, fuera de la página (una web no puede
pulsar por ella ni escribir en su casa), con dos ficheros suyos:
- `~/.config/helix-web/anchors.pem`: autoridades de las que se fía ella, además de las del sistema.
  Con un fallo, `helix-web` verifica la cadena otra vez contra ellas (`g_tls_database_verify_chain` de
  un `GTlsFileDatabase`, el mismo GnuTLS, con el nombre y las fechas). Si con ellas no queda ningún
  error, permite ese certificado para ese nombre (`webkit_web_context_allow_tls_certificate_for_host`)
  y carga otra vez; si queda alguno (de otro nombre, caducado), la página de aviso dice ese. La
  etiqueta del cifrado dice entonces «Cifrada (tu autoridad)».
- `~/.config/helix-web/exceptions`: líneas `NOMBRE HUELLA`: ese certificado exacto para ese nombre,
  tenga los errores que tenga. Es la decisión explícita de seguir: la página de aviso dice la línea
  exacta que habría que añadir, y cómo. Etiqueta: «Excepción tuya».

El almacén del sistema no cambia nunca (está en el disco sellado). Un certificado permitido lo es
para esa sesión del programa, y solo ese (WebKit compara el certificado entero), y nunca dos veces
seguidas el mismo intento (si vuelve a fallar, la página de aviso).

*Sin conexión.* Antes de abrir una dirección de fuera (que no sea `localhost` ni 127.0.0.0/8),
`helix-web` mira si hay red, como cualquier programa la ve (R1): una ruta por defecto en
`/proc/net/route`. Si no hay, enseña «Sin conexión» (su página, con `load_alternate_html`): «La red
está apagada. Enciéndela en Ajustes › Red; lo apruebas tú con Ctrl+Alt+H.», y no pide nada, ni al
DNS. Si la carga falla después por la red (el nombre no se encuentra, no hay ruta, se rechaza), otra
página dice qué pasó. No se pregunta a nadie si hay red de verdad (ninguna «comprobación de portal
cautivo»).

*Descargas.* Una respuesta que es un adjunto (`Content-Disposition: attachment`) o de un tipo que
WebKit no enseña pasa a descarga (`decide-policy`). Va a `~/Descargas` (se crea, 0700), con el
nombre que sugiere la web limpio de rutas (sin `/`, sin empezar por `.`), y si ya existe, «nombre
(2).ext». La línea de estado dice el progreso y «Descargado en Descargas: nombre».

*Lo que escribe*, una línea `helix-web: ...` por cosa, en su salida y, si existe la variable
`HELIX_WEB_LOG`, también en ese fichero (porque `serve.py` lanza los programas sin salida): `ready`,
`loading`, `loaded: URI | TÍTULO`, `title`, `offline`, `failed`, `tls error: URI: ...`, `tls: allowed
...`, `download started|finished|failed`, `denied`, `refused`. En **modo de prueba**
(`HELIX_WEB_TEST=1`, como `HELIX_DESKTOP_TEST` del quiosco): Skia en un hilo
(`WEBKIT_SKIA_CPU_PAINTING_THREADS=0`), el cursor de texto sin parpadear y sin animaciones de GTK;
dice dónde están sus botones, su barra y la página dentro de su ventana (`geometry: ...`); y con
`SIGUSR1`, tras dos `requestAnimationFrame` de la página de delante, dice `settled: TÍTULO`, para que
dos fotos puedan ser iguales.

*El escritorio.* El globo de la barra de tareas (la app «Navegador» de `ui/apps.js`, que hoy solo dice
que aún no existe) abre `helix-web` por `POST /launch` cuando `GET /apps` lo lista y se puede lanzar
(`ui/windows.js` lo sabe); si no, lo de siempre. En Inicio sale además en «Programas de este equipo»
por su `.desktop`, como cualquier programa (C1).

*Fuera de J1*: aislar cada web en su propio perfil del núcleo (mejora 10) y el `bubblewrap` de WebKit
(no hay), extensiones, marcadores e historial guardado, imprimir, pantalla completa de vídeo, WebRTC,
contraseñas, varias ventanas (cada `helix-web` es una), y que el escritorio le pase direcciones.

**Cómo se prueba, en detalle** (`kernel/j1.sh`, `j1.py`, `j1-steps.sh`, `j1-init.sh` y
`helix-kernel/src/tests_j1.rs`, con el fichero de arranque `j1.boot`; `ONLY=J1 RUNS=0 bash kernel/run.sh`):
- **La máquina de fuera**, en el contenedor (`j1.py serve`), por la red de usuario de QEMU con
  `virtio-net` (la misma MAC que N15), y todo lo del cable grabado (`filter-dump`):
  - HTTPS en 10.0.2.2 (el contenedor): el puerto 443 con un certificado bueno para
    `helix-prueba.lan`; el 8443 con uno de otro nombre (`otro-nombre.lan`); el 9443 con uno de
    `helix-prueba.lan` caducado (2024-2025). Los tres de ECDSA P-256 y firmados por una autoridad de
    prueba. Dice cada saludo de TLS (bien o cortado, y cómo) y cada petición HTTP, por puerto;
  - el DNS: la red de R1 da el de QEMU (10.0.2.3), que QEMU pasa al DNS del contenedor. `j1.sh` hace
    que el del contenedor sea el suyo (su `/etc/resolv.conf`, `nameserver 127.0.0.1`, solo durante la
    prueba) y `j1.py` contesta en 127.0.0.1:53 como el de N15 (`helix-prueba.lan` es 10.0.2.2; lo demás,
    NXDOMAIN), y apunta cada pregunta;
  - las páginas: `/` («Hélix: página de prueba»), con un enlace «Siguiente» a `/segunda` en un sitio
    fijo (y con `ping`, que no debe llegar nunca), y `/segunda` («Hélix: segunda página») con el enlace
    a `/descarga`, 256 KiB fijos (`helix-prueba.bin`, adjunto, su SHA-256 conocido).
- **La autoridad de prueba**: `kernel/j1-pki.sh` la hace con `openssl` en el contenedor que hace el
  disco, una vez (caché en `kernel/out/j1/pki`), con los tres certificados. Solo la autoridad va al
  disco, en `/usr/share/helix/j1/ca.pem`, y no la usa nadie: el sistema no se fía de ella. En la
  prueba, la persona (los pasos) la pone en su `~/.config/helix-web/anchors.pem`: así es
  «su autoridad de prueba en el almacén de Hélix», el suyo, sin tocar el disco sellado.
- **Los pasos** (`j1-steps.sh`, los mismos en los dos, como el usuario 1000, como `c1-steps.sh`, con la
  hora de QEMU fija): `helix-display` y `serve.py` (sin el quiosco: la página del escritorio tarda
  minutos en pintarse bajo emulación, y no es lo que se mide), y `helix-web` lanzado por
  `POST /launch {"id": "helix-web"}`, como Inicio. El anfitrión (`j1.py inject`) hace la foto
  N cuando el arranque dice «J1 shot N» y manda la entrada siguiente con el teclado y la tableta de
  QMP, y F11 (F12 la última) para decir que acabó; dónde hacer clic lo saca de la línea «window
  helix-web at» de `helix-display` y de las líneas `geometry` de `helix-web`:
  1. `start`: la página de inicio, con la red sin aprobar (foto 1). Entrada: Ctrl+L,
     `https://helix-prueba.lan/` e Intro.
  2. `offline`: «Sin conexión» (foto 2). Entonces, en Hélix, el arranque propone `network on` y la
     persona (QMP) lo aprueba con Ctrl+Alt+H, A y Esc; en Linux, el `init` levanta `eth0` con el
     `udhcpc` de BusyBox. Los dos, hasta tener dirección.
  3. `blank`: se cierra `helix-web` (`helix-display ctl close`) y se abre otra vez, con la red
     encendida: 15 s con la página de inicio, entre dos marcas (foto 3). Entrada: Ctrl+L, la
     dirección e Intro.
  4. `page`: la página cargada; el título de la ventana, de `helix-display ctl list` y de
     `GET /windows` (foto 4: J1.1). Entrada: un clic en «Siguiente».
  5. `link`, foto 5; entrada: un clic en Atrás. 6. `back`, foto 6; un clic en Adelante.
  7. `forward`, foto 7; un clic en el enlace de la descarga.
  8. `download`: el fichero de `~/Descargas` y su `sha256sum` (foto 8). Entrada: Ctrl+L,
     `https://helix-prueba.lan:8443/` e Intro.
  9. `wrongname`: el aviso (foto 9). Entrada: Ctrl+L, `https://helix-prueba.lan:9443/` e Intro.
  10. `expired`: el aviso (foto 10). 11. `end`: se cierra todo.

  Después de cada clic, el ratón va a un sitio neutro, para que nada quede iluminado bajo él.
- **Linux**: el 6.8 de Ubuntu con OVMF (`j1-init.sh`), con el árbol de N13 (que ya lleva `helix-web`) y
  los ficheros de J1, `virtio_input`, `lo` levantado y el `initramfs` comprimido con `gzip`; la misma
  red, la misma captura, la misma hora, la misma entrada.
- **Lo que se juzga** (`j1.py judge`), una línea «J1 J1.n ...: PASS|FAIL» cada uno:
  - J1.1: el título que dice `helix-web` y la ventana de `helix-display` es «Hélix: página de prueba»
    en los dos, y la foto 4, recortada a la página (las líneas `geometry`), igual byte a byte; se dice
    también si la pantalla entera es igual;
  - J1.2: los títulos de los pasos 4 a 7, en orden (página de prueba, segunda, página de prueba,
    segunda), los mismos en los dos; la descarga en `~/Descargas/helix-prueba.bin` con el SHA-256 de lo
    servido, en los dos;
  - J1.3: los pasos 9 y 10 dicen el aviso (de otro nombre; caducado), el título de la ventana es
    «Conexión no segura», y los puertos 8443 y 9443 recibieron un saludo de TLS cortado y **ninguna**
    petición HTTP; las fotos 9 y 10, recortadas, iguales en los dos;
  - J1.4, en la captura de Hélix: desde que corre su núcleo hasta que la persona aprueba la red, ni una
    trama (y el núcleo lo confirma: la tarjeta no mandó nada); entre las dos marcas del paso 3, solo
    DHCP y ARP de la pila, nada del navegador; y en toda la prueba, del navegador solo el DNS de
    `helix-prueba.lan` y TCP a 10.0.2.2:443, 8443 y 9443. Además el DNS de fuera no oyó ningún otro
    nombre, y el servidor nunca recibió el `ping` del enlace. La de Linux se dice, sin juzgar.
  - Las líneas «J1 ...» de los pasos, iguales en los dos (salvo lo que no se compara, `J1-…`).
- **En el anfitrión, antes**: `helix-web` en un contenedor de Ubuntu contra los mismos servidores y
  `helix-display` (como `c1-host.sh`), en `kernel/j1-host.sh`.

**Nota** (2026-11-21, al construirlo, antes de la prueba de arranque): en WebKitGTK 2.52
`enable-hyperlink-auditing` está obsoleto y **no hace nada** («is deprecated and does nothing», dice
al ponerlo): en `kernel/j1-host.sh`, el clic en «Siguiente» mandó `POST /ping` al servidor. Así que
los `ping` no se apagan con ese ajuste, sino con una regla de contenido de WebKit
(`WebKitUserContentFilter`, `{"trigger": {"url-filter": ".*", "resource-type": ["ping"]},
"action": {"type": "block"}}`), que para también los *beacons* (`navigator.sendBeacon`, del mismo
tipo). Se compila al arrancar en la carpeta de la sesión (`$XDG_RUNTIME_DIR/helix-web`) y, si no se
puede, `helix-web` no arranca: sin ella saldría lo que nadie pidió. Con la regla, el servidor ya no
recibió ningún `ping`. El criterio no cambia.

**Construida en su rama** (2026-11-21):
- `kernel/helix-web/web.c` (unas 1300 líneas de C), con su `helix-web.desktop` y su icono; lo compila
  `n13-build.sh` y lo instala `n13-tree.sh`. `kernel/apps/j1.txt` trae `ca-certificates`, y
  `n13-build.sh` hace con él `/etc/ssl/certs/ca-certificates.crt` (120 autoridades).
- La prueba: `kernel/j1.sh`, `j1.py`, `j1-steps.sh`, `j1-init.sh`, `j1-pki.sh`, `tests_j1.rs` y
  `ONLY=J1` en `run.sh`. En el anfitrión, `kernel/j1-host.sh` y `j1-host.py`.
- En `ui/`, el globo abre `helix-web` (`windows.js`, `launchNative`; en `apps.js`, `native`; en
  `shell.js`, dos líneas de `openApp`).

Lo que cambió al construirlo, además de la nota de arriba:
- **«loaded» lleva el título cuando llega**: WebKit da el título de la página después de acabar la
  carga, así que `helix-web` dice la línea `loaded: URI | TÍTULO` cuando tiene las dos cosas. Una
  carga que falla de cualquier forma (también la que se convierte en descarga) no es una página
  cargada.
- **El servidor de fuera guardaba su registro desde dos hilos a la vez** y perdía el fichero; el hilo
  que lo perdía cortaba su conexión, y en el anfitrión eso rompió la carga de `/segunda`. Ahora
  guarda uno a la vez.
- **Lo que comparan los pasos**: de `GET /apps`, solo la entrada de `helix-web` (el disco lleva otros
  `.desktop` de otras piezas que el árbol de Linux no tiene); de `helix-display`, ni las teclas (en
  Hélix, el Ctrl+Alt+H de la persona le llega a medias) ni el número de dispositivos de entrada.
- **`setxattr`** lo pide el proceso de red de WebKit al guardar una descarga (el origen, en
  `user.xdg.origin.url`) y Hélix da `ENOSYS`; WebKit sigue sin él y la descarga queda igual.
- **El `initramfs` de Linux no se abría** («Initramfs unpacking failed: malformed archive»): `n13.py
  cpio` daba el tamaño del nombre en letras, no en bytes, y `ca-certificates` trae nombres con tildes
  (`NetLock_Arany_=Class_Gold=_Főtanúsítvány.crt`). Ahora en bytes. (`n12.py`, `n15.py` y `d5.py`
  tienen la misma cuenta; con sus árboles no se nota.)
- **La lectura del registro serie podía fallar** (`ENODATA`, en la carpeta compartida de Docker
  Desktop mientras QEMU escribe) y el hilo de `j1.py serve` que lo vigilaba moría: sin sus marcas, J1.4
  no tenía fases. Ahora reintenta, y los registros van al `/tmp` del contenedor (y se copian a `out/`).
- **Un certificado de otro nombre llegó una vez como «Operation was cancelled»** (en Linux): WebKit abre
  una conexión por adelantado mientras decide una navegación, y si el certificado de esa conexión se
  rechaza (el saludo de TLS cortado, sin HTTP), la carga que la esperaba puede recibir que se canceló en
  vez del porqué. `helix-web` pide otra vez, como mucho dos, una carga que GIO cancela sin que nadie la
  parara; la segunda abre su propia conexión y da el aviso. El servidor ve un saludo cortado más y
  ninguna petición.
- **La consola de texto de Linux pintaba lo que se tecleaba** («^L», la dirección, el `^[[23~` de F11)
  encima del fondo y, con el tiempo, encima de la ventana: `helix-display` la abre (su disciplina de
  línea repite lo tecleado) y su `KDSETMODE` a `KD_GRAPHICS` da `EPERM` sin root. `stty -echo` no basta
  (Linux reinicia el termios de un VT en cada `open`): `j1-init.sh` pone la consola en `KD_GRAPHICS`
  como root antes de los pasos (con el Python del árbol), y el modo se queda. En Hélix no hay consola
  debajo de `helix-display`. (Las pruebas de N13 y C1 escriben menos, pero les puede pasar lo mismo.)
- **`GET /apps` justo tras la línea «Hélix shell:»** se rechazó una vez en Linux: los pasos lo piden hasta
  que contesta.

**Primer arranque con los dos** (2026-11-21, de desarrollo, `j1.sh` sobre el disco ya hecho): Hélix,
`HELIX-KERNEL: PASS` con J1.1 a J1.4. El juez: **J1.1 PASS** (el título en los dos, y la foto 4 de la
página igual byte a byte), **J1.2 PASS** (los cuatro títulos en orden en los dos, y
`~/Descargas/helix-prueba.bin` con el SHA-256 de lo servido en los dos), **J1.4 PASS** (en la captura de
Hélix, ninguna trama suya hasta que la persona aprueba la red, y el núcleo dice que la tarjeta mandó 0;
luego solo DHCP; con la página en blanco y la red encendida, ninguna; con las páginas, ARP, DNS y HTTPS a
10.0.2.2; el DNS de fuera solo oyó `helix-prueba.lan`, y ningún `ping` llegó). **J1.3 FAIL** solo en
Linux, por la cancelación de arriba (en Hélix, los dos avisos, y los puertos 8443 y 9443 con un saludo
cortado y ninguna petición). Las fotos 1 a 8 de la página, iguales en los dos.

**La prueba pasa** (2026-11-21, `ONLY=J1 RUNS=0 bash kernel/run.sh` con el código de esta rama, el disco
hecho por `run.sh`; un arranque de desarrollo, no la tanda). `HELIX-KERNEL: PASS` en Hélix (J1.1 a J1.4,
QEMU sale con 33), Linux acaba sus pasos, y el juez:
- **J1.1 PASS**: «Hélix: página de prueba» en `helix-web` y en la ventana de `helix-display`, en los dos;
  la foto 4 de la página, igual byte a byte (y la pantalla entera también).
- **J1.2 PASS**: los títulos de los pasos 4 a 7 (prueba, segunda, prueba, segunda), iguales en los dos;
  `~/Descargas/helix-prueba.bin`, 262144 bytes, con el SHA-256 de lo servido (`14244758…2db2`), en una
  carpeta 0700, en los dos.
- **J1.3 PASS**: los dos avisos («Es de otro nombre», «Caducó el 2025-01-01») en los dos; los puertos
  8443 y 9443, solo saludos de TLS cortados (en Linux, el de otro nombre, tres: la carga se pidió otra
  vez dos veces) y **ninguna** petición HTTP; las fotos 9 y 10, iguales.
- **J1.4 PASS**: en la captura de Hélix, desde su núcleo hasta la aprobación, ninguna trama (el núcleo:
  «the card sent 0 frames»), y «Sin conexión»; luego, 2 de DHCP; con `helix-web` abierto otra vez y su
  página en blanco con la red encendida, ninguna; con las páginas, ARP, DNS a 10.0.2.3 y HTTPS a
  10.0.2.2; el DNS de fuera solo oyó `helix-prueba.lan`, y el `ping` del enlace no llegó nunca.
- Las 131 líneas «J1 …» de los pasos, iguales en Hélix y en Linux, y las diez fotos, iguales byte a byte
  (la página y la pantalla entera).

En `docs/evidence/j1/2026-11-21/`: el juez, las líneas de los dos y cuatro fotos de Hélix. En el
anfitrión (`kernel/j1-host.sh`), 13 de 13 y «Sin conexión» sin red. No cuenta: falta su tanda.

**Nota** (2026-11-21, en la pasada final; los criterios no cambian). J1.3 dijo que no por la foto 9:
una columna de 5 píxeles a la derecha. Es la barra de desplazamiento de WebKit, que sale un momento
al cargar una página más alta que la ventana y luego se borra poco a poco; la foto de Linux la pilló
a medio borrar a los 2 s. Los pasos esperan ahora 5 s, en los dos, antes de asentar las dos páginas de
aviso (`j1-steps.sh`). En la segunda pasada (`addff10`), J1 entera.

Y, como C1 (2026-11-22, `5b9c302`; no cambia ningún criterio): tras la foto 10 el anfitrión pulsa F12,
y `end` espera esa tecla antes de cerrar el navegador. Hasta ahora `end` venía nada más decir el
arranque «J1 shot 10», a la vez que la foto: en las pasadas ganó siempre la foto, pero en C1 no.

### D8 · Memorias USB

Almacenamiento masivo USB (clase 08, Bulk-Only, órdenes SCSI) en el driver de xHCI de D5, y FAT32
(leer y escribir) y exFAT (leer) en un servidor de ficheros del anillo 3, como el de helixfs. La
memoria sale en `/media/<etiqueta>` y en Archivos, es de la persona que está en la pantalla, y se
expulsa.

**Cómo se probará** (`kernel/d8.sh`, con `usb-storage` de QEMU y una imagen FAT32 y otra exFAT hechas
en el anfitrión con `mkfs.vfat`, `mkfs.exfat` y mtools; Hélix y Linux 6.8 con el mismo BusyBox):
- **D8.1 Se lee.** `ls -la` de la memoria y el `sha256sum` de sus ficheros, iguales en los dos, con
  nombres largos y con tildes, en FAT32 y en exFAT.
- **D8.2 Se escribe** (FAT32): copiar un fichero de 5 MiB, hacer una carpeta, renombrar y borrar; tras
  expulsarla, en el anfitrión `fsck.fat -n` no encuentra nada, y los ficheros son los esperados.
- **D8.3 Es de la persona.** Otra cuenta no la lee (`EACCES`).
- **D8.4 Quitarla sin expulsar.** Los programas que la usan reciben `EIO`, el sistema sigue; puesta
  otra vez, sale otra vez.
- **D8.5 Medido** (sin juzgar): leer 64 MiB, en MiB/s, Hélix y Linux.

**Diseño** (fijado el 2026-11-21, antes de construirlo). Tres partes, cada una en el anillo 3 o
fuera del núcleo salvo el reparto de peticiones, como el disco de N5: el driver, un servidor de
ficheros nuevo y lo que el núcleo pasa entre ellos y la personalidad Linux.
- **El driver es el de D5.** `xhci` aprende la clase 08 (almacenamiento masivo), subclase 06 (SCSI
  transparente), protocolo 50 (*Bulk-Only Transport*, BOT 1.0), en su módulo `xhci/storage.rs`:
  - configura los dos *endpoints* bulk (con su compañero de SuperSpeed si lo hay: QEMU pone su
    `usb-storage` en un puerto USB 3), pide *Get Max LUN* (un STALL es LUN 0) y sirve el LUN 0;
  - las órdenes SCSI de SPC-4 y SBC-3: INQUIRY, TEST UNIT READY (con REQUEST SENSE y reintentos,
    por el *UNIT ATTENTION* del arranque), READ CAPACITY(10), y (16) si no cabe en 32 bits, MODE
    SENSE(6) para saber si está protegida contra escritura, READ y WRITE (10), o (16) pasados los 2³²
    bloques, SYNCHRONIZE CACHE(10) y, al expulsar, START STOP UNIT;
  - cada orden es su CBW, su dato y su CSW, de uno en uno, y a lo sumo 120 KiB por orden (los
    `max_sectors` 240 de `usb-storage` de Linux, que algunas memorias necesitan). El dato va en una
    ventana de 32 páginas de DMA, una TRB por página;
  - si un *endpoint* se para (STALL), *Reset Endpoint*, *Set TR Dequeue* y CLEAR_FEATURE(HALT) en la
    memoria; si un CSW no vale o no llega, la recuperación de BOT (5.3.4): *Bulk-Only Mass Storage
    Reset* y CLEAR_FEATURE(HALT) en los dos, y la orden se repite una vez;
  - una memoria a la vez por controlador: una segunda se deja, y lo dice;
  - con el núcleo habla por un canal de avisos (`kernel/media-protocol.rs`): ATTACHED (su número,
    sus bloques, su tamaño de bloque, si se puede escribir, sus números de USB y lo que dice
    INQUIRY), DETACHED y EJECTED;
  - al servidor de ficheros lo sirve con el protocolo de bloques de siempre (`block-protocol.rs`:
    READY con su ventana, READ, WRITE, FLUSH y DONE, en sectores de 512). Lo nuevo va en
    `media-protocol.rs`: ATTACH (el servidor pide su READY, con el número de la memoria que monta:
    si ya no está, DONE con error) y EJECT (del núcleo al driver);
  - si la memoria se va a mitad de una orden, esa orden da error, y todas las que vengan.
- **Un servidor de ficheros nuevo, `fat`** (`helix-user/src/bin/fat.rs`, sus módulos en `fat/`), como
  `fs` para helixfs: habla `fs-protocol.rs` con el núcleo y el protocolo de bloques con el driver, y
  no sabe nada de Linux ni de USB. Escrito aquí, desde la especificación de FAT32 de Microsoft (FAT:
  General Overview of On-Disk Format, 1.03) y la de exFAT (exFAT File System Specification), sin nada
  de fuera. Lo que es lógica pura (`fat/fat32.rs`, `fat/exfat.rs`, `fat/names.rs`) trabaja sobre un
  disco de sectores y se prueba en el anfitrión con imágenes hechas por `mkfs.vfat` y `mkfs.exfat`.
  - Busca el sistema de ficheros en el sector 0 (una memoria formateada entera) o en la primera
    partición de su MBR, o de su GPT (`gpt.rs`).
  - FAT32 como lo elige Linux: por el BPB (FATSz16 a 0), no por el número de clústeres.
  - Nombres largos (VFAT) en UTF-16, con tildes y lo que no es latino, con su suma de comprobación;
    los nombres cortos como los hace `vfat` (en mayúsculas, lo que no vale por `_`, y `~N`); al
    leer, los bits de minúsculas de NT (`shortname=mixed`, el de Linux por defecto); buscar no
    distingue mayúsculas.
  - FAT32 se escribe: hacer ficheros y carpetas (con `.` y `..`), escribir, truncar y alargar (con
    ceros), renombrar (también a otra carpeta, y entonces su `..`; encima de otro, como `rename`) y
    borrar. Se cambian todas las FAT a la vez; el FSInfo lleva los clústeres libres exactos (contados
    en la FAT el primer cambio) y el siguiente libre; y el bit de sucio del sector de arranque (el
    byte 0x41, el de `fat_set_state` de Linux) se pone con el primer cambio y se quita al expulsar.
    Todo se escribe en el momento (*write-through*): una memoria quitada sin expulsar queda bien, como
    mucho con el bit de sucio puesto.
  - exFAT se lee: el sector de arranque, la FAT, el mapa de bits, la tabla de mayúsculas (*up-case*,
    también comprimida) para buscar, los conjuntos de entradas (0x85, 0xC0 y 0xC1) con su suma, los
    ficheros seguidos (*NoFatChain*) y los partidos, *ValidDataLength* (lo de detrás son ceros) y las
    fechas con sus centésimas y su zona. Escribir da `EROFS`.
  - Lo que ven los programas es lo de Linux montado con `uid=<persona>,gid=<su grupo>,fmask=0177,
    dmask=0077`: todo es de la persona; carpetas 0700 y ficheros 0600 (0400 con el atributo de solo
    lectura), así que otra cuenta recibe `EACCES`; los enlaces de una carpeta, 2 más sus
    subcarpetas; su tamaño, el de sus clústeres; los bloques, el tamaño redondeado al clúster (un
    campo nuevo, `blocks`, en `Attributes`: 0 es lo de antes); las fechas en UTC (Linux sin `tz=`, con
    `sys_tz` a 0); la raíz de FAT32, sin fecha en el disco, del 1 de enero de 1970, como en Linux;
    `chmod` o `chown` que cambian algo, `EPERM`, y un enlace simbólico, `EPERM`, como `vfat`.
  - Los permisos, con las credenciales de cada petición (U1, CREDENTIALS), como `fs`. Una petición de
    un proceso confinado (mejora 10) da CONFINED: los perfiles no nombran las memorias.
  - Dos operaciones nuevas en `fs-protocol.rs`: MEDIUM (qué sistema de ficheros es, su etiqueta, su
    número de serie y si solo se lee) y UNMOUNT (todo escrito, el bit de sucio quitado, y desde
    entonces nada más; BUSY si queda algo abierto, salvo si se fuerza).
- **El núcleo** (`media.rs`, nuevo, y un tercer volumen, MEDIA, en `storage.rs`):
  - `input.rs` da al primer controlador xHCI tres canales más (peticiones de bloques, sus respuestas y
    los avisos), y un hilo del núcleo, `media`, mira los avisos cada 100 ms.
  - Con ATTACHED arranca `fat` sobre los canales de la memoria, con una página de solo lectura con el
    dueño, el número de la memoria y la hora (la de `CLOCK_REALTIME`, que el núcleo pone al día antes
    de cada petición: FAT guarda fechas), y le pregunta MEDIUM. El nombre es la etiqueta, con `/` y lo
    que no se escribe cambiados por `_`, o, sin etiqueta, el número de serie (`ABCD-1234`), como
    udisks. Hace `/media/<nombre>` en la capa del sistema, como el núcleo (credenciales 0): `/media`
    está en el disco sellado, de nadie (0:0) y 0755, y es un sitio de datos (`DATA_PLACES` de
    `helixfs.py`), así que solo el núcleo hace algo ahí.
  - El dueño es la persona que está delante. En el arranque del sistema (B1), quien entró por
    `/dev/helix/login` desde la consola que está delante y sigue dentro (el último, si son varios);
    fuera de él, el último que entró y sigue dentro; si no hay nadie, `helix` (1000), la cuenta de lo
    que arranca el núcleo.
  - Lo que va a `/media/<nombre>` y debajo va a `fat`, con la ruta desde su raíz, como `/home` a su
    volumen (V1). Sus *handles* llevan la marca de MEDIA y el número del montaje: uno de una memoria
    anterior da `EIO`. Sus inodos llevan la marca de MEDIA (otro `st_dev`) y nunca se guardan sus
    páginas (mejora 6): la memoria cambia.
  - DETACHED, quitada sin expulsar: `fat` se para; lo que esperaba su respuesta recibe `EIO`, y toda
    petición nueva a `/media/<nombre>`, o por un *handle* suyo, también. El nombre sigue en `/media`,
    como en Linux sin udisks (el montaje sigue y todo da `EIO`), hasta que se expulsa o vuelve: al
    volver, se monta otra vez.
  - Expulsar es `umount2("/media/<nombre>")` (el `umount` de BusyBox), solo de su dueño (si no,
    `EPERM`): UNMOUNT a `fat` (`EBUSY` si algo sigue abierto, salvo con MNT_DETACH), `fat` se para,
    EJECT al driver (SYNCHRONIZE CACHE y START STOP UNIT), y `/media/<nombre>` se quita. Lo hace el
    hilo `media`, y la llamada espera, como `/dev/helix/login`.
  - En `linux.rs`: `stat` da otro `st_dev` en las memorias y los bloques de `blocks`, y `umount2`.
    `rename` de un volumen a otro ya da `EXDEV`.
- **En Archivos (F1)**: `serve_files.py` acepta, además de las rutas de la casa, las de
  `/media/<nombre>/...` (absolutas, solo esas, con las mismas comprobaciones), y tiene `GET
  /files/media` (las memorias) y `POST /files/eject`, que llama a `umount2` con `ctypes` (no ejecuta
  ningún programa). `files.js` pone en el lado un apartado «Memorias», cada una por su nombre, con un
  botón «Expulsar». La papelera no va a las memorias (como F1: la de otros discos queda fuera).
- Fuera de D8: los *hubs*, UAS, varias memorias a la vez, otros LUN, escribir exFAT, FAT12 y FAT16,
  `mmap` compartido de un fichero de la memoria, formatear, y la papelera de una memoria.

**Cómo se probará, en detalle**:
- En el anfitrión, primero: `kernel/d8-images.sh`, en un contenedor (privilegiado, para montar el
  exFAT con FUSE sobre un *loop*), hace las dos imágenes con los paquetes de Ubuntu de `dosfstools`,
  `mtools`, `exfatprogs` y `exfat-fuse` (con su SHA-256): `d8-fat32.img`, de 96 MiB (`mkfs.vfat -F 32
  -n HELIXFAT`, con mtools: nombres largos y con tildes, carpetas dentro de carpetas, un fichero de 5
  MiB y otro de 64 MiB), y `d8-exfat.img`, de 64 MiB (`mkfs.exfat -L Memoria`, lo mismo en pequeño y
  un fichero partido, que va por la FAT). `kernel/helix-user/src/bin/fat/tests.rs` (`rustc --test`)
  lee las dos y escribe en una copia de la de FAT32; luego `fsck.fat -n`, mtools y el `vfat` del Linux
  del contenedor (por un *loop*) miran lo escrito.
- `ONLY=D8 RUNS=0 bash kernel/run.sh`: `kernel/d8.sh`, `d8.py` (la persona por QMP: quita y pone
  las memorias con `device_del` y `device_add`), `d8-init.sh` (el init del Linux 6.8, con sus
  `usb-storage`, `exfat` y `nls_iso8859-1`; `vfat` está dentro) y `tests_d8.rs` (`d8.boot`). Hélix y
  Linux corren las mismas órdenes de BusyBox (`kernel/d8-steps.sh`), y `d8.py` compara las líneas
  «D8 ...». Hélix: el driver en el anillo 3, la memoria FAT32 montada en `/media/HELIXFAT` (D8.1),
  leer 64 MiB con `dd` (D8.5), escribir y expulsar (D8.2); luego la memoria exFAT (D8.1), `ana`
  (D8.3) y quitarla mientras `linux-check memoria` la lee (D8.4). Al acabar, el anfitrión pasa
  `fsck.fat -n` a la imagen FAT32 y mira con mtools lo que tiene.

**Nota** (2026-11-21, antes de construir D8.1): de `ls -la` de la raíz de la memoria no se comparan
dos líneas, porque no son de la memoria: `..`, que es `/media` de cada sistema (en Hélix, el disco
sellado; en Linux, su *initramfs*), y `total`, que suma los bloques de `..` también. En exFAT tampoco
`.`, la raíz: exFAT no guarda su fecha, y Linux le da la hora en que se montó (`exfat_read_root`).
Todo lo demás de la raíz, y todo `ls -la` de cada carpeta de dentro (con sus `.` y `..`), sí.

**Nota** (2026-11-21, tras el segundo arranque de desarrollo): por lo mismo, en exFAT tampoco se
compara el `..` de las carpetas que están justo debajo de la raíz: es la raíz, con la hora del
montaje de cada sistema. En ese arranque fueron las dos únicas líneas distintas de 109
(`Carpeta/..` y `Fotos del verano/..`). `fat` da ahora a la raíz de exFAT la hora en que se montó,
como Linux.

**Construida (2026-11-21)**:
- El driver: `helix-user/src/bin/xhci/storage.rs`, dentro del `xhci` de D5 (que ahora, si recibe
  los canales de la memoria, sirve también una memoria a la vez).
- El servidor de ficheros: `helix-user/src/bin/fat.rs` y `fat/` (`disk.rs`, `names.rs`, `fat32.rs`,
  `exfat.rs`, `volume.rs`; sus pruebas en el anfitrión, `fat/tests.rs`).
- El núcleo: `media.rs` (el hilo `media`), el volumen MEDIA en `storage.rs`, tres canales más para
  el primer xHCI en `input.rs`, y en `linux.rs` `umount2`, el `st_dev` y los `st_blocks` de una
  memoria y el aviso de quién entra. Los protocolos: `kernel/media-protocol.rs` (nuevo) y, en
  `fs-protocol.rs`, MEDIUM, UNMOUNT y `Attributes::blocks`.
- El disco sellado lleva `/media` (0:0, 0755), y es un sitio de datos (`helixfs.py`).
- Archivos: `ui/serve_files.py` (`/files/media`, `/files/eject` y las rutas de `/media/<nombre>`),
  `ui/files.js` y `ui/files.css` («Memorias» en el lado, con «Expulsar»).
- La prueba: `tests_d8.rs`, `kernel/d8.sh`, `d8.py`, `d8-init.sh`, `d8-steps.sh`, `d8-images.sh`,
  `d8-check.sh`, `d8-tools.txt` (exfatprogs), `linux-check memoria` y `lee`, y `ONLY=D8` en `run.sh`.

En el anfitrión, antes de arrancar nada:
- `fat/tests.rs`, 4 de 4: lo que `fat` muestra de cada fichero y carpeta de la memoria FAT32 (modo,
  enlaces, tamaño, bloques, fecha y SHA-256) es lo que da el `vfat` de Linux montándola en un
  contenedor; la exFAT, lo que se le puso; y una copia de la FAT32 escrita con lo de D8.2 y más
  (truncar y alargar, 40 nombres largos que hacen crecer la carpeta, una carpeta a otro padre,
  cambiar solo mayúsculas, un fichero encima de otro) se lee otra vez bien;
- esa copia, con `kernel/d8-check.sh`: `fsck.fat -n` no dice nada, y mtools saca los 53 ficheros
  y carpetas esperados.

Tres arranques de desarrollo (`ONLY=D8 RUNS=0`):
- en el primero, la memoria FAT32 se montó, se leyó, se escribió (7 de 7 pasos) y se expulsó
  limpia; pero `d8.py` no la cambió por la exFAT: espera líneas que empiecen por la marca, y la
  marca iba detrás de `HELIX-D8: `. Además, el `ls` de BusyBox escribía `?` por cada byte de un
  nombre con tildes (sin un *locale* UTF-8) y su `dd` no dice el tiempo: los pasos van ahora con
  `LC_ALL=C.UTF-8`, y D8.5 lo mide `linux-check lee`;
- en el segundo, D8.1 a D8.5 pasaron en Hélix, el anfitrión encontró bien la FAT32 que escribió, y
  107 de las 109 líneas fueron las de Linux (las otras dos, en la nota de arriba);
- en el tercero, todo: `HELIX-KERNEL: D8.1` a `D8.5` PASS y `HELIX-KERNEL: PASS` (QEMU 33); en el
  anfitrión, `fsck.fat -n` sin nada que decir y los 14 ficheros y carpetas esperados; y las 107
  líneas «D8 ...» de Hélix, las mismas que las de Linux 6.8 (`usb-storage`, `vfat`, `exfat`).
  - D8.3: `ana` recibe «Permission denied» al listar la memoria y al leer un fichero de ella.
  - D8.4: `linux-check memoria` recibió `errno 5` al quitarla, `ls /media/Memoria` dio
    «Input/output error», el sistema siguió, y puesta otra vez se montó como la memoria 3 y su
    `grande.bin` dio el mismo SHA-256.
  - D8.5, sin juzgar: 64 MiB en 1,196 s (53,5 MiB/s) en Hélix, y en 0,344 s (186,3 MiB/s) en Linux
    (en el segundo arranque, 20,2 y 206,7: la máquina estaba más cargada). `fat` pide 64 KiB por
    petición (la ranura) y `xhci` sondea; Linux va por su caché de páginas con interrupciones.

No probado todavía:
- Archivos con memorias, en un navegador y en la sesión de L1: `serve_files_test.py` pasa en
  Windows (27, 5 sin hacer allí, entre ellas la nueva de las memorias, que es de POSIX); en el
  contenedor de Linux no se pudo pasar (ver abajo). Tampoco se ha probado que el Python del disco
  tenga `ctypes`, que «Expulsar» necesita.
- Quién está delante con las consolas de B1 (en la prueba nadie entra y la memoria es de `helix`).
- Memorias con MBR o GPT (las de la prueba están formateadas enteras), con sectores de 4096 bytes,
  y memorias de verdad.
- Lo que queda fuera por diseño: *hubs*, varias memorias a la vez, escribir exFAT, `mmap`
  compartido de un fichero de la memoria.

Por el camino, en el anfitrión: un contenedor privilegiado que llenaba la imagen exFAT con FUSE
murió a mitad y dejó un montaje FUSE sin demonio en la VM de WSL2. Desde entonces todo `sync()` de
la máquina se queda colgado (también un `os.sync()` de `serve_files.py` en la prueba de Linux), y
`docker rm -f` no puede con esos contenedores. Por eso `d8.py exfat-fill` llena la exFAT sin
montarla. Arreglarlo (abortar esa conexión FUSE, o reiniciar WSL) es cosa de la persona
(`papercuts.md`).

No cuenta: falta su tanda.

### A3 · Instalar programas de Ubuntu

Que la persona pueda instalar programas del archivo de Ubuntu. `helix-get instalar <paquete>` (y una
tienda en el escritorio) baja el paquete y sus dependencias de un espejo, comprueba la firma del
archivo (`InRelease`, con el `gpgv` de Ubuntu, y su anillo de claves), el SHA-256 de cada paquete, y
lo deja como programa instalado de A1, fuera del disco sellado; corre cuando la persona lo aprueba
por su canal (P1). El sello del sistema no cambia nunca.

**Cómo se probará** (`kernel/a3.sh`, con un espejo de prueba en el contenedor: un archivo firmado con
una clave de prueba, con `hello` de GNU y una biblioteca de la que depende):
- **A3.1 Instala.** `helix-get instalar hello`, la persona lo aprueba, y `hello` dice «Hello, world!»,
  como en Linux.
- **A3.2 Firma mala.** Con un `InRelease` cambiado, no instala nada y dice por qué.
- **A3.3 Paquete cambiado.** Con un `.deb` de SHA-256 distinto al del índice, no instala nada.
- **A3.4 Sin la persona, nada.** Si rechaza la propuesta, no queda nada en el disco.
- **A3.5 Desinstalar.** `helix-get quitar hello` quita todo lo suyo; el disco sellado, igual byte a
  byte que antes de A3.1.

**Diseño** (fijado el 2026-11-21, antes de construirlo). Es lo que hace `apt` en Ubuntu, con dos
diferencias que vienen de Hélix: no hay root que instale en `/usr` (N3), y lo que corre lo aprueba la
persona por su contenido (A1, R3).
- **`helix-get` es Rust**, en el espacio de trabajo del núcleo (`kernel/helix-get`, musl, solo la
  biblioteca estándar), en el disco sellado en `/usr/bin/helix-get`, como `helix-install` y
  `helix-session`. No Python, por tres razones: los `.deb` de Ubuntu 24.04 van en zstd, y el Python
  3.12 del disco no tiene zstd en su biblioteca estándar; bajo QEMU sin KVM, descomprimir y calcular
  SHA-256 en Python puro iría decenas de veces más lento; y así la lógica (índices, versiones,
  dependencias, formatos) se prueba en el anfitrión con `cargo test`, como la de `helix-install`. La
  biblioteca (`lib.rs`) solo hace bytes; el programa (`main.rs`) habla con Hélix.
- **Las órdenes**: `helix-get instalar <paquete>`, `quitar <paquete>`, `buscar <texto>`, `lista` (lo
  instalado) y `fuentes`. Las palabras de la orden van en español, como las fija A3; lo que escribe,
  en inglés, como toda la salida de Hélix. `--fuentes FICHERO` usa solo las fuentes de ese fichero
  (la prueba lo usa para su espejo).
- **Las fuentes** son líneas de `sources.list` de apt, con su anillo de claves:
  `deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://archive.ubuntu.com/ubuntu noble main universe`.
  Las del sistema están en el disco sellado, `/etc/helix/get/sources`: noble, noble-updates y
  noble-security de Ubuntu, con su anillo (`ubuntu-keyring`). Una persona puede tener las suyas en
  `~/.config/helix-get/sources`. La propuesta dice siempre de qué fuente viene cada paquete y si es
  una del sistema o no: quien decide es la persona, y lo ve.
- **La firma.** Para cada fuente, `InRelease` por HTTP, y el `gpgv` de Ubuntu, sin tocar, sobre él:
  `gpgv --homedir <vacía> --keyring <su anillo> --status-fd 1 --ignore-time-conflict --output <fichero> InRelease`.
  Si `gpgv` no sale con 0 y un `VALIDSIG`, no se instala nada y se dice lo que dijo `gpgv`. Lo que se
  lee después (`Release`) es lo que `gpgv` escribió con `--output`, lo que comprobó, nunca otra
  lectura del mismo fichero (así no cuela un texto fuera de la firma). `gpgv`, `libassuan0`,
  `libnpth0t64` y `ubuntu-keyring` van en la lista de la pieza, `kernel/apps/a3.txt` (las demás
  bibliotecas de `gpgv` ya están en el disco por N13). HTTPS no: como apt, la seguridad del archivo
  es la firma, no el canal.
- **Los índices.** De `Release`, el SHA-256 y el tamaño de `<componente>/binary-amd64/Packages.gz`;
  se baja, se comprueba, se descomprime y se comprueba también el SHA-256 del `Packages` sin
  comprimir si `Release` lo dice. Se guardan en `/tmp/helix-get-<uid>/` (la capa en memoria, que no
  es ningún disco): si el `InRelease` nuevo es igual al guardado, el índice no se baja otra vez.
- **Las dependencias**, con las reglas de dpkg: `Depends` y `Pre-Depends`, las alternativas (`a |
  b`), las versiones (`<<`, `<=`, `=`, `>=`, `>>`, con la comparación de versiones de Debian:
  época, `~`), `Provides` (también con versión) y los calificadores de arquitectura (`:any`). Se
  cumplen con:
  - lo que tiene el disco sellado: `/var/lib/helix-get/system`, que hace `n13-tree.sh` con los campos
    de cada paquete que pone entero en el árbol (los de N13, los de `kernel/apps/*.txt`, glibc y
    OpenSSL), en el formato de `/var/lib/dpkg/status`;
  - lo que la persona ya instaló;
  - y lo que solo piden los guiones del mantenedor, que aquí no corren (`debconf`, `dpkg`,
    `init-system-helpers`, `adduser`, `ucf`, `install-info`...): se dan por cumplidos, y se dice.

  Lo que falta se toma del índice (la versión más alta que cumple). `Recommends`, `Suggests`,
  `Conflicts` y `Breaks` no se miran.
- **Bajar y comprobar.** Cada `.deb` a `/tmp/helix-get-<uid>/`, y su tamaño y su SHA-256 contra los
  del índice firmado. Si uno no cuadra, no se desempaqueta ninguno, y se dice cuál.
- **Desempaquetar** con código propio: `ar`, `tar` (ustar, los nombres largos de GNU y pax), zstd
  (RFC 8878) y gzip (RFC 1951/1952), lo que usan los paquetes de Ubuntu 24.04 y sus índices. Un
  miembro en xz o bzip2 se rechaza diciendo por qué. Del `tar`: carpetas, ficheros, enlaces simbólicos
  y duros; ninguna ruta absoluta ni con `..`; sin setuid ni setgid (como U1). `dpkg-deb` no hace
  falta en el disco.
- **Dónde va, por persona** (lo de siempre):
  - cada paquete en su carpeta, `~/.local/share/helix-get/apps/<paquete>/`, con su árbol (`usr/bin`,
    `usr/lib/x86_64-linux-gnu`, `usr/share`...); lo que se sabe de él (su control, sus ficheros y si
    vino como dependencia) en `~/.local/share/helix-get/installed/<paquete>`;
  - cada programa de `usr/bin`, `bin`, `usr/sbin`, `sbin` y `usr/games`, con un guion en
    `~/.local/bin/<programa>` que pone en `LD_LIBRARY_PATH` las carpetas de bibliotecas del paquete y
    de sus dependencias instaladas, y ejecuta el programa. Un guion de los datos corre ya (N11: su
    intérprete es el `sh` del disco), y el programa y sus bibliotecas corren porque están aprobados;
  - los guiones del mantenedor (`preinst`, `postinst`...) no corren, ni los disparadores. Queda fuera
    lo que hacen: alternativas, cachés (`ldconfig`, esquemas de GLib, iconos, MIME), cuentas y
    servicios. Y un programa que busca sus datos por una ruta fija (`/usr/share/<paquete>`) no los
    encuentra: `hello` sí funciona, en inglés (sus traducciones están en su carpeta, no en
    `/usr/share/locale`).
- **Aprobar un paquete entero** (A1 dejó fuera aprobar una carpeta de una vez). Una propuesta de tipo
  nuevo en `/dev/helix/proposals`:
  ```
  package <nombre> <versión>
  <por qué>
  from <de dónde, con qué firma: lo dice helix-get>
  with <dependencia> <versión>
  file <paquete> <ruta>
  ```
  - una línea `file` por cada fichero ELF (programas y bibliotecas, también los `.so` sin permiso de
    ejecución) de los paquetes que se instalan juntos: el paquete y las dependencias que trae;
  - el núcleo lee cada uno con las credenciales de quien propone (U1), como en A1, en su hilo, y anota
    su tamaño y su SHA-256 (`file <paquete> <tamaño> <sha256> <ruta>`). Si uno no se puede leer, no hay
    propuesta;
  - la consola de la persona dice el paquete y su versión, lo que trae, de dónde dice `helix-get` que
    viene, y cada fichero con su tamaño y el principio de su SHA-256;
  - con A, todos esos SHA-256 pasan a la lista de A1 a la vez, cada uno con su etiqueta: el usuario que
    lo pidió y su paquete. En `/home/.helix/programs`, una línea `<sha256> <uid> <paquete>` (las de A1
    siguen siendo solo el SHA-256). Un mismo contenido puede estar por varias razones: se aprueba si
    hay una.
  - Mientras espera, `helix-get` dice el número de la propuesta y que se aprueba con Ctrl+Alt+H, y lee
    `/dev/helix/proposals` cada segundo. Los ficheros esperan en `apps/.<paquete>.new/`: aprobada, la
    carpeta pasa a su nombre (el contenido no cambia, y la aprobación es del contenido) y se hacen los
    guiones de `~/.local/bin`.
- **Rechazar** (A3.4): `helix-get` borra lo que desempaquetó, y las carpetas que hizo él y quedaron
  vacías. No queda nada en el disco de datos, y en el sellado nunca hubo nada. Si se corta a medias,
  la siguiente vez borra las carpetas `.new` que queden.
- **Quitar** (A3.5): los guiones, la carpeta del paquete, lo que se sabía de él, y sus aprobaciones:
  `forget <paquete>` en `/dev/helix/proposals`. El núcleo quita de la lista las etiquetas de ese
  paquete y de ese usuario, en el acto, sin la persona: quitar nunca relaja nada (R3 pide a la persona
  solo para relajar). Queda anotado como las propuestas, «decided by the kernel». Las dependencias que
  vinieron solas y que ya nadie usa se quitan también, como `apt autoremove`.
- **Para todos.** No hay root (N3): nadie puede escribir en `/usr`, y lo de una persona no lo puede
  cambiar otra. Instalar para todos es una propuesta `package <nombre> <versión> everyone`: además
  de aprobar los SHA-256 (etiqueta del usuario 0), el núcleo copia el árbol, con su propio hilo y como
  usuario 0, a `/home/apps/<paquete>/`, y los guiones a `/home/apps/bin/`, de nadie y de solo
  lectura para todos. Quitarlo para todos también lo decide la persona (afecta a otros). Se construye
  después de lo de una persona, si da tiempo; si no, se dice.
- **La red** es la de R1: si está apagada, `helix-get` no puede conectar, lo dice (y cómo encenderla:
  `helix-launchctl network on`, que aprueba la persona), y no sale nada (R9). Nada más que lo pedido:
  ni estadísticas, ni «popularity-contest»; el `User-Agent` es solo `helix-get`.
- Fuera de A3: actualizar lo instalado, `Conflicts`/`Breaks`, `Recommends`, xz y bzip2, los guiones
  del mantenedor, HTTPS, la fecha de caducidad de `Release` (`Valid-Until`), dos `helix-get` a la vez
  de la misma persona, y la tienda del escritorio (después de la orden, si da tiempo).

**La prueba en detalle** (`kernel/a3.sh`, `a3.py`, `a3-archive.sh`, `tests_a3.rs`; `ONLY=A3 RUNS=0
bash kernel/run.sh`):
- El espejo lo hace una vez un contenedor de Ubuntu 24.04 (`kernel/a3-archive.sh`, desde `run.sh`,
  caché en `kernel/out/a3/`), con su propia clave de prueba (`gpg`): el `hello` de Ubuntu
  (2.10-3build1, con su SHA-256 fijado) vuelto a empaquetar con una dependencia, `libsaludo1`, una
  biblioteca pequeña hecha allí con `gcc`, que `patchelf` añade a `hello` (`DT_NEEDED`), así que
  `hello` no arranca sin ella. `hello` va en zstd y `libsaludo1` en gzip. Tres copias del archivo:
  `bueno`, `firma-mala` (un byte del texto firmado de `InRelease` cambiado) y `deb-malo` (un byte del
  `.deb` de `hello` cambiado, con el índice bueno). Allí mismo, en Linux, `hello` con su biblioteca
  dice lo que tiene que decir: eso es lo que se compara.
- `a3.sh` sirve el espejo desde el contenedor (`10.0.2.2:8080` para la máquina), hace `home.img` (V1)
  y arranca Hélix con el disco sellado, el de datos, el teclado virtio y la red de usuario de QEMU;
  `a3.py` hace de persona por QMP cuando el arranque dice `HELIX-A3: person <n> approve|reject`.
- El arranque (`tests_a3.rs`), con `ana` (`linux-check entra`):
  - con la red apagada, `helix-get instalar hello` no puede conectar y lo dice, y la tarjeta no ha
    mandado ni una trama; la persona enciende la red (R1);
  - A3.2 con `firma-mala` y A3.3 con `deb-malo`: falla, dice por qué, no hay propuesta, y la lista de
    la casa de `ana` es la de antes;
  - A3.4: con `bueno`, la propuesta, la persona la rechaza: falla, y la casa es la de antes;
  - A3.1: otra vez, la persona aprueba: `hello` dice lo mismo que en Linux; la propuesta tenía el
    SHA-256 de `hello` y de `libsaludo.so.1` que calculó el anfitrión;
  - A3.5: `helix-get quitar hello`: la casa es la de antes de A3.1, una copia de `hello` hecha antes ya
    no corre (sus aprobaciones se olvidaron), y la lista guardada no tiene ninguno de sus SHA-256.
- Después, el anfitrión lee `home.img` con su propio código (`helixfs.py --check --tree`) y el disco
  sellado es igual byte a byte que antes de arrancar.

**Nota** (2026-11-21, al construirlo). Tres cosas cambian respecto del diseño, ninguna de los
criterios:
- **xz sí.** Al desempaquetar con `helix-get` los 170 paquetes que el disco ya tiene, uno
  (`hicolor-icon-theme`, de 2017) era `control.tar.xz`: hay paquetes de Ubuntu 24.04 que no se
  rehicieron desde la 21.10. `helix-get` lee también xz con LZMA2 (`xz.rs`, del formato de Tukaani y
  del LZMA SDK, que es de dominio público), con sus tres comprobaciones (CRC32, CRC64 y SHA-256). Un
  bloque con otros filtros (BCJ, delta) sigue rechazándose, y bzip2 también.
- **Sin carpetas `.new`.** Los ficheros esperan a la persona ya en `apps/<paquete>/`; lo que dice que
  un paquete está instalado es su fichero en `installed/`, que solo se escribe al aprobar. Una
  carpeta de `apps/` sin ese fichero es de una vez que se cortó, y la siguiente la borra. Así la
  consola enseña las rutas que se quedan.
- **`fsync` al acabar.** En el segundo arranque de desarrollo, dentro de Hélix la casa de `ana` era la
  de antes tras quitar `hello`, pero el anfitrión encontró `/ana/.local` en `home.img`: el volumen de
  datos solo se escribe cuando un programa lo pide (V1, mejora 7), y nadie lo pedía después de borrar.
  `helix-get` hace ahora `fsync` de la casa al terminar cada orden, como dpkg guarda su base de datos.

**Construida (2026-11-21)**:
- `kernel/helix-get`: la biblioteca (`version`, `control`, `resolve`, `ar`, `tar`, `inflate`, `zstd`,
  `xz`, `sources`, `proposals`), con 20 pruebas y los vectores de `tests/` (zstd, gzip y xz hechos
  con las herramientas de referencia por `tests/make-vectors.sh`), y el programa (`main.rs` y
  `src/get/`: HTTP, `gpgv`, el canal de la persona, instalar y quitar). `--features dev` y
  `dev/kernel.py` solo sirven para probarlo en Linux (`dev/try.sh`); el del disco no los lleva.
- En el núcleo:
  - `approvals.rs`: cada SHA-256 aprobado lleva su porqué (el programa de A1, o el paquete de A3 y su
    usuario), los trabajos del hilo son de varios ficheros, y `forget` quita lo de un paquete;
  - `person.rs`: los tipos `package` y `forget`, y lo que la consola dice de un paquete;
  - `linux.rs`: `/dev/helix/proposals` los recibe (hasta 66 KiB por escritura);
  - `tests_a3.rs`.
- En el disco: `/usr/bin/helix-get`, `/etc/helix/get/sources` (`kernel/helix-get/sources`),
  `kernel/apps/a3.txt` (`gpgv`, `libassuan0`, `libnpth0t64` y `ubuntu-keyring`) y
  `/var/lib/helix-get/system` (`n13-tree.sh`).
- La prueba: `kernel/a3-archive.sh`, `a3.sh`, `a3.py` y `ONLY=A3` en `run.sh`.

En Linux (`dev/try.sh`, en el contenedor del constructor, con el `gpgv` de Ubuntu y `kernel.py` como
núcleo), A3.1 a A3.5 a la primera; y 174 paquetes de Ubuntu (los del disco, en zstd, gzip y xz)
desempaquetados por `helix-get` igual que por `dpkg-deb -x`: los mismos ficheros, enlaces y
ejecutables.

En Hélix, cuatro arranques de desarrollo (`ONLY=A3 RUNS=0`):
- el primero lo cortó la prueba: un `echo` iba al fichero de salida y no a la lista de fuentes. Aun así,
  el `gpgv` de Ubuntu, sin tocar, rechazó el `InRelease` cambiado (A3.2 y A3.3 pasaron);
- el segundo pasó todo dentro de Hélix, y el anfitrión encontró `/ana/.local` (la nota de arriba);
- en el tercero, el anfitrión leyó el volumen limpio, pero A3.3 se quedó 900 s leyendo `Packages.gz`:
  una lectura de TCP que no acababa nunca. `helix-get` ponía un plazo con `SO_RCVTIMEO`, y Hélix lo
  acepta y no hace nada con él (`sockets.rs`). Ahora `helix-get` lee sin bloquear, con su propio
  reloj, acaba donde dicen las cabeceras (`Content-Length`) y no cuando el otro lado cierra, y pide
  otra vez un GET que se para (un GET no cambia nada, y lo que llega se comprueba por su SHA-256). Por
  qué se paró esa conexión no se sabe: los demás GET de ese arranque y los de los otros arranques
  acabaron bien. Es de la pila de red o de sus sockets (N15, R1), no de A3;
- el cuarto pasó todo: A3.1 a A3.5, y A3.6, la de R9 (con la red apagada, `helix-get` dice que no
  llega y la tarjeta no mandó ni una trama); el anfitrión leyó `home.img` (la casa de `ana` vacía, y
  `/home/.helix/programs` sin ningún SHA-256 de `hello`), y el disco sellado, igual byte a byte.
  Ningún GET se paró.

Como la lista de A1 cambió por dentro (cada SHA-256 con su porqué, y sus líneas en el disco), se volvió
a pasar `ONLY=A1`: A1.1 a A1.5 en sus dos arranques, la copia de `ana` corrió en el segundo sin
aprobarla otra vez, y el disco sellado, igual tras los dos.

Lo que pidieron los programas y Hélix no tiene: `rseq` (todos los de la glibc, como siempre),
`getrusage` (`gpgv`) y `sendfile` (el `cp` de BusyBox, que sigue sin él): `ENOSYS`, y siguen bien.

No construido:
- **para todos** (`package ... everyone`, que el núcleo copie el árbol a `/home/apps` como usuario 0):
  diseñado arriba, pero no hecho. Hoy cada persona instala para sí; lo aprobado es por contenido, así
  que la misma copia correría para cualquiera, pero nadie más tiene los ficheros;
- la tienda del escritorio: `serve.py` solo ejecuta programas en dos sitios (H2 lo mira), y una tienda
  necesita otro camino para lanzar `helix-get`;
- `buscar` mira el nombre y la primera línea de la descripción, no la descripción entera.

No probado: las fuentes de Ubuntu de verdad desde Hélix (la prueba usa su propio espejo; el universo
de noble son unos 18 MB de índice comprimido), y un paquete con varios programas o con enlaces duros.

No cuenta: falta su tanda.


## La sexta tanda: lo que falta para el día a día (desde el 2026-12-11)

Con N20, N21, W1 y D3 construidos se acabó la hoja de ruta. El 2026-12-11, con Hélix en unas 158 000
líneas de código propio, Marcos dijo «manos a la obra». Esta tanda reúne lo que más se nota al usarlo
cada día. Como lo anterior de este día, cada pieza se construye antes de fijar su prueba, y las
pruebas van juntas al integrar.

| Pieza | Qué es | Estado |
|---|---|---|
| G2 | Grabar sonido: el micrófono, para las llamadas y los programas de Windows | construida, sin probar en una máquina (2026-12-11) |
| E2 | Leer discos y memorias de Linux (ext4, solo lectura), con un servidor como el `fat` de D8 | construida, probada en el anfitrión, sin probar en una máquina (2026-12-11) |
| E3 | Leer discos de Windows (NTFS, solo lectura) | construida, probada en el anfitrión, sin probar en una máquina (2026-12-11) |
| C2 | Lo que los programas de Linux aún piden y se les niega (`mremap` da `ENOSYS`, entre otras) | construida, sin probar en una máquina (2026-12-11) |

## G2 · Grabar sonido (construida el 2026-12-11, antes de fijar su prueba)

D4 y W1 solo reproducían: ni el núcleo daba un dispositivo de captura, ni el servidor fuentes, así
que una llamada o un programa de Windows no tenían micrófono.

**Diseño**:
- **El protocolo del driver** (`sound-protocol.rs`) tiene un segundo flujo:
  - un driver cuyo dispositivo graba lo dice con `READY_IN` tras su `READY`, y comparte también el
    búfer de captura (33 páginas en vez de 17);
  - cada orden dice su flujo (`Command::capture`, el byte 19, que era 0);
  - `CAPTURED` dice cuánto grabó;
  - el núcleo dice en la página de control hasta dónde leyó (`TAKEN`), y el driver solo vuelve a dar
    un periodo al dispositivo cuando ya se leyó.

  `hda` no cambia: sin `READY_IN` no hay captura.
- **El núcleo** (`sound.rs`): cada dirección es un `Pcm`, con las etiquetas de las órdenes contadas
  entre las dos. `/dev/snd/pcmC0D0c` (menor 24) tiene las llamadas de siempre y `READI_FRAMES`, como
  `snd_pcm_lib_read1` de Linux 6.8:
  - arranca con la primera lectura;
  - espera a que haya algo, o da `EAGAIN` sin bloquear;
  - tras un desbordamiento, `EPIPE` hasta otro `PREPARE`;
  - `POLLIN` cuando hay algo que leer, y `DRAIN` la para.
- **`virtio-snd`**:
  - el estado de cada dirección es un `Stream`;
  - el primer flujo de entrada va en la cola 3, con sus periodos dados al dispositivo para que
    escriba en ellos;
  - D3: con la misma interrupción.
- **`helix-sound`**:
  - una fuente, `helix.input`, si la tarjeta graba (abre el dispositivo una vez, al arrancar);
  - flujos de grabación de PulseAudio, como los pide `libpulse` (`CREATE_RECORD_STREAM`, `CORK`,
    `FLUSH`, `GET_RECORD_LATENCY`, `SET_RECORD_STREAM_BUFFER_ATTR`);
  - mientras alguien graba, lee el dispositivo sin bloquear a 48000 Hz, 16 bits y estéreo, y da lo
    leído a cada flujo en su formato (`convert::Encoder`, la vuelta del remuestreo de W1);
  - el dispositivo de captura está abierto solo mientras alguien graba.

**Cómo se probará** (la propuesta):
- QEMU graba de un fichero WAV fijo (`-audiodev wav` de entrada, o el `none` con silencio).
- `linux-check grabar` lee con ALSA, sin `alsa-lib`, en Hélix y en Linux, y las líneas «G2 ...» son
  las mismas.
- Lo grabado por un programa de Windows con `waveIn` coincide con la señal, muestra a muestra tras el
  cambio de formato.

**Al construirlo**: el protocolo de PulseAudio se prueba en el anfitrión (`cargo test -p helix-sound
--lib`, 19 pruebas): un flujo de grabación como lo pide Wine, sus bloques de un fragmento en float y
su tiempo. El driver y el núcleo compilan; nada se ha arrancado.

## E2 · Leer memorias y discos de Linux (construida el 2026-12-11, antes de fijar su prueba)

Una memoria formateada en Linux suele llevar ext4. D8 solo montaba FAT32 y exFAT, así que esa
memoria no se veía.

**Diseño**:
- **Dónde**: en el mismo servidor `fat` de D8, como su tercer sistema de ficheros
  (`helix-user/src/bin/fat/ext4.rs`, lógica pura). `volume.rs` lo sirve como sirve los otros dos. Lee
  ext2, ext3 y ext4, siempre de solo lectura: escribir da `EROFS`, como en exFAT.
- **Encontrarlo** (`volume::find`): el superbloque está en el byte 1024 de la memoria entera (sin
  tabla de particiones) o de la primera partición de su MBR o GPT que tenga uno.
- **Qué lee**, tal como lo guarda Linux 6.8:
  - el superbloque y los descriptores de grupo, de 32 y de 64 bits;
  - los inodos, con los nanosegundos y los bits de época de su parte extra: las fechas pasan de 2038
    como en `ext4_decode_extra_time`;
  - los ficheros:
    - árboles de *extents* de cualquier profundidad, con los no inicializados leídos como ceros;
    - los mapas de bloques de ext2 y ext3, hasta la triple indirección;
    - los huecos, leídos como ceros;
  - las carpetas, como listas de entradas. Las de índice (*htree*) también: sus bloques de índice
    son entradas vacías para quien lee en lineal, como las hizo Linux.
- **Qué rechaza al montar**: compresión, datos dentro del inodo (*inline data*), cifrado,
  `casefold`, `meta_bg` y el diario en otro dispositivo.
- **Qué no muestra**: enlaces simbólicos, dispositivos, sockets y tuberías.
- **Lo que ven los programas**:
  - el modo y los enlaces de cada fichero son los suyos;
  - el dueño es la persona, como en FAT: los uid escritos en una memoria son de otra máquina;
  - el número de inodo es el de ext4 (más `LAYER_INODES`), así que los enlaces duros son un mismo
    fichero abierto;
  - los nombres son bytes y distinguen mayúsculas.
- **El protocolo de los medios** (`media-protocol.rs`):
  - `MEDIUM` dice el tipo (ext2, ext3 o ext4, como `blkid`);
  - `MEDIUM` dice también el número de serie entero: en ext4 es el UUID, de 36 caracteres;
  - una memoria sin etiqueta se monta en `/media/<UUID>`, como con udisks;
  - la respuesta pasa de 88 a 112 bytes.

**Cómo se probará** (la propuesta): `ONLY=D8` con una tercera memoria, ext4. Hélix y Linux muestran
lo mismo de ella: modos, enlaces, tamaños, fechas y SHA-256. En una máquina, una memoria de verdad
formateada en Linux.

**Al construirlo** se probó en el anfitrión.
- **Las imágenes**: `kernel/e2-images.sh` hace cuatro con `mke2fs -d` de e2fsprogs (en el Mac,
  `brew install e2fsprogs`), todas desde el mismo árbol:
  - ext4 de 4 KiB;
  - la misma en una partición MBR;
  - ext2 de 1 KiB con inodos de 128 bytes;
  - ext3.
- **Lo que comprueban las pruebas**
  (`rustc --edition 2024 --test kernel/helix-user/src/bin/fat/tests.rs -o target/fat-tests && target/fat-tests e2_`,
  6 pruebas): cada fichero y cada carpeta de las cuatro imágenes contra el árbol, con modo, enlaces,
  tamaño, fecha y SHA-256. Además:
  - una carpeta de 3000 ficheros convertida en *htree* por `e2fsck -D`;
  - un fichero disperso de 70 MiB, que en ext4 es un árbol de profundidad 1 y en ext2 llega a la
    triple indirección;
  - un *extent* no inicializado (`debugfs fallocate`);
  - una fecha de 2040;
  - un enlace duro;
  - un nombre de 255 bytes.
- **Las fechas**: `mke2fs -d` (1.47) no guarda los nanosegundos y corta en 2038. El guion las vuelve
  a escribir con `debugfs` como las escribe Linux.

El servidor y el núcleo compilan. Nada se ha arrancado.

## La octava tanda: un sistema que se usa de verdad (desde el 2026-12-11)

Con la séptima tanda construida, la octava busca huecos del día a día al mirar el código, no solo
lo que los programas pidieron.

| Pieza | Qué es | Estado |
|---|---|---|
| T3 | Las fechas de los ficheros: cada uno las suyas, y `utimensat` las cambia | construida, sin probar en una máquina (2026-12-11) |
| K3 | `fork` con copia al escribir: las páginas se copian cuando alguien escribe, no al hacer el hijo | construida, sin probar en una máquina (2026-12-11) |
| N2 | IPv6 en la pila de red: N2a, la capa IPv6; N2b, UDP y TCP sobre ella; N2c, los sockets `AF_INET6` | construida: N2a y N2b probadas en el anfitrión, N2c sin probar en una máquina (2026-12-11) |
| C3 | Las llamadas de Linux que aún faltan (`preadv`, `pwritev`, `getcpu`, `personality`...) | construida, sin probar en una máquina (2026-12-11) |
| V2 | virtio-gpu: la pantalla con su driver (resolución, cursor) | propuesta |

## C3 · Las llamadas que faltaban (construida el 2026-12-11, antes de fijar su prueba)

Un repaso de las llamadas de Linux que la personalidad aún no tenía y que usan programas de
verdad. Se descartaron las de depuración (`ptrace`, `process_vm_readv`), `io_uring` y `seccomp`,
que son piezas aparte. Lo que se hizo, todo en `linux.rs`:
- **Lecturas y escrituras**:
  - `preadv` y `pwritev`, en un desplazamiento;
  - `preadv2` y `pwritev2`: con -1 son `readv` y `writev`; sus banderas `RWF_*` se aceptan, y las
    que Linux no tiene dan `EOPNOTSUPP`.
- **Ficheros**:
  - `sync_file_range`: lo escrito llega al disco con su commit, como con `fsync`;
  - `readahead`: no hace nada que se note, como en un sistema de ficheros en memoria;
  - `fchmodat2`, el de la glibc 2.39 para `chmod -h`. `fs` no sigue el último enlace con `CHMOD` y
    `length` 1, y a un enlace le da `EOPNOTSUPP`, como Linux.
- **El proceso**:
  - `getcpu`: la CPU en que corre, y el nodo 0;
  - `personality`: se guarda y se dice, sin cambiar nada (`setarch` y `gdb` la ponen);
  - `ioprio_get` e `ioprio_set`: todos son `IOPRIO_CLASS_BE` 4, la de Linux; la clase pedida se
    toma sin efecto, y tiempo real pide una capacidad que nadie tiene;
  - `sched_getattr` y `sched_setattr`: `SCHED_OTHER` (también `BATCH` e `IDLE`); las de tiempo
    real, `EPERM`;
  - `vhangup`: `EPERM`.
- **`membarrier`**, que usan los JIT (.NET, Java) y liburcu:
  - las órdenes globales y privadas, con su registro previo como en Linux;
  - la barrera es un vaciado de TLB a cada CPU que corre el proceso, cuya interrupción serializa
    (`tlb.rs`).
- **NUMA**: `get_mempolicy`, `set_mempolicy` y `mbind`, con un solo nodo y `MPOL_DEFAULT`
  (Java y .NET los piden al arrancar).
- **`epoll_pwait2`**: `epoll_pwait` con un `timespec`, que se lee solo la primera vez, como el
  límite de `epoll_pwait`.
- **N4.3**: `linux-check odd` sabe que 441 y 452 existen ya.

**Cómo se probará** (la propuesta): un modo de `linux-check` con cada llamada contra Linux
(`ONLY=BOTH PIECE=C3`): sus resultados y errores, no sus tiempos.

**Al construirlo**: el núcleo, `fs` y `linux-check` compilan, y clippy no dice nada del código
nuevo. Nada se ha arrancado.

## N2c · Los sockets `AF_INET6` (construida el 2026-12-11, antes de fijar su prueba)

**Diseño**, como el `ipv6(7)` de Linux (`sockets.rs`):
- **Las direcciones**: dentro, toda dirección IP es de 16 bytes (`Address`, la IPv4 mapeada), y se
  pasa tal cual a la tarea `net` (N2b). Cada socket IP sabe su familia (`AF_INET` o `AF_INET6`) y
  si es `IPV6_V6ONLY`.
- **`socket(AF_INET6, …)`**: TCP y UDP. El ping es aún solo de IPv4, y un socket crudo de IPv6 da
  `EPROTONOSUPPORT`.
- **Lo que llega en un `sockaddr`**:
  - `bind`, `connect` y `sendto` leen un `sockaddr_in` o un `sockaddr_in6` (de 24 bytes al menos,
    `SIN6_LEN_RFC2133`) por su propia familia;
  - la familia tiene que ser la del socket (`EAFNOSUPPORT` si no);
  - en uno de IPv6, una dirección IPv4 mapeada vale, salvo con `IPV6_V6ONLY` (`ENETUNREACH`).
- **Lo que se da en un `sockaddr`** (`getsockname`, `getpeername`, `accept`, `recvfrom`,
  `recvmsg`): en la forma de la familia del socket (`sockaddr_for`, `name_of`). Un cliente IPv4 de
  un socket IPv6 sale mapeado, y lo aceptado hereda la familia y `V6ONLY` del que escucha.
- **El bucle local**: `::1` es la misma tubería del núcleo que 127.0.0.1, con los mismos puertos,
  como en Linux. «Cualquiera» es `::` o 0.0.0.0.
- **Opciones**:
  - `IPV6_V6ONLY` se pone y se lee;
  - `IPV6_UNICAST_HOPS`, `IPV6_MULTICAST_HOPS`, `IPV6_RECVPKTINFO`, `IPV6_TCLASS` e `IPV6_RECVERR`
    se aceptan sin cambiar nada (como las de IPv4 de N15);
  - `SO_DOMAIN` dice la familia.
- **Lo que falta**: `/proc/net/if_inet6` y netlink aún no dicen las direcciones IPv6 de la tarjeta.
  Por eso `getaddrinfo` con `AI_ADDRCONFIG` sigue prefiriendo IPv4, lo prudente mientras IPv6 no se
  ha probado en una máquina. Quien pide IPv6 de forma explícita (`curl -6`, una dirección literal)
  ya lo tiene.

**Cómo se probará** (la propuesta): en QEMU con IPv6 en la red de usuario, `curl -6` a un servidor
del anfitrión, y un servidor en Hélix escuchando en `::` al que se conectan un cliente IPv4 y uno
IPv6 (con `IPV6_V6ONLY` y sin él). Además, un modo de `linux-check` con los nombres que dan
`getsockname` y `accept` en las dos familias, comparados con Linux.

**Al construirlo**: el núcleo compila, y clippy no dice nada del código nuevo. Nada se ha arrancado.

## N2b · UDP y TCP sobre IPv6 (construida el 2026-12-11, antes de fijar su prueba)

**La pila dual** (`helix-net`), como los sockets de Linux por dentro:
- **Direcciones**: una dirección de transporte (`Addr`) son 16 bytes: las de IPv6 tal cual, las de
  IPv4 mapeadas (`::ffff:a.b.c.d`). La usan las conexiones TCP, los sockets UDP y la API (`tcp_connect`,
  `tcp_accept`, `udp_send_to`, `udp_recv_from`, `local`, `remote`). Las capas de IPv4 (ARP, DHCP,
  ICMP) siguen con `Ip`.
- **TCP**:
  - un segmento se escribe igual para las dos familias (`link::write_tcp`);
  - su suma de comprobación (con su pseudo-cabecera) y su envoltorio son de su familia;
  - sobre IPv6 sale desde la dirección de la conexión (`Ipv6::send_as`);
  - el MSS es de 1440 sobre IPv6 y 1460 sobre IPv4 (RFC 8200: su cabecera tiene 20 bytes más; con
    1460, un segmento lleno no cabía en la trama).
- **UDP sobre IPv6**: con su suma de comprobación siempre, y un datagrama sin ella se descarta (RFC
  8200 8.1).
- **Entrada**: lo que llega por IPv6 a una dirección nuestra (`Ipv6::delivered`) va a TCP o a UDP.
- **Un mismo puerto** escucha y recibe de las dos familias.
- **El protocolo** entre el núcleo y la tarea `net` (`net-protocol.rs`) lleva direcciones de 16
  bytes. Las peticiones pasan de 24 a 36 bytes y las respuestas de 28 a 52 (caben en un mensaje de
  64). El ping (ICMP en crudo) sigue siendo de IPv4.

**Lo que falta** (N2c, la personalidad):
- los sockets `AF_INET6`: `sockaddr_in6`, `IPV6_V6ONLY` y las direcciones mapeadas en un socket dual;
- `::1`, que, como 127.0.0.1, es de la propia personalidad.

Hasta entonces, el núcleo convierte en la frontera y los programas siguen viendo solo IPv4.

**Al construirlo**:
- 3 pruebas nuevas en el anfitrión (`cargo test -p helix-net --test ipv6_transport`) con dos pilas
  en un mismo enlace, por sus direcciones de enlace local, y el descubrimiento de vecinos entre
  ellas:
  - UDP de ida y vuelta;
  - TCP con 5000 bytes y una respuesta;
  - un mismo puerto que acepta una conexión IPv4 y otra IPv6;
- la red de pruebas reparte ahora la multidifusión de IPv6 (`33:33:...`) a todas las pilas;
- las pruebas de antes comparan direcciones de transporte (`.into()`);
- las 50 pruebas de `helix-net` pasan, y el núcleo y la tarea `net` compilan.

## N2a · IPv6 en la pila (construida el 2026-12-11, antes de fijar su prueba)

La pila de red de Hélix (`helix-net`, N15) era solo IPv4. N2 se hace en dos partes, porque la
dirección de cuatro bytes (`Ip`) recorre la pila, el protocolo entre el núcleo y la tarea `net` y
los sockets de la personalidad:
- N2a, esta: la capa IPv6 de cada tarjeta;
- N2b: UDP y TCP sobre IPv6 y los sockets `AF_INET6`.

**Diseño** (`helix-net/src/ipv6.rs`, «sans-IO» como el resto de la pila, de los RFC):
- **Direcciones**:
  - la de enlace local (`fe80::/64` con la MAC como EUI-64, RFC 4291);
  - una por cada prefijo que da un router con la bandera A (SLAAC, RFC 4862);
  - cada una se comprueba antes de usarla (DAD: una solicitud de vecino desde `::`, un segundo). Si
    otro la tiene, no se usa.
- **Routers**: tres solicitudes, cuatro segundos aparte (RFC 4861 6.3.7). De su anuncio salen:
  - el router por defecto (su vida);
  - los prefijos;
  - la MTU;
  - los servidores DNS (RDNSS, RFC 8106).

  Solo cuenta un anuncio con límite de saltos 255 y desde una dirección de enlace local.
- **Vecinos** (RFC 4861 7):
  - quién tiene una dirección: solicitudes a su grupo de nodo solicitado, tres a un segundo,
    mientras sus paquetes esperan (hasta ocho);
  - la respuesta a quien pregunta por una nuestra;
  - un paquete fuera del enlace va al router.
- **ICMPv6**: se contesta al eco (RFC 4443).
- **En la pila** (`lib.rs`):
  - cada tarjeta acepta las tramas de sus grupos (`33:33:...`) y el tipo `0x86DD`;
  - `up`, `down` y el cable arrancan o paran su IPv6;
  - sus temporizadores van con los demás;
  - `Stack::ipv6_on(i)` dice lo que tiene.
- **Lo que no hace aún**: UDP y TCP (N2b), direcciones de privacidad (RFC 8981), DHCPv6,
  fragmentos y cabeceras de extensión.

**Al construirlo**: 5 pruebas en el anfitrión (`cargo test -p helix-net --test ipv6`) con un router
hecho del RFC:
- la dirección de enlace local y su DAD;
- las solicitudes al router (a los 1, 5 y 9 segundos, y no más);
- SLAAC desde un anuncio, con RDNSS y MTU, y el anuncio falso (límite de saltos 64) que no cuenta;
- vecinos en los dos sentidos, con el paquete que espera, y fuera del enlace por el router;
- el eco;
- el vecino que nunca contesta (tres solicitudes y nada más);
- un duplicado.

Las 47 pruebas de `helix-net` pasan. Dos pruebas de IPv4 (`dhcp.rs`, `arp_icmp.rs`) contaban todas
las tramas que salían: ahora dejan aparte las de IPv6 (`Kind::Ipv6`).

**Cómo se probará** (la propuesta, con N2b): en QEMU, el usuario de red da IPv6 (`ipv6=on`, su
anuncio). Hélix toma su dirección, contesta a `ping6` desde el anfitrión y, con N2b, `curl -6`.

## K3 · `fork` con copia al escribir (construida el 2026-12-11, antes de fijar su prueba)

`fork` copiaba cada página privada del padre al hacer el hijo. Un hijo de Python, de WebKit o del
`sh` que enseguida hace `execve` copiaba así decenas o cientos de MiB para tirarlos al momento.

**Diseño** (`memory.rs`, como el copy-on-write de Linux):
- **Al hacer el hijo**, una página privada que se puede escribir no se copia. Los dos la tienen, de
  solo lectura, y la sujetan los dos (`SHARED`, `hold`). Las marcas son dos bits del que la CPU no
  hace caso:
  - `PRIVATE`: memoria privada cuyo marco comparte `fork`;
  - `COPY_ON_WRITE`: que, además, se puede escribir.

  La entrada del padre cambia también, y las CPUs que corren el padre olvidan la vieja (`tlb.rs`).
  Las páginas privadas de solo lectura (el código que alterna con W^X, lo protegido con
  `mprotect`) se siguen copiando, como antes.
- **La primera escritura** (de quien sea) da a esa página un marco suyo (`break_cow`). Si nadie
  más lo sujeta ya, es el mismo, sin copiar. Queda escribible y nunca ejecutable (W^X).
- **Quien escribe en ella**:
  - el programa (un fallo de página de escritura, `linux::fault`);
  - el núcleo al copiar a su memoria (`copy_user`, por `linux::demand`);
  - el núcleo en otro espacio (`processes::write_in`: el número del hilo hijo tras `fork`).
- **`mprotect`**: una página compartida así sigue de solo lectura. Pedirla escribible solo le pone
  `COPY_ON_WRITE`.
- **Soltarla** (`munmap`, `madvise`, el final del proceso) es dejar de sujetarla: el último la
  libera.

**Cómo se probará** (la propuesta):
- los casos de N7 y N8 (`fork`, `execve`, hilos) y los arranques que más hacen `fork` (el escritorio,
  Wine) siguen pasando;
- un modo de `linux-check` comprueba que padre e hijo no ven lo que escribe el otro, también tras
  `mprotect` y con `fork` de un hijo de un hijo;
- se mide lo que cuesta `fork` de un proceso grande, antes y después.

**Al construirlo**: el núcleo compila, y clippy no dice nada del código nuevo. Nada se ha arrancado.
Es de lo más delicado de esta tanda: toca la memoria de todos los procesos.

## T3 · Las fechas de los ficheros (construida el 2026-12-11, antes de fijar su prueba)

Todos los ficheros de la capa escribible tenían la misma fecha, la del disco (`MTIME`, el
2026-11-02), y `utimensat` no cambiaba nada. Así no funcionaban:
- `make`, que compara fechas;
- `rsync`, `tar` y `cp -p`, que las guardan;
- las vigilancias de GLib que miran cada poco;
- `ls -l`, que daba la misma fecha a todo.

**Diseño**:
- **La hora**: el núcleo pone la hora (`CLOCK_REALTIME`) en cada mensaje de petición al servidor de
  ficheros, tras los 48 bytes de la petición (`NOW_AT`). No hacía falta cambiar `Request`, que
  tiene 36 literales.
- **Las tres fechas**: los atributos tienen ahora también el último acceso y el último cambio de
  estado (`ATTRIBUTES` pasa de 48 a 72 bytes). Un servidor que no las guarda (`fat`) da 0, que el
  núcleo lee como «la de modificación».
- **En `fs`**: cada nodo de la capa tiene sus tres fechas, que cambian como en Linux:
  - escribir o vaciar cambia modificación y estado;
  - hacer, quitar o renombrar algo cambia las de su carpeta;
  - `chmod`, `chown`, `link` y renombrar cambian el estado de lo tocado;
  - una carpeta del disco que cambia guarda sus fechas aparte (`dir_times`) hasta el commit.
- **`SETTIMES`** (para `utimensat`, `futimens`, `utimes`, `utime` y `futimesat`):
  - pone acceso y modificación, con `UTIME_NOW` y `UTIME_OMIT`;
  - fechas explícitas solo las pone el dueño; «ahora», también quien puede escribir el fichero;
  - un fichero del disco se copia antes a la capa.
- **En el disco** (mejora 7): el commit escribe la fecha de modificación de cada fichero y de cada
  carpeta (antes, `MTIME`). El disco no tiene sitio para las otras dos: tras reiniciar, son la de
  modificación.

**Cómo se probará** (la propuesta): un modo de `linux-check` que escribe, renombra, cambia permisos y
pone fechas, y compara con `stat` qué fechas avanzan y cuáles no, en Hélix y en Linux
(`ONLY=BOTH PIECE=T3`; las horas no, el orden sí). Y `make` de un proyecto de dos ficheros, dos
veces.

**Al construirlo**: el núcleo, `fs` y `fat` compilan, y clippy no dice nada del código nuevo. Nada
se ha arrancado. Ojo al integrar: las pruebas que comparan un disco tras un commit con uno esperado
(la mejora 7) verán fechas de verdad donde antes estaba `MTIME`.

## La séptima tanda: lo que los programas de Linux esperan del núcleo (desde el 2026-12-11)

Con la sexta tanda construida, Marcos pidió seguir sin parar. Esta tanda sale, como C2, de lo que
los programas de verdad pidieron en los arranques y se les negó, y de lo que un escritorio usa a
diario. Como las anteriores de este día, cada pieza se construye antes de fijar su prueba.

| Pieza | Qué es | Estado |
|---|---|---|
| I2 | inotify: los programas se enteran de lo que cambia en los ficheros (GLib, dbus-daemon, WebKit) | construida, su lógica probada en el anfitrión, sin probar en una máquina (2026-12-11) |
| P2 | pidfd y waitid: esperar a un proceso por un descriptor (GLib, Python) | construida, sin probar en una máquina (2026-12-11) |
| T2 | Los temporizadores de POSIX (`timer_create` y los suyos) | construida, sin probar en una máquina (2026-12-11) |
| F2 | Tuberías con nombre (`mkfifo`) | construida, sin probar en una máquina (2026-12-11) |
| L2 | Enlaces duros en la capa escribible (`link`, `linkat`) | construida, sin probar en una máquina (2026-12-11) |
| M2 | Memoria compartida de System V (`shmget`; el MIT-SHM de X11) | construida, sin probar en una máquina (2026-12-11) |
| S3 | `sendfile`, `splice` y `copy_file_range` dentro del núcleo | construida, sin probar en una máquina (2026-12-11) |

## I2 · inotify (construida el 2026-12-11, antes de fijar su prueba)

GLib vigila las carpetas que muestran Archivos y el selector de ficheros de GTK, dbus-daemon su
configuración y WebKit sus ficheros. Hasta I2 les llegaba `ENOSYS` (34 veces en los arranques), y
volvían a mirar cada poco o no se enteraban de los cambios.

**Diseño**:
- **La lógica**, aparte y sin nada del núcleo (`helix-kernel/src/inotify_logic.rs`), como en
  fsnotify de Linux 6.8:
  - una instancia tiene vigilancias (una ruta y los eventos que quiere) y una cola;
  - se lee como `struct inotify_event`: el nombre con ceros hasta un múltiplo de 16 bytes, y
    `EINVAL` si no cabe ni el primero;
  - un cambio llega a las vigilancias de lo que cambió (sin nombre) y a las de su carpeta (con su
    nombre), primero la carpeta;
  - borrar da `IN_DELETE` a la carpeta, e `IN_DELETE_SELF` e `IN_IGNORED` a lo borrado;
  - renombrar da `IN_MOVED_FROM` e `IN_MOVED_TO` con una misma galleta, e `IN_MOVE_SELF`. Las
    vigilancias de lo movido, y las de debajo, lo siguen. Lo que había en el destino se va;
  - un evento igual al último sin leer no se repite. Pasados 16384, un solo `IN_Q_OVERFLOW`;
  - `IN_ONESHOT`, `IN_MASK_ADD`, `IN_MASK_CREATE`, `IN_ONLYDIR` e `IN_DONT_FOLLOW`, como Linux;
  - las vigilancias son rutas absolutas, no inodos. Todo cambio de un programa de Linux pasa por la
    personalidad con su ruta.
- **El núcleo** (`inotify.rs`):
  - las cuatro llamadas (`inotify_init`, `inotify_init1`, `inotify_add_watch`,
    `inotify_rm_watch`);
  - el descriptor `What::Inotify`: `read` (espera o `EAGAIN`), `poll`, `select` y `epoll`, y
    `FIONREAD`;
  - `inotify_add_watch` pide que la ruta exista y que el proceso pueda leerla, como Linux.
- **De dónde salen los eventos**: de la personalidad (`linux.rs`), cuando una llamada que cambia
  algo termina bien:
  - abrir (y crear: `fs` dice ahora en `CREATE` si hizo el fichero, un byte tras la ruta);
  - leer y escribir; vaciar o alargar; cerrar (`IN_CLOSE_WRITE` si se abrió para escribir);
  - hacer y quitar ficheros, carpetas, enlaces y nombres de sockets; renombrar;
  - permisos, dueño y fechas;
  - una memoria USB que llega o se va (`/media/<nombre>`; `IN_UNMOUNT` a lo vigilado dentro).
- **Lo que no se ve**: lo que cambian las tareas de Hélix por su cuenta (el servidor de una memoria
  USB, el propio núcleo), salvo el montaje de las memorias. Y `IN_ISDIR` al renombrar o cambiar
  permisos solo si las vigilancias saben que es una carpeta: la personalidad no lo pregunta.
- **Lo que cuesta**: sin ninguna instancia, cada cambio mira una lista vacía y sigue.

**Cómo se probará** (la propuesta): un modo de `linux-check` que vigila una carpeta y hace en ella
lo de las pruebas, en Hélix y en Linux (`ONLY=BOTH PIECE=I2`), con las líneas «I2 ...» iguales.
Además, el escritorio: Archivos ve aparecer un fichero que hace la terminal.

**Al construirlo**: la lógica tiene 7 pruebas en el anfitrión, que se escribieron con lo que hace
Linux (`kernel/inotify-test.rs`; `check.sh` las corre). Prueban:
- una carpeta y sus hijos;
- el orden carpeta y fichero;
- un renombrado con sus vigilancias, y uno sobre un fichero vigilado (como guardan los programas);
- las máscaras y las banderas;
- la cola, con nombres rellenados y el desbordamiento;
- una memoria USB que se va.

El núcleo y `fs` compilan, y clippy no dice nada del código nuevo. Nada se ha arrancado.

## S3 · Copias dentro del núcleo (construida el 2026-12-11, antes de fijar su prueba)

`sendfile`, `splice`, `tee` y `copy_file_range` daban `ENOSYS`. Las piden:
- el `cp` de coreutils 9 (primero `copy_file_range`);
- el `shutil` de Python y el `cat` de BusyBox (`sendfile`: 31 veces en los arranques).

Con `ENOSYS` copiaban por un búfer suyo: funcionaba, pero cada byte pasaba dos veces por su memoria.

**Diseño** (`copy.rs`):
- **Entre qué**: ficheros del disco (por el servidor de ficheros, 64 KiB por petición) y tuberías,
  con nombre o sin él (`pipes.rs` tiene ahora `take` y `put` para el núcleo). Con un socket dan
  `EINVAL`: el programa lo copia él, como cuando Linux se lo dice.
- **Cada llamada, como en Linux**:
  - `sendfile`: de un fichero a un fichero o a una tubería;
  - `copy_file_range`: de fichero a fichero;
  - `splice`: con una tubería en algún lado (y no la misma en los dos);
  - `tee`: de tubería a tubería, dejando lo copiado en la primera.

  Con un desplazamiento dado, se lee o se escribe allí (como `pread`/`pwrite`) y se avanza; sin él,
  por la posición del fichero.
- **Varias peticiones y esperas**: lo hecho, lo leído aún sin poner y la petición que se espera son
  de la tarea (`Task::copying`). La llamada, repetida, sigue donde iba, porque `ask` da la respuesta
  pendiente a quien la pida. Lo leído nunca se pierde: espera a que haya sitio.
- **Señales**: una señal antes de esperar termina la llamada con lo movido (`EINTR` si nada), y no
  deja estado viejo.
- **inotify**: `IN_ACCESS` para el fichero leído, `IN_MODIFY` para el escrito.

**Cómo se probará** (la propuesta): un modo de `linux-check` con las cuatro llamadas entre ficheros y
tuberías, con y sin desplazamiento, con la tubería llena y `SPLICE_F_NONBLOCK`, en Hélix y en Linux
(`ONLY=BOTH PIECE=S3`). Además, `cp` de un fichero grande da lo mismo byte a byte.

**Al construirlo**: el núcleo compila, y clippy no dice nada del código nuevo. Nada se ha arrancado.

Con S3 queda construida la séptima tanda entera.

## M2 · Memoria compartida de System V (construida el 2026-12-11, antes de fijar su prueba)

La extensión MIT-SHM de X11 es `shmget` y `shmat`. Un cliente pone sus imágenes en un segmento y el
servidor (cada Xwayland de X1) las lee allí, sin copiarlas por el socket. Daban `ENOSYS`, y los
programas de X11 mandaban cada imagen por el socket.

**Diseño**, como Linux 6.8 (`shm.rs`):
- **Un segmento** son marcos del núcleo, a cero al principio. Los sujeta el segmento mientras
  existe, y cada sitio donde está unido (`memory::hold`, como el `MAP_SHARED` de la capa
  escribible). El último que suelta un marco lo libera.
- **`shmget`**: por clave o `IPC_PRIVATE`, con `IPC_CREAT` e `IPC_EXCL`, y los permisos como los de
  un fichero (U1). El más grande es de 1 GiB, y como mucho hay 4096 segmentos.
- **`shmat` y `shmdt`**:
  - donde lo pondría `mmap`, o en una dirección (`SHM_RND`; `SHM_REMAP` para quitar lo que hubiera);
  - de solo lectura con `SHM_RDONLY`;
  - la región lleva la marca `SHM`: `mremap` no la mueve, y `shmdt` la encuentra donde se unió.
- **Con los procesos**: las uniones pasan a un hijo con `fork` (su memoria ya tiene las páginas), y
  terminan con `execve` y con el final del proceso.
- **`shmctl`**:
  - `IPC_STAT`, `SHM_STAT`, `IPC_SET`, `IPC_INFO` y `SHM_INFO`;
  - `IPC_RMID` le quita la clave en el acto, y el segmento se libera cuando nada lo tiene unido;
  - cambiarlo o quitarlo solo puede su dueño o quien lo creó.

**Cómo se probará** (la propuesta):
- un modo de `linux-check` con un segmento entre dos procesos (uno escribe, el otro lee),
  `IPC_RMID` con uniones, `fork` y `shmctl`, en Hélix y en Linux (`ONLY=BOTH PIECE=M2`);
- en X1, `xdpyinfo` dice que hay MIT-SHM, y `xterm` lo usa.

**Al construirlo**: el núcleo compila, y clippy no dice nada del código nuevo. Nada se ha arrancado.

## L2 · Enlaces duros (construida el 2026-12-11, antes de fijar su prueba)

`link` y `linkat` daban `ENOSYS`. Los usan `ln`, `git` (para algunos de sus objetos), `dpkg` y las
herramientas de copias. GLib guarda los ficheros así cuando puede: un fichero sin nombre
(`O_TMPFILE`) al que luego da nombre con `linkat` sobre `/proc/self/fd/N`.

**Diseño**:
- **En `fs`**:
  - un nodo de la capa escribible cuenta sus nombres (`Upper::names`, antes `named`). Se libera sin
    nombres ni *handles*, y `stat` da esa cuenta como `st_nlink`;
  - la operación nueva `LINK` da otro nombre al fichero de una ruta (siguiendo su último enlace con
    `AT_SYMLINK_FOLLOW`) o al que tiene abierto un *handle*;
  - un fichero del disco se copia antes a la capa, como para escribirlo, y sus *handles* pasan con
    él;
  - una carpeta no puede tener dos nombres (`EPERM`). Como el `protected_hardlinks` de Linux, solo
    da otro nombre quien puede leer y escribir el fichero;
  - renombrar un nombre sobre otro del mismo fichero no hace nada, como dice POSIX.
- **En el disco** (mejora 7): un fichero con varios nombres es un solo inodo, con su cuenta en
  `links`, y se escribe una sola vez. El fichero que un commit deja al disco sale de la capa solo
  si tiene ese único nombre.
- **En la personalidad**, `link` y `linkat`:
  - con `AT_EMPTY_PATH` y sin ruta, el fichero del descriptor;
  - con `/proc/self/fd/N` seguido, el del descriptor N;
  - los dos nombres en un mismo volumen (`EXDEV` si no, como `rename`);
  - inotify: `IN_CREATE` para el nombre nuevo, `IN_ATTRIB` para el fichero.

**Cómo se probará** (la propuesta): un modo de `linux-check` con `link`, `linkat` de las tres formas,
`O_TMPFILE` con nombre después, la cuenta de enlaces en `stat` y borrar uno de los dos nombres, en
Hélix y en Linux (`ONLY=BOTH PIECE=L2`). Y un commit (mejora 7): el fichero con dos nombres, tras
reiniciar.

**Al construirlo**: el núcleo y `fs` compilan, y clippy no dice nada del código nuevo. Nada se ha
arrancado.

## F2 · Tuberías con nombre (construida el 2026-12-11, antes de fijar su prueba)

`mkfifo` (el de coreutils y el de BusyBox) es `mknod` con `S_IFIFO`, y `mknod` daba `ENOSYS`. Las
tuberías con nombre las usan los guiones de la terminal y algunos programas para hablar entre sí.

**Diseño**:
- **El nombre** es del servidor de ficheros. `fs` tiene un nodo nuevo en la capa escribible
  (`Kind::Fifo`, `MODE_FIFO`, `DT_FIFO` en `getdents`). Se hace con `MKSOCK` y `length` 1, sin
  contenido, como el nombre de un socket. Tampoco va al disco en un commit: tras reiniciar no
  está.
- **`mknod` y `mknodat`**:
  - hacen una tubería con nombre, el nombre de un socket o un fichero vacío (`S_IFREG`), con los
    permisos menos la `umask`;
  - un dispositivo necesita una capacidad que nadie tiene (`EPERM`);
  - una carpeta es cosa de `mkdir` (`EPERM`, como Linux).
- **Lo que pasa por ella** es una tubería del núcleo (`pipes.rs`), una por inodo, mientras alguno
  de sus extremos está abierto (`fifo.rs`). Abrirla es como el `fifo_open` de Linux 6.8:
  - para leer y escribir, en el acto: un descriptor que es los dos extremos (`What::Fifo`);
  - para leer, en el acto con `O_NONBLOCK`; si no, cuando la abre quien escribe;
  - para escribir, cuando la abre quien lee; con `O_NONBLOCK` y sin lector, `ENXIO`.
- **Quien espera** ya tiene su extremo (Linux lo cuenta así), guardado en su tarea
  (`Task::fifo_pending`). El otro lado lo ve y sigue, y quien esperaba lo toma al repetir su
  llamada.
- **Lo que difiere de Linux**:
  - una señal que corta la espera suelta ese extremo y da `EINTR`, también con `SA_RESTART`
    (Linux la repetiría);
  - cuando no queda ningún extremo abierto, lo que había dentro se pierde, como en Linux.

**Cómo se probará** (la propuesta): un modo de `linux-check` con `mkfifo`, un lector y un escritor
que se esperan, `O_NONBLOCK` con y sin el otro lado, y `O_RDWR`, en Hélix y en Linux
(`ONLY=BOTH PIECE=F2`). Además, `mkfifo p; cat p & echo hola > p` en la terminal.

**Al construirlo**: el núcleo y `fs` compilan, y clippy no dice nada del código nuevo. Nada se ha
arrancado.

## T2 · Los temporizadores de POSIX (construida el 2026-12-11, antes de fijar su prueba)

`timer_create`, `timer_settime`, `timer_gettime`, `timer_getoverrun` y `timer_delete` daban
`ENOSYS`. Los usan la glibc para `SIGEV_THREAD` (un hilo suyo al que el núcleo manda la señal) y
programas que miden o repiten algo cada poco.

**Diseño**, como Linux 6.8, en `alarms.rs`, con el mismo hilo que el temporizador de `setitimer`:
- **De quién son**: cada temporizador es de un proceso, numerado desde 0. Un hijo no tiene ninguno, y
  `execve` los borra.
- **Relojes**: `CLOCK_REALTIME` (con `TIMER_ABSTIME`, sin el tiempo del firmware al arrancar),
  `CLOCK_MONOTONIC` y `CLOCK_BOOTTIME`. Los de CPU dan `EINVAL` (aún no), y los de alarma `EPERM`,
  como a quien no tiene `CAP_WAKE_ALARM`.
- **Qué hace al vencer**:
  - una señal al proceso (`SIGEV_SIGNAL`);
  - una señal a uno de sus hilos (`SIGEV_THREAD_ID`, lo que usa la glibc);
  - o nada (`SIGEV_NONE`).

  La señal lleva `SI_TIMER`, el número del temporizador, sus vencimientos de más y su `sigval`
  entero (la glibc pone ahí un puntero). `signals::Info` lleva ahora ese `value`.
- **Vencimientos de más**: si vence mientras su señal anterior sigue pendiente, esa señal cuenta uno
  más (`si_overrun`, `signals::overran`) y no se manda otra. `timer_getoverrun` los dice.
- **Sin retraso**: poner uno despierta al hilo (`kick`), que ahora duerme con `sched::nap`. Antes
  podía tardar hasta 100 tics.

**Cómo se probará** (la propuesta): un modo de `linux-check` con temporizadores de cada clase (uno
absoluto, uno periódico que vence de más mientras la señal está bloqueada, uno a un hilo) en Hélix
y en Linux (`ONLY=BOTH PIECE=T2`), comparando señales, `si_*` y vencimientos de más, no los tiempos.

**Al construirlo**: el núcleo compila, y clippy no dice nada del código nuevo. Nada se ha arrancado.

## P2 · pidfd y waitid (construida el 2026-12-11, antes de fijar su prueba)

GLib 2.80 vigila sus procesos hijos con `pidfd_open` (20 veces `ENOSYS` en los arranques: el
quiosco), y el asyncio de Python también. Con `ENOSYS` volvían a `SIGCHLD`. `waitid` no estaba.

**Diseño**, como Linux 6.8:
- **`pidfd_open(pid, flags)`** (`pidfd.rs`):
  - da un descriptor para un proceso, por el número de su primer hilo (`EINVAL` para un hilo que
    no lo es, `ESRCH` si no existe);
  - el descriptor siempre se cierra con `execve`, y `PIDFD_NONBLOCK` se acepta;
  - se puede leer (`POLLIN`) cuando el proceso ha terminado, recogido o no. `processes::ended`
    despierta a quien lo espera en `poll`, `select` o `epoll`;
  - leerlo da `EINVAL`, como en Linux.
- **`pidfd_send_signal(pidfd, sig, info, flags)`**: como `kill` a su proceso (`ESRCH` si ya
  terminó). `info` y `flags` solo valen nulos.
- **`waitid(idtype, id, infop, options, rusage)`** (`processes.rs`):
  - qué hijo: cualquiera, por su número, por su grupo o por un pidfd (`P_PIDFD`);
  - qué cambio: `WEXITED`, `WSTOPPED` o `WCONTINUED`;
  - lo dice en un `siginfo_t`: `SIGCHLD`, `CLD_EXITED`, `CLD_KILLED`, `CLD_STOPPED` o
    `CLD_CONTINUED`, con el número, el usuario, el estado y el tiempo de CPU del hijo;
  - lo recoge, salvo con `WNOWAIT`;
  - con `WNOHANG` y nada, 0 y un `siginfo_t` a cero; por un pidfd con `PIDFD_NONBLOCK`, `EAGAIN`;
  - `wait4` y `waitid` comparten la cuenta del tiempo de los hijos (C2).
- **N4.3**: `linux-check odd` sabe que 424 y 434 ya existen; sus ceros son un error propio (`EBADF`,
  `EINVAL`), no `ENOSYS`.

**Cómo se probará** (la propuesta): un modo de `linux-check` con un hijo que espera, un pidfd por el
que se vigila y se le manda una señal, y `waitid` de las cuatro formas, en Hélix y en Linux
(`ONLY=BOTH PIECE=P2`). Además, el quiosco no dice ya que le falta `pidfd_open`.

**Al construirlo**: el núcleo y `linux-check` compilan, y clippy no dice nada del código nuevo. Nada
se ha arrancado.

## E3 · Leer discos y memorias de Windows (construida el 2026-12-11, antes de fijar su prueba)

Un disco externo que viene de Windows lleva NTFS, y Hélix no lo leía.

**Diseño**:
- **Dónde**: es el cuarto sistema de ficheros del servidor `fat` (`helix-user/src/bin/fat/ntfs.rs`,
  lógica pura), siempre de solo lectura, como ext4.
- **Qué lee**, tal como lo escribe Windows y lo leen ntfs-3g y el `ntfs3` de Linux:
  - el sector de arranque, y la MFT donde dice su propio `$DATA`, también en trozos;
  - cada registro con su secuencia de actualización (*fixups*);
  - atributos residentes o no, sus listas de tramos (con huecos) y las listas de atributos, que
    reparten un fichero por varios registros;
  - las fechas de `$STANDARD_INFORMATION`, en unidades de 100 ns;
  - el `$DATA` sin nombre: dentro del registro, en clusters, disperso, con ceros pasado su tamaño
    inicializado, o comprimido con LZNT1, por unidades de 16 clusters;
  - las carpetas, por su índice `$I30`: la raíz y los bloques INDX, un árbol B recorrido en orden.
- **Lo que no muestra**:
  - los metaficheros (`$MFT`, `$Volume`, `$Extend` y demás registros por debajo del 16);
  - los nombres DOS (un fichero con nombre largo y corto sale una vez);
  - los enlaces: puntos de reanálisis de tipo enlace simbólico o unión, y los ficheros especiales
    de Interix que ntfs-3g lee como enlaces, tuberías o dispositivos. libntfs-3g hace así sus
    enlaces simbólicos.
- **Lo que lista y no puede leer** (`EIO`): ficheros cifrados (EFS), y los que tienen los datos en
  otra parte (los compactos de Windows, los marcadores de OneDrive).
- **Lo que ven los programas**:
  - el modo y los enlaces, como en FAT: carpetas 0700 y ficheros 0600 (0400 si son de solo
    lectura), de la persona;
  - los nombres, tal cual, distinguiendo mayúsculas, como ntfs-3g y `ntfs3` por defecto;
  - el número de serie, los 64 bits en hexadecimal, como `blkid`;
  - en `media-protocol.rs`, el tipo `MEDIUM_NTFS`.
- **Cómo lee**: un fichero de NTFS se lee con `Ntfs::read`, no por el camino de clusters de los
  demás. Los datos residentes están dentro del registro, cuyos últimos bytes en el disco son los
  *fixups*, y los comprimidos hay que descomprimirlos.

**Cómo se probará** (la propuesta): `ONLY=D8` con una memoria NTFS. Hélix y Linux (`ntfs3`) muestran
lo mismo de ella. En una máquina, un disco de verdad de Windows 11, con sus ficheros compactos.

**Al construirlo** se probó en el anfitrión.
- **Las imágenes** (`kernel/e3-images.sh`, en un contenedor de `helix-os-builder`, sin FUSE):
  - las hacen el `mkntfs` y la libntfs-3g de Ubuntu (`kernel/e3-tools.txt`, con su SHA-256);
  - libntfs-3g se llama desde Python con `ctypes` (`kernel/e3-fill.py`), sin compilador;
  - son cuatro: clusters de 4 KiB, la misma en una partición MBR, clusters de 512 bytes y de
    64 KiB (en esta, un bloque de índice es menor que un cluster, y sus VCN cuentan 512 bytes);
  - ntfs-3g comprueba cada una (`ntfsfix -n`) y dice que están las partes difíciles (`ntfsinfo`):
    un fichero comprimido, uno disperso y uno con lista de atributos.
- **Lo que comprueban las pruebas**
  (`target/fat-tests e3_`, 6 pruebas): cada fichero y cada carpeta de las cuatro contra lo que
  libntfs-3g escribió, con modo, enlaces, tamaño, fecha y SHA-256. En ellas hay:
  - ficheros dentro del registro y en clusters;
  - uno disperso;
  - una carpeta comprimida (una unidad que comprime, una que no y una de ceros);
  - un fichero de 900 islas cuya lista de tramos necesita una lista de atributos;
  - una carpeta de 3000 ficheros (un índice de más de un nivel);
  - un nombre de 255 caracteres, un enlace duro, un enlace simbólico y un nombre DOS;
  - los atributos de solo lectura y oculto;
  - fechas de 1969 y de 2040.

  Además, LZNT1 y las listas de tramos con vectores hechos a mano.
- **Lo que salió al probar**: los enlaces simbólicos de libntfs-3g son de Interix, no puntos de
  reanálisis, y el lector los mostraba como ficheros.

El servidor y el núcleo compilan. Nada se ha arrancado.

## C2 · Lo que los programas de Linux pedían y se les negaba (construida el 2026-12-11, antes de fijar su prueba)

Cada llamada que la personalidad Linux no tiene da `ENOSYS`, y el núcleo lo dice la primera vez
(«asked for … not in Hélix yet»). Los registros de los arranques anteriores dicen qué pedían los
programas de verdad. Contando las veces y quién pedía cada llamada:
- `mremap` (34): el `realloc` de la glibc y de musl con bloques grandes (Python, el quiosco,
  `helix-install`).
- `inotify_init1` (34): GLib, dbus-daemon y WebKit.
- `sendfile` (31): el `cat` de BusyBox.
- `pidfd_open` (20): GLib.
- Los atributos extendidos (32): Wine y WebKit.
- `capget` (10): dbus-daemon.
- `name_to_handle_at` (8): Wine.
- `times` (6): Wine.

`rseq` y `clone3` las prueba la glibc, y con `ENOSYS` hace lo de antes. Las de 335 en adelante que
salen 6 veces son `linux-check odd`, que las pide todas (N4.3).

**Qué se hizo**, todo en la personalidad (`linux.rs`, `processes.rs`, `procfs.rs`, `sched.rs`,
`memory.rs`):
- **`mremap`**, como el de Linux 6.8:
  - una región de `mmap` se hace más pequeña (se quita su final), más grande (en su sitio, si detrás
    no hay nada; si no, en otro con `MREMAP_MAYMOVE`) o se mueve (`MREMAP_FIXED`; con
    `MREMAP_DONTUNMAP` el sitio viejo sigue reservado y vacío);
  - sus páginas se mueven, no se copian: cada entrada de la tabla pasa a su sitio nuevo
    (`memory::move_page`), y las demás CPUs que corren ese espacio vacían su TLB antes de volver,
    como en la mejora 13;
  - solo crece la memoria anónima. Una región que mapea un fichero (la marca nueva `MAPS_FILE`)
    tiene todas sus páginas desde `mmap`, y nada llenaría lo nuevo: `ENOMEM`, como cuando Linux no
    puede, y el programa hace otra cosa (SQLite, por ejemplo);
  - la del *framebuffer* no se mueve (`EINVAL`), porque las consolas saben dónde está;
  - lo que no es una región de `mmap` (los segmentos del programa, el *break*, la pila) da `EFAULT`.
- **`msync`**: no hay nada que escribir. Un mapeo compartido de la capa escribible son las páginas
  del propio servidor; lo que llega al disco va con `fsync` (mejora 7). Comprueba lo que comprueba
  Linux.
- **El tiempo de CPU**, que no existía: `clock()` de la glibc daba el tiempo desde el arranque.
  - Se cuenta como la contabilidad por tics de Linux: cada tic del temporizador de una CPU se apunta
    al hilo que encontró corriendo, en el anillo 3 o en el núcleo (`sched::tick`, `Task::charge`).
    Se apunta en el hilo y en su proceso, así que los hilos que terminaron siguen contando.
  - `wait4` suma al padre el tiempo del hijo y el de los hijos que recogió el hijo, y da su
    `rusage` (antes, ceros).
  - Lo leen `times` (Wine), `getrusage` (con `ru_maxrss`, la memoria más alta vista),
    `clock_gettime` y `clock_getres` de los relojes de CPU (2, 3, y los de otro proceso o hilo que
    hacen `clock_getcpuclockid` y `pthread_getcpuclockid`) y `/proc/<pid>/stat` (utime, stime,
    cutime y cstime).
  - Con este modelo, el tiempo en el núcleo de una tarea de Linux sale casi siempre a cero: sus
    llamadas corren con las interrupciones cerradas, y el tic no las ve.
- **Los atributos extendidos** (las 12 llamadas): los sistemas de ficheros de Hélix no tienen,
  como el `vfat` de Linux. Primero se mira el nombre y luego el fichero, como en Linux; después,
  listarlos da una lista vacía y lo demás da `EOPNOTSUPP`. Con `ENOSYS`, el `shutil.copy2` de
  Python fallaba, porque solo perdona `ENOTSUP`, `ENODATA` y `EINVAL`.
- **`capget` y `capset`**: en Hélix nadie tiene capacidades (U1: no hay root), así que todo
  conjunto está vacío, y ganar una da `EPERM`.
- **`name_to_handle_at`**: `EOPNOTSUPP`, como un sistema de ficheros sin `export_operations`.
  **`open_by_handle_at`**: `EPERM`, porque pide una capacidad que nadie tiene.

**Lo que queda fuera**:
- `inotify`: necesita que el servidor de ficheros avise de los cambios; es una pieza aparte. GLib
  vigila sondeando si no lo tiene.
- `sendfile`, `pidfd_open`, `clone3` y `rseq`: quien las pide sigue de otra forma con `ENOSYS`.
- Las llamadas de 335 en adelante: N4.3 pide `ENOSYS` en todas las que Hélix no tiene, y
  `linux-check odd` tendría que saber de cada una nueva.

**Cómo se probará** (la propuesta): un modo de `linux-check` que comprueba `mremap` en Hélix y en
Linux (`ONLY=BOTH PIECE=C2`) y compara las líneas «C2 ...»:
- encoger, crecer en su sitio y moverse con los datos intactos;
- `ENOMEM` sin `MREMAP_MAYMOVE`;
- `EFAULT` fuera de una región y `EINVAL` con banderas malas;
- un bucle de CPU que hace subir `times` y `getrusage`.

Además, que los programas de los arranques del escritorio y de Wine dejen de decir que les faltan
esas llamadas.

**Al construirlo**: el núcleo compila, y clippy no dice nada del código nuevo. Nada se ha arrancado.

## G1 · Grupos de procesos, sesiones, y parar y reanudar

Hoy cada proceso de Linux está solo: no hay grupos ni sesiones (`setpgid` da `ENOSYS`), `kill`
solo llega a un proceso, y `SIGSTOP` y las demás señales de parar no hacen nada. Sin eso no hay
control de trabajos (Ctrl+Z, `fg`, `bg`), ni terminales (Y1).

**Diseño** (fijado el 2026-11-08, antes de construirlo):
- Cada proceso tiene su grupo y su sesión, como en Linux. Uno que arranca el núcleo empieza con
  los dos iguales a su número. `fork` los hereda, y `execve` los conserva.
- Las llamadas, con las reglas de Linux y sus errores:
  - `setpgid`: solo para sí mismo o para un hijo que no ha hecho `execve` (`EACCES`), de su misma
    sesión; no a un líder de sesión (`EPERM`); y el grupo, de su sesión (`EPERM`);
  - `getpgid`, `getpgrp`, `setsid` (`EPERM` si ya lidera un grupo) y `getsid`.
- `kill` a un grupo: `kill(0, s)` al grupo propio, `kill(-g, s)` al grupo g y `kill(-1, s)` a
  todos los procesos menos a sí mismo. Si no hay nadie, `ESRCH`.
- Parar y reanudar:
  - `SIGSTOP`, y `SIGTSTP`, `SIGTTIN` y `SIGTTOU` sin manejador, paran el proceso entero, todos
    sus hilos. El padre recibe `SIGCHLD` (con `CLD_STOPPED`, salvo `SA_NOCLDSTOP`), y `wait4`
    con `WUNTRACED` lo ve parado, una vez;
  - `SIGCONT` lo reanuda aunque lo ignore o lo maneje. El padre recibe `SIGCHLD` (con
    `CLD_CONTINUED`), y `wait4` con `WCONTINUED` lo ve reanudado, una vez;
  - una señal de parar descarta un `SIGCONT` pendiente, y al revés. `SIGKILL` mata también a un
    proceso parado;
  - un proceso parado no recibe turno. Si estaba esperando dentro de una llamada, la sigue al
    reanudarse.
- Un grupo huérfano no se para con `SIGTSTP`, `SIGTTIN` ni `SIGTTOU`: se descartan, como en Linux.
  Un grupo es huérfano si ninguno de sus procesos tiene el padre en otro grupo de la misma sesión.
- `/proc/<pid>/stat` dice su grupo, su sesión, y `T` si está parado.
- Fuera de G1: `SIGHUP` y `SIGCONT` al grupo que se queda huérfano con procesos parados; y los
  terminales de control (Y1).

**Cómo se probará**: `linux-check grupos`, el mismo programa en Hélix y en Linux, por
`kernel/both.sh`, con las líneas «G1 ...» comparadas:
- Tras `setsid`, la sesión y el grupo son su número, y un segundo `setsid` da `EPERM`.
- Un hijo hereda el grupo, se hace el suyo con `setpgid`, y `setpgid` a un grupo que no hay da
  `EPERM`. Tras su `execve`, cambiarle el grupo da `EACCES`.
- `kill(-g, SIGUSR1)` llega al hijo del grupo g, y `kill(0, SIGUSR2)` a todo el grupo propio.
- Un hijo que escribe sin parar en una tubería:
  - con `SIGSTOP`, `wait4(WUNTRACED)` lo ve parado por la 19, el padre recibe `CLD_STOPPED`, y en
    300 ms no escribe nada;
  - con `SIGCONT`, `wait4(WCONTINUED)` lo ve reanudado, recibe `CLD_CONTINUED`, y vuelve a
    escribir;
  - `SIGTSTP` lo para igual; con un manejador, en cambio, corre el manejador y no se para;
  - con `SIGKILL` estando parado, muere por la 9.
- Un proceso de un grupo huérfano no se para con `SIGTSTP`: sigue escribiendo.

**Construida (2026-11-08)**:
- Los grupos, las sesiones y las llamadas están en `processes.rs` (`setpgid`, `setsid`,
  `group_of`, y `wait4` con `WUNTRACED` y `WCONTINUED`). Parar, reanudar y `kill` a un grupo, en
  `signals.rs` (`stop_group`, `continue_group`, `orphaned`, `kill_many`).
- Un proceso parado no recibe turno (`sched.rs`, `stopped`).
- El arranque común: `kernel/both.sh`, `both.py` y `tests_both.rs`. La prueba: `linux-check
  grupos` (`linux-check/src/g1.rs`).

En el primer arranque de desarrollo, las 25 líneas «G1 ...» de Hélix fueron las de Linux, todas
(`ONLY=BOTH PIECE=G1 RUN="/usr/bin/linux-check grupos" RUNS=0 bash kernel/run.sh`). No cuenta:
falta su tanda, y la del resto de la personalidad (N7 sobre todo), que G1 toca.

Por el camino:
- La primera versión de la prueba se paraba en `SIGTSTP`, también en el Linux de Docker. El
  líder de la prueba hace su propia sesión, y entonces su grupo es huérfano: su padre está en
  otra sesión. Linux, como manda POSIX, descarta ahí `SIGTSTP`. El hijo que se para va ahora en
  un grupo suyo, como haría una shell.
- OVMF escribe por el puerto serie los códigos que borran su pantalla, y caían delante de la
  primera línea de Linux. `both.py` los quita antes de comparar.

## Y1 · Pseudoterminales y la disciplina de línea

Hoy en Hélix nada es un terminal: `ioctl` da `ENOTTY`, `isatty` dice que no, una shell nunca es
interactiva, y no puede haber una terminal en la pantalla (K1) ni `ssh`.

**Diseño** (fijado el 2026-11-08, antes de construirlo):
- `/dev/ptmx` y `/dev/pts/N`, hasta 16 a la vez, de la personalidad (`tty.rs`), como las
  tuberías:
  - abrir `/dev/ptmx` da un maestro nuevo, y `TIOCGPTN` dice su número;
  - el esclavo empieza cerrado (abrirlo da `EIO`): `TIOCSPTLCK` lo abre y lo cierra, y
    `TIOCGPTPEER` lo abre desde el maestro;
  - `/dev/pts/N` existe mientras su maestro está abierto, y `stat` lo da como el dispositivo de
    caracteres 136:N.
- Lo que se escribe en el maestro llega al esclavo por la disciplina de línea de Linux (N_TTY),
  con su `termios` (`TCGETS`, `TCSETS`, `TCSETSW`, `TCSETSF`), que empieza como la de un esclavo
  de Linux:
  - la entrada: `ICRNL`, `INLCR`, `IGNCR` e `ISTRIP`;
  - el modo canónico: por líneas, con `VERASE`, `VKILL`, `VWERASE`, `VEOF`, `VEOL` y `VLNEXT`;
  - sin él, `VMIN` y `VTIME`;
  - el eco: `ECHO`, `ECHOE`, `ECHOK`, `ECHOKE`, `ECHONL` y `ECHOCTL`;
  - la salida: `OPOST` con `ONLCR`, `OCRNL`, `ONOCR` y `ONLRET`;
  - las señales (`ISIG`): `VINTR`, `VQUIT` y `VSUSP` mandan `SIGINT`, `SIGQUIT` y `SIGTSTP` al
    grupo en primer plano, y vacían la entrada salvo con `NOFLSH`;
  - `FIONREAD`, `TCFLSH`, `TIOCOUTQ`, `TCSBRK` y `TCXONC`.
- El tamaño: `TIOCGWINSZ` y `TIOCSWINSZ`. Cambiarlo manda `SIGWINCH` al grupo en primer plano.
- El terminal de control (sobre G1):
  - el líder de una sesión sin terminal que abre un esclavo sin `O_NOCTTY`, o que pide
    `TIOCSCTTY`, lo hace suyo;
  - `/dev/tty` es el de cada proceso (`ENXIO` si no tiene), y `TIOCNOTTY` lo suelta;
  - `TIOCGPGRP` y `TIOCSPGRP` dicen y cambian el grupo en primer plano, y `TIOCGSID`, la
    sesión.
- El control de trabajos:
  - un proceso de un grupo en segundo plano que lee su terminal recibe `SIGTTIN`, y se para; si
    lo ignora o lo bloquea, o su grupo es huérfano, `EIO`;
  - escribir con `TOSTOP`, cambiar el `termios` o el grupo en primer plano: `SIGTTOU`, salvo si
    lo ignora o lo bloquea (como una shell).
- Cerrar el maestro cuelga el esclavo: `SIGHUP` y `SIGCONT` al líder de la sesión, y `SIGHUP` al
  grupo en primer plano. Desde entonces, leer el esclavo da 0 y escribirlo, `EIO`.
- `poll` y `epoll` sirven en el maestro y en el esclavo.
- Fuera de Y1: el modo paquete, el control de flujo de verdad (`IXON`, ^S y ^Q), las velocidades
  y los terminales de la consola (`/dev/tty1`, K1).

**Cómo se probará**: `linux-check tty`, el mismo programa en Hélix y en Linux, por
`kernel/both.sh` (`PIECE=Y1`), con las líneas «Y1 ...» iguales:
- `ptmx`: su número y el nombre de su esclavo; abrir el esclavo cerrado da `EIO` y, tras
  `TIOCSPTLCK`, se abre; un segundo `ptmx` es el 1; `stat` del esclavo, 136:0.
- El `termios` del esclavo al empezar: sus banderas y sus caracteres.
- El modo canónico:
  - "hola\r" llega como "hola\n" y el eco es "hola\r\n";
  - borrar una letra, la línea y una palabra, con su eco;
  - ^D en una línea vacía da 0 bytes, y tras "abc", "abc".
- La salida: "a\nb" sale como "a\r\nb".
- El modo crudo (`cfmakeraw`): sin eco, byte a byte, la salida sin tocar, y `VMIN` 0 con
  `VTIME` 0 da 0 bytes sin esperar.
- Una sesión con su terminal de control: un líder, como una shell, y un trabajo en primer plano.
  - ^Z para el trabajo, y el líder lo ve con `WUNTRACED`;
  - `SIGCONT` y `TIOCSPGRP` lo vuelven a poner en primer plano, y ^C lo mata con `SIGINT`;
  - un trabajo en segundo plano que lee se para con `SIGTTIN`;
  - `/dev/tty` abre el terminal de control, y `TIOCGSID` y `TIOCGPGRP` dicen la sesión y el
    grupo.
- El tamaño: `TIOCSWINSZ` en el maestro, `TIOCGWINSZ` en el esclavo, y `SIGWINCH` en el grupo en
  primer plano.
- Cerrar el maestro: el líder muere por `SIGHUP`.
- El `sh` de BusyBox, interactivo en un esclavo: `echo $((6*7))` y `exit`. Todo lo que escribe,
  byte a byte, es lo mismo en los dos.

**Construida (2026-11-08)**:
- Las parejas y la disciplina de línea están en `helix-kernel/src/tty.rs`, y sus ficheros, en
  `linux.rs` (`What::PtyMaster` y `What::PtySlave`).
- `signals.rs` manda las señales del terminal (`send_group`, `send_kernel`). Una llamada que
  corta una señal de parar se repite al reanudarse, como el `ERESTARTSYS` de Linux.
- La prueba es `linux-check tty` (`linux-check/src/y1.rs`), con
  `ONLY=BOTH PIECE=Y1 RUN="/usr/bin/linux-check tty" RUNS=0 bash kernel/run.sh`. `both.sh` monta
  ahora `devpts` en su Linux, como lo monta un sistema.

En el segundo arranque de desarrollo, las 37 líneas «Y1 ...» de Hélix fueron las de Linux. Entre
ellas están el `termios` de un esclavo, cada borrado con su eco, ^Z, ^C, el `SIGTTIN` de un trabajo
en segundo plano, el tamaño con su `SIGWINCH`, el líder que muere por `SIGHUP`, y lo que escribe el
`sh` de BusyBox, byte a byte. No cuenta: falta su tanda.

Por el camino:
- En el primer arranque, 36 de las 37 fueron iguales. La que no, de Linux:
  - el líder de la sesión, que esperaba leyendo el esclavo, acabó con su propio código y no por
    `SIGHUP`;
  - en Linux, `pty_close` despierta al que lee el esclavo antes de colgarlo, y con una sola CPU ese
    lector sale con `EIO` antes de que le llegue la señal. En el Linux de Docker, con otras CPU, sí
    moría por `SIGHUP`.

  El criterio dice que el líder muere por `SIGHUP`, así que en la prueba el líder ahora espera sin
  leer. Que el que lee en ese instante reciba `EIO` y no 0 queda como diferencia conocida.
- La prueba se escribió antes que el núcleo, y se probó primero en el Linux de Docker. Allí destapó
  dos fallos suyos: el líder heredaba el maestro con `fork`, y cerrarlo en el padre no colgaba
  nada; y `TIOCSWINSZ` llegaba antes que el manejador de `SIGWINCH`.

## K1 · `helix-term`: una terminal en la pantalla

Con Y1 ya hay terminales, pero ninguno se ve: en la pantalla de Hélix solo están las barras de las
pruebas, el escritorio de N13 o la consola de la persona.

**Diseño** (fijado el 2026-11-08, antes de construirlo):
- `helix-term`, un programa de Rust con la biblioteca estándar, sobre la personalidad Linux, como
  `helix-display`. Abre `/dev/fb0` y los teclados de `/dev/input`, hace una pareja de Y1, y corre
  en su esclavo un `sh -i` que lidera su sesión. Si la shell termina, arranca otra.
- La pantalla es una rejilla de letras con la letra del núcleo (`font.txt`), de 12 por 18 píxeles,
  desde la esquina de arriba a la izquierda. `TIOCSWINSZ` le da su tamaño a la shell.
- Entiende lo que usan una shell y sus programas (un VT100 con colores):
  - las letras, `\r`, `\n` (y sube la pantalla al llegar abajo), `\b`, el tabulador y la campana;
  - de `ESC [`: mover el cursor (A, B, C, D, H y f), borrar la pantalla y la línea (J y K), los
    colores y el inverso (m), meter y quitar letras y líneas (@, P, L y M), y decir dónde está el
    cursor (`6n`, que la shell de BusyBox pregunta);
  - ocultar y mostrar el cursor (`?25`), y guardarlo y devolverlo (s, u, `ESC 7`, `ESC 8`).

  Lo que no sea ASCII sale como «?».
- El teclado es el de EE. UU.: mayúsculas, Ctrl (^C, ^Z...) y Alt (un `ESC` delante); las
  flechas, Inicio, Fin, Supr y las páginas, como las secuencias de un VT100. Una tecla que se
  mantiene se repite a los 500 ms, cada 33 ms (D5 dejó la repetición para quien lee).
- Un servicio de `helix-launch` que se mantiene vivo (`/etc/helix/services.d/consola`): el arranque
  del sistema tiene así una terminal en la pantalla. Sin pantalla, espera sin hacer nada.
- Fuera de K1: el ratón, copiar y pegar, desplazarse hacia atrás, Unicode, otras distribuciones de
  teclado, y el inicio de sesión (U1).

**Cómo se probará** (`kernel/k1.sh`, como P1, con QMP haciendo de persona):
- En QEMU, con su teclado virtio y su pantalla, un arranque del sistema (`helix-launch` arranca
  `helix-term`).
- El host lee la pantalla de las capturas de QMP, letra a letra, con la misma `font.txt`, y
  comprueba:
  - que está el indicador de la shell;
  - que tras escribir `echo hola $((6*7))` e Intro, están esa línea y «hola 42» (las mayúsculas y
    los símbolos con Mayús);
  - que con `sleep 30`, ^C vuelve al indicador antes de 3 s;
  - que `stty size` dice el tamaño de la rejilla: la pantalla entre 18 y entre 12;
  - que tras `exit` vuelve a haber un indicador: otra shell.
- En el núcleo: `helix-term` corre en la personalidad Linux, y su shell lidera su sesión con el
  esclavo como terminal de control.

**Construida (2026-11-08)**:
- `kernel/helix-term`: `grid.rs` (la rejilla y lo que hace cada secuencia), `keys.rs` (el
  teclado) y `main.rs` (la pantalla, la pareja, la shell y el bucle). El servicio está en
  `kernel/services.d/consola`.
- La prueba es `tests_k1.rs`, `kernel/k1.sh` y `k1.py` (`ONLY=K1 RUNS=0 bash kernel/run.sh`).
  `k1.py` lee la pantalla con la misma `font.txt`.

En el primer arranque de desarrollo pasó todo:
- las cinco comprobaciones de la pantalla: el indicador, `echo hola $((6*7))` con su «hola 42», ^C
  que paró `sleep 30` en 0,7 s, `stty size` con «44 106», y otra shell tras `exit`;
- las dos del núcleo: la shell lidera su sesión con el terminal como suyo, antes y después de
  `exit`.

No cuenta: falta su tanda. Con la consola en marcha, el arranque del sistema (`ONLY=SYS RUNS=1`)
volvió a pasar SYS.1 a SYS.7.

Por el camino:
- Una shell nueva no podía hacer suyo el terminal: la sesión de la que acabó seguía apuntada en
  él. Ahora, cuando acaba el líder de una sesión, su terminal queda libre y su grupo en primer
  plano recibe `SIGHUP`, como hace el `disassociate_ctty` de Linux al salir (`tty::leader_ended`).
- A la derecha y abajo de la rejilla quedaba lo que había dibujado el núcleo: `helix-term` borra
  ahora toda la pantalla al empezar.

## E1 · Apagar y reiniciar de verdad

Hoy Hélix solo sabe terminar las pruebas, por el puerto de QEMU (`isa-debug-exit`). En una
máquina de verdad no hay forma de apagarla ni de reiniciarla.

**Diseño** (fijado el 2026-11-08, antes de construirlo):
- `helix-boot` le pasa al núcleo dónde están las tablas ACPI (el RSDP de la tabla de configuración
  de UEFI).
- El núcleo (`power.rs`) las lee:
  - de la FADT, el registro de control de PM1a (y PM1b si lo hay), el de reinicio y si lo tiene;
  - de la DSDT, el `_S5` y sus dos valores de `SLP_TYP`. Es lo único de AML que lee: el paquete
    justo detrás del nombre.
- Apagar es escribir `SLP_TYP` con `SLP_EN` en PM1a (y en PM1b). Reiniciar, el registro de
  reinicio de la FADT; si no lo tiene, el 0xCF9 y luego el controlador del teclado.
- La personalidad Linux da `reboot` (169), con sus números mágicos y sus órdenes `POWER_OFF`,
  `RESTART` y `HALT`; `CAD_ON` y `CAD_OFF` se aceptan sin hacer nada. Sin mágicos, `EINVAL`.
- Quién puede (Hélix no tiene root):
  - el gestor del sistema (`helix-launch`);
  - y una persona: un proceso cuya sesión tiene un terminal de control (Y1, como la shell de K1).

  Un servicio sin terminal, o un agente por MCP, recibe `EPERM`.
- `helix-launchctl poweroff` y `helix-launchctl reboot`: `helix-launch` para todos los servicios,
  como con `SIGTERM`, y luego apaga o reinicia.
- `poweroff -f` y `reboot -f` de BusyBox, en una terminal, funcionan. Sin `-f`, BusyBox manda una
  señal al proceso 1, que en Hélix no es suyo: queda fuera.
- Fuera de E1: dormir (S3), el botón de encendido, y guardar lo escrito en la capa (V1).

**Cómo se probará** (`kernel/e1.sh`, dos arranques del sistema con QMP, que escucha qué le pasa a
la máquina):
- En el primero, un servicio sin terminal pide `reboot(CAD_OFF)` y recibe `EPERM`. Un proceso que
  lidera una sesión con un terminal de Y1 lo pide y recibe 0. Luego `helix-launchctl poweroff`:
  `helix-launch` dice que paró sus servicios, el núcleo dice cómo apaga, y QEMU sale con 0 y el
  evento `SHUTDOWN` de QMP con la razón `guest-shutdown`.
- En el segundo, `helix-launchctl reboot`: QEMU (con `-no-reboot`) sale, y el evento es
  `guest-reset`.

**Construida (2026-11-08)**:
- `helix-boot` busca el RSDP en la tabla de configuración de UEFI (`BootInfo::acpi`). El núcleo
  lee las tablas en `power.rs`, y `reboot` es de `linux.rs`.
- `helix-launch` tiene sus órdenes `poweroff` y `reboot`, y `helix-launchctl`, las suyas.
- La prueba es `tests_e1.rs`, `kernel/e1.sh`, `e1.py` y `linux-check apaga`
  (`ONLY=E1 RUNS=0 bash kernel/run.sh`).

En el primer arranque de desarrollo pasó todo:
- sin terminal, `EPERM`; con un terminal de Y1, 0; sin los números mágicos, `EINVAL`;
- `helix-launchctl poweroff`: al pedirlo `helix-launch`, ya solo quedaba él de los procesos de
  Linux. El núcleo apagó por ACPI S5 (PM1a_CNT 0x604, SLP_TYP 0), y QEMU salió con 0 y con
  `guest-shutdown`;
- `helix-launchctl reboot`: el registro de reinicio de la FADT (el puerto 0xCF9), y QEMU salió con
  `guest-reset`.

No cuenta: falta su tanda. Y en QEMU nada más: una máquina de verdad tiene otras tablas.

## D7 · El teclado PS/2 (i8042)

Los portátiles llevan casi siempre su teclado en el controlador i8042 de los PC, no por USB. Hélix
solo conoce los teclados virtio (N12) y los USB (D5).

**Diseño** (fijado el 2026-11-08, antes de construirlo):
- `i8042`, un driver del anillo 3, como los demás, para el controlador de los puertos 0x60 y 0x64,
  que no es de PCI:
  - el núcleo le da una capacidad de dispositivo «heredado» con solo esos dos puertos, y dos
    llamadas nuevas para leer y escribir un puerto suyo (`port_in` y `port_out`);
  - pedir otro puerto da `NO_RIGHT`. Una instrucción `in` u `out` directa es un fallo de
    protección, y la tarea se para: ninguna tarea del anillo 3 toca puertos por su cuenta;
  - sondea, como los demás, hasta D3.
- Prepara el controlador como lo deja Linux (`i8042` y `atkbd`): la traducción al juego 1 puesta,
  y el teclado reiniciado en el juego 2.
- Lo que dice llega por `input-protocol.rs`, como un teclado USB de D5: el nombre y los números de
  Linux ("AT Translated Set 2 keyboard", el bus 0x11, 0001:0001, la versión 0xab41), y cada tecla
  con su `MSC_SCAN` antes, con los códigos de `atkbd`, también los que llevan el prefijo E0.
- El núcleo arranca el driver si el controlador está: el puerto 0x64 no da 0xff.
- Fuera de D7: el ratón PS/2 (el puerto auxiliar), los LED y la repetición de teclas (la hace quien
  lee, como en D5).

**Cómo se probará** (`kernel/d7.sh`, como D5):
- QEMU con su teclado PS/2 (el de q35) como único teclado. Por QMP, las mismas teclas a Hélix y a
  Linux (con sus `i8042` y `atkbd`): letras, con Mayús y con Ctrl, cifras, Intro, las flechas,
  Inicio y Fin, y F12 para acabar.
- `linux-check teclas`, para los teclados del bus 0x11, en los dos: las mismas líneas.
- El driver, como los demás: si lee un puerto con `in`, se para; si pide un puerto que no es suyo,
  `NO_RIGHT`.

**Construida (2026-11-08)**:
- El driver es `kernel/helix-user/src/bin/i8042.rs`. Su tabla de teclas es propia, escrita a partir
  de los códigos documentados del juego 1, sin copiar las tablas de Linux.
- En el núcleo:
  - la capacidad «heredada» es `pci::LEGACY_I8042` (0xff00);
  - las llamadas `PORT_IN` (15) y `PORT_OUT` (16) están en `syscall.rs`: solo para 0x60 y 0x64, y
    solo con esa capacidad;
  - `input::start` arranca el driver si el puerto 0x64 no da 0xff.
- Arranca en todos los arranques con q35, también en los de N12, K1 y P1, donde el teclado de
  QEMU que escribe es el virtio: el PS/2 queda como un `/dev/input/eventN` más, y no escribe.
- La prueba es `tests_d7.rs`, `kernel/d7.sh`, `d7.py`, `d7-init.sh` y `linux-check teclas 1 17`
  (`ONLY=D7 RUNS=0 bash kernel/run.sh`).

Por el camino, antes de la primera ejecución completa:
- `linux-check teclas` acepta el bus como segundo número: el 3, el de D5, si no se da. Sus líneas
  empiezan por «D7» con el bus 0x11.
- `input::usb_devices` da solo los dispositivos del bus USB. Antes daba todos los que dicen qué
  son, y el teclado PS/2 de q35 habría contado en la espera de D5. `input::devices_of` da los de
  un bus.

En el primer arranque de desarrollo, Hélix pasó D7.1-D7.3, y sus 116 líneas «D7 ...» fueron las
mismas que las de Linux, también las teclas con E0 (las flechas, Inicio, Fin). Pero `d7.sh` falló
al buscar la primera línea del driver: la buscaba al principio de la línea, y el núcleo le pone
delante `HELIX-TASK i8042: `. Lo que se busca no cambió; se cambió dónde. En el segundo arranque
pasó todo:
- el driver, en el anillo 3. Uno que hace su propio `in` se para con un fallo de protección (el
  vector 13). Al pedir el puerto 0x70, `NO_RIGHT`;
- el teclado aceptó el reinicio, el juego 2 y el escaneo, con la configuración 0x77 de OVMF;
- 116 líneas iguales a las de Linux.

Después, `ONLY=K1` volvió a pasar con el driver arrancado: sus 5 comprobaciones de la pantalla, y
K1.1 y K1.2.

No cuenta: falta su tanda. Y solo en QEMU: un portátil de verdad puede tener otro controlador, o
uno que solo responde tras pedírselo a ACPI.

## D6 · AHCI: los discos SATA

Hélix conoce dos discos: `virtio-blk`, el de las máquinas virtuales (N5), y NVMe (D1). Muchos PCs y
portátiles llevan todavía un disco SATA, en un controlador AHCI.

**Diseño** (fijado el 2026-11-08, antes de construirlo):
- `ahci` es un driver del anillo 3 con solo su controlador, como `nvme`:
  - habla con `fs` el mismo protocolo (`block-protocol.rs`), y `fs` no sabe qué disco tiene
    debajo;
  - sigue la especificación AHCI 1.3.1 y los comandos de ATA (ACS-3): reinicia el controlador,
    pone en marcha cada puerto con un disco ATA (no los ATAPI) y le pregunta qué es
    (*IDENTIFY DEVICE*);
  - lee y escribe con *READ DMA EXT* y *WRITE DMA EXT* (LBA de 48 bits), con sectores de 512 o de
    4096 bytes, y vacía la caché de escritura con *FLUSH CACHE EXT* si el disco la tiene;
  - un comando a la vez, en la ranura 0 del puerto. La ventana va en una entrada de la tabla de
    DMA (PRDT) por página: sus páginas no tienen por qué estar seguidas;
  - sondea, como los demás drivers, hasta D3.
- Un controlador AHCI puede llevar varios discos (en QEMU, la partición de arranque va en el
  puerto 0). El driver sirve el primero, por número de puerto, cuyo bloque 0 o 1 (los dos
  superbloques de helixfs) empieza por `HELIXFS\0`; si ninguno, el primero. Es como busca Linux su
  raíz: por lo que hay en el disco (`root=UUID=...`). El driver dice en su primera línea qué
  puertos tienen disco y cuál sirve.
- Antes de pedir memoria para DMA, reinicia el controlador entero (`GHC.HR`), como `nvme` lo
  apaga: así un driver arrancado otra vez no deja al anterior escribiendo en páginas que el
  núcleo ya ha soltado.
- El núcleo busca primero `virtio-blk`, luego NVMe, y si no está ninguno, un controlador AHCI
  (clase 01, subclase 06, interfaz 01).
- Fuera de D6: NCQ, los multiplicadores de puertos, los discos ATAPI, el ahorro de energía de los
  enlaces y cambiar discos en marcha.

**Cómo se probará** (`kernel/d6.sh`, `ONLY=D6`):
- Arranque 1, el disco sellado en el AHCI de q35, en el puerto 2 (la partición de arranque sigue en
  el 0). QEMU no deja un disco IDE de solo lectura, así que va con `snapshot=on`: lo escrito no
  llega a la imagen. El arranque (`d6.boot`) pasa por lo mismo que N5, con el disco por AHCI:
  - N5.1: un driver que toca el byte siguiente a sus registros se para ahí, y el driver lee el
    disco entero y da el mismo SHA-256 que el anfitrión;
  - N5.2: los ficheros, con los SHA-256 del manifiesto;
  - N5.3: los programas de Linux con ficheros. `d6.sh` compara sus líneas `HELIX-DISK` con las de
    Linux (`out/linux.log`, el de `linux-bench`);
  - N5.4: la memoria compartida;
  - N5.5: un driver parado a mitad de una lectura vuelve a arrancar, y la lectura acaba bien.
- El driver dice que sirve el puerto 2, y que en el 0 hay otro disco.
- Arranques 2 a 4: la cadena de la mejora 7 (`kernel/m7.sh`) con su disco escribible en el AHCI:
  escribir, `fsync`, y lo escrito sigue tras arrancar otra vez. Sus comprobaciones, como con
  `virtio-blk`.
- Medido frente a `virtio-blk` y a Linux con el mismo disco SATA (leer el disco entero): en su
  tanda.

**Construida (2026-11-08)**:
- El driver es `kernel/helix-user/src/bin/ahci.rs`. El núcleo lo elige en
  `storage::find_device` y `driver_program`, por la clase PCI.
- `run.sh` acepta `DISK=ahci`, como `DISK=nvme`, para los arranques de desarrollo. `m7.sh`
  acepta también `DISK=ahci` (y `DISK=nvme`).
- La prueba es `tests_d6.rs` y `kernel/d6.sh` (`ONLY=D6 RUNS=0 bash kernel/run.sh`). D6.1 mira que
  el disco esté en un controlador AHCI, y luego corre `tests5::run` tal cual.

En el primer arranque de desarrollo pasó todo:
- el driver dijo «AHCI 1.0, ports with an ATA disk: 0 2; serving port 2 (helixfs on it)»: el
  disco de QEMU, 1.278.136 sectores de 512 bytes, con la caché de escritura puesta;
- D6.1, y N5.1 a N5.6 con el disco por SATA:
  - leyó la imagen entera (654.405.632 bytes) con el SHA-256 del anfitrión;
  - los 4594 ficheros cuadraron con el manifiesto;
  - las 10 líneas `HELIX-DISK`, las mismas que las de Linux;
  - el driver que toca fuera de sus registros se paró ahí, y el parado a mitad de una lectura
    volvió a arrancar, con la lectura bien;
- la cadena de la mejora 7 en el AHCI: 3 de 3 arranques, M7.1 a M7.6, y lo que el anfitrión
  encuentra en la imagen entre arranque y arranque. En M7.3 el driver se paró 17 veces a mitad
  de un *commit*, y volvió a arrancar reiniciando el controlador; el disco quedó siempre como
  antes o como después, nunca mezclado.

Después del arranque, solo texto: el mensaje de N5.1 decía siempre `virtio-blk`, y ahora dice el
driver que de verdad lleva el disco (`storage::driver_name`). Un segundo arranque igual, con ese
mensaje, también pasó.

No cuenta: falta su tanda. Y solo en QEMU: un disco SATA de verdad tarda más en dar el enlace,
puede no tener caché o tener sectores de 4096 bytes, y su controlador puede no ser el de Intel.

## V1 · Un volumen de datos: `/home` se guarda entre arranques

Hoy el sistema es un disco sellado (N11) que no se escribe. Lo que se escribe va a una capa en
memoria (N9), y se pierde al apagar: no hay dónde guardar los ficheros de una persona. Un disco
escribible (mejora 7) se guarda, pero entonces no está sellado.

**Diseño** (fijado el 2026-11-08, antes de construirlo), con la idea de macOS: un volumen del
sistema sellado y de solo lectura, y aparte un volumen de datos que se escribe.
- El volumen de datos es un segundo disco `virtio-blk`, en helixfs versión 3 (la de la mejora 8,
  con instantáneas). El primero, por el orden del bus PCI, es el del sistema; el segundo, el de
  datos. Con AHCI o NVMe, de momento, no hay volumen de datos.
- El núcleo arranca para él otro driver y otro `fs`, sin sello, con su guardián: si su driver se
  para, vuelve a arrancar, como el del sistema.
- `/home` y todo lo que hay debajo van al volumen de datos, que es su raíz. El disco del sistema
  lleva una carpeta `/home` vacía, como punto de montaje. Sin segundo disco, todo sigue como hoy.
- El núcleo reparte las peticiones a los dos `fs`:
  - las que llevan una ruta, por la ruta;
  - las que llevan un *handle*, por el *handle*, que el núcleo marca con su volumen;
  - `sync`, al de datos, porque el del sistema sellado no tiene nada que guardar.
  Los `fs` no saben nada: cada uno ve rutas desde su raíz.
- Lo que Linux hace con dos sistemas de ficheros, también aquí:
  - `rename` de uno a otro da `EXDEV`;
  - `stat` da otro `st_dev` en `/home`;
  - `fsync` guarda el volumen del fichero.
- Las páginas que el núcleo guarda de los ficheros (mejora 6) y los inodos que se olvidan tras un
  *commit* (mejora 7) llevan también su volumen: los números de inodo de los dos discos no se
  mezclan.
- Las confinaciones de la mejora 10 van a los dos `fs`. Al de datos, con las rutas de debajo de
  `/home` vistas desde su raíz.
- Con sello (N11), solo es código lo que está en el disco sellado: un programa de `/home` no
  corre, como uno de la capa.
- Fuera de V1:
  - formatear el disco de datos: lo hace el anfitrión con `helixfs.py`, como lo haría un
    instalador;
  - los enlaces simbólicos que pasan de un volumen a otro: no se siguen;
  - `MAP_SHARED` con escritura de un fichero del disco de datos que no esté en la capa;
  - más de dos volúmenes.

**Cómo se probará** (`kernel/v1.sh`, `ONLY=V1`):
- El anfitrión hace `home.img`, helixfs versión 3, vacío. Hélix arranca tres veces seguidas con
  el disco sellado y `home.img`; en cada arranque, `linux-check casa <n>`:
  - en el 1, hace `/home/ana`, escribe `nota` y la guarda con `fsync`;
  - en el 2 y el 3, lee lo que dejó el anterior, añade y borra, y guarda con `sync`;
  - en todos, dice lo que ve al empezar y al acabar. Prueba también que `rename` de `/home` a
    `/tmp` da `EXDEV`, y que `/` y `/home` tienen distinto `st_dev`.
- Lo que ve un arranque al empezar tiene que ser lo que vio el anterior al acabar.
- Entre arranques, el anfitrión lee `home.img` con su propio código (`helixfs.py --check`): está
  bien, y tiene los ficheros que dijo Hélix.
- El sello sigue cuadrando en los tres arranques: el disco del sistema no cambia.
- Linux, el de las demás piezas, hace lo mismo con `/home` en un segundo disco ext4: tres
  arranques, con las mismas líneas «V1 ...» que Hélix.

**Construida (2026-11-08)**:
- En el núcleo:
  - `storage.rs` lleva los dos volúmenes. `route` elige el volumen de cada petición,
    `inside_data` le quita `/home` a la ruta, y las respuestas marcan los *handles*
    (`DATA_HANDLE`) y los inodos (`protocol::VOLUME_INODES`) del volumen de datos;
  - `linux.rs` da `EXDEV` en `rename` y otro `st_dev`, y pasa a `fsync` el *handle* del fichero.
    Lo que dice si un fichero está en el disco sellado es `Attributes::on_system_disk`, también
    en `task.rs`.
- `helixfs.py` tiene `--folder` (el `/home` vacío del disco del sistema) y `--empty` (un volumen
  de datos sin el árbol fijo).
- La prueba es `tests_v1.rs`, `kernel/v1.sh`, `v1.py`, `v1-init.sh` y `linux-check casa`
  (`ONLY=V1 RUNS=0 bash kernel/run.sh`).

Por el camino, antes de la primera ejecución: `tests_m7::Ran::ending` es público, para que
`tests_v1.rs` vea cómo acabó `linux-check`.

En la primera ejecución de desarrollo pasó todo:
- en los tres arranques, V1.1 a V1.3. El volumen de datos pasó de la generación 1 a la 4, un
  *commit* por arranque, y el del sistema siguió sellado y sin escribir;
- lo que vio cada arranque al empezar fue lo que vio el anterior al acabar;
- el anfitrión encontró en `home.img`, con su propio código, lo que Hélix dijo al acabar cada
  arranque;
- el disco sellado, igual tras los tres;
- las 7, 9 y 9 líneas «V1 ...», las mismas que las de Linux con `/home` en ext4: `rename` dio
  `EXDEV` (18), y `/` y `/home` tienen distinto dispositivo.

Como `storage.rs` cambió por dentro para todos los arranques, se volvieron a pasar otros con un
solo volumen:
- `ONLY=D6`: N5 entero con el disco por AHCI, y la cadena de la mejora 7 (3 de 3 arranques);
- `ONLY=M10` (las confinaciones), sus 6 comprobaciones; `ONLY=SYS`, sus 7;
- `M8_ONLY=1`, la cadena de las instantáneas y la vuelta atrás: 3 de 3 arranques;
- `ONLY=M11`: N11.1, N11.4 a N11.6 y M11.1 a M11.6. Los arranques T1 y T2 de N11 (`n11.sh`) no
  llegaron a hacerse: `helixfs.py --tamper` no pudo cambiar `/disk/etc/os-release`, porque
  comparte sus bloques con `/usr/lib/os-release`, del árbol de N13 y N15, que tiene los mismos
  bytes. No viene de V1: el disco junta los contenidos iguales desde que lleva esos árboles.

  Arreglado después, en `helixfs.py`: los ficheros del árbol de N5 (`/disk`) ya no comparten sus
  bloques con nada. Con eso, otro `ONLY=M11`:
  - T1 y T2 pasaron (N11.2 y N11.3), y lo demás de N11 y M11 también;
  - menos M11.1, una medida: 476 035 ciclos por apertura, por encima del límite de 450 000. En el
    arranque anterior, con el mismo núcleo, dio 438 115. La máquina emulada no da siempre lo
    mismo, y esa comprobación tiene poco margen: lo dirá su tanda.

No probado: las confinaciones de la mejora 10 con un volumen de datos (se envían a los dos `fs`,
pero ninguna prueba confina un programa que use `/home`), y `mmap` de un fichero de `/home`.

No cuenta: falta su tanda.

## U1 · Usuarios: cuentas, contraseñas, dueños y permisos, e inicio de sesión

Hoy todo programa de Linux es el usuario 1000 (`helix`), y no hay nadie más. Todos los ficheros
son suyos, y `chown` no hace nada. Un sistema de verdad tiene varias personas, cada una con sus
ficheros, y una puerta para entrar.

**Diseño** (fijado el 2026-11-08, antes de construirlo). Se mantiene lo que fijó N3: no hay root.
Nadie puede saltarse los permisos, y ningún proceso puede hacerse otro usuario por su cuenta: solo
el núcleo, cuando alguien da su contraseña.
- **Las cuentas** están en el sistema sellado, y las hace el anfitrión, como un instalador:
  - `/etc/passwd` y `/etc/group`: `helix` (1000, la de N10, con su casa en `/wine`) y `ana`
    (1001, con su casa en `/home/ana`). Las dos con su grupo del mismo número.
  - `/etc/shadow`: la contraseña de cada una, en un formato de Hélix,
    `$helix-pbkdf2-sha256$<vueltas>$<sal>$<clave>`: PBKDF2 con HMAC-SHA256 (RFC 8018 y RFC 2104),
    100 000 vueltas y 16 bytes de sal. Es del usuario 0, que no es nadie, con permisos 0600: ningún
    proceso la lee.
  - La casa de `ana`, `/ana` en el volumen de datos de V1, es suya y con permisos 0700. La hace el
    anfitrión al hacer `home.img`. `helixfs.py` aprende a dar dueño y permisos a una ruta.
- **Las credenciales de cada proceso**, como las de Linux: los uid real, efectivo, guardado y de
  ficheros; los mismos gid; y los grupos suplementarios, cuatro como mucho.
  - `fork` las copia, y `execve` las mantiene (con el guardado igual al efectivo). Los programas
    setuid y setgid no existen: el bit se ignora, como en un disco montado `nosuid`.
  - Las llamadas de Linux para verlas y cambiarlas, con las reglas de Linux para un proceso sin
    `CAP_SETUID` ni `CAP_SETGID`, porque nadie las tiene: `setuid`, `setgid`, `setreuid`,
    `setregid`, `setresuid`, `setresgid`, `setfsuid`, `setfsgid`, `getgroups` y `setgroups`, y las
    `get` que faltan.
  - Los procesos que arranca el núcleo, y los servicios, son `helix`, como hoy.
  - `/proc/<pid>/status` dice las suyas.
- **Entrar**: `/dev/helix/login`. Un proceso escribe «usuario», un salto de línea y la contraseña:
  - si la contraseña cuadra, el proceso pasa a ser ese usuario: sus seis ids y los grupos que le
    da `/etc/group`. Es lo que hace el `login` de Linux siendo root, pero aquí lo hace el núcleo;
  - si no cuadra, o el usuario no existe, da `EACCES` a los 2 segundos, como `login`. Las
    credenciales no cambian;
  - las cuentas y la contraseña las mira un hilo del núcleo, que lee las tres de `/etc`. El proceso
    espera sin ocupar el procesador.
- **Los permisos**, los de Linux para quien no es root, sin ACL. Los mira cada `fs`, con las
  credenciales que lleva cada petición:
  - el núcleo le pasa a cada `fs` cada juego de credenciales, con un número (`CREDENTIALS`, antes
    de la primera petición que lo lleva, como las confinaciones de la mejora 10). El 0 es el propio
    núcleo, que no mira nada;
  - `x` en cada carpeta del camino. `r` para leer y `w` para escribir. `w` y `x` en la carpeta para
    hacer, quitar o renombrar algo en ella. Con el bit pegajoso (`/tmp`), solo quita o renombra el
    dueño del fichero o de la carpeta;
  - lo nuevo es del uid y el gid de ficheros del proceso (el gid, el de la carpeta si tiene
    setgid), y se guarda así en el disco (mejora 7);
  - `chmod`, solo el dueño. `chown` a otro dueño, nunca, porque en Linux solo root puede. El grupo,
    el dueño puede cambiarlo a uno de sus grupos (`CHOWN`, nueva);
  - en el núcleo: `execve` pide `x`, y `access` y `faccessat` miran con el uid y el gid reales.
- **`helix-term`** pide entrar: «login:» y «Password:» (sin eco). Si la contraseña cuadra, el hijo
  que lo pidió ejecuta el intérprete de `/etc/passwd`, en su casa, con `HOME`, `USER`, `LOGNAME` y
  `SHELL`. Si no, «Login incorrect». Cuando el intérprete acaba, vuelve a pedirlo.
  - La prueba de K1 (`kernel/k1.py`) entra como `helix` antes de lo que mira, y su segunda
    comprobación espera el «login:» otra vez.
- Fuera de U1: los programas setuid, `passwd` y `su` (necesitan root), hacer cuentas con el
  sistema en marcha, las ACL y las cuotas.

**Cómo se probará** (`kernel/u1.sh`, `ONLY=U1`):
- `linux-check usuarios`, en el arranque común de `both.sh`, en Hélix y en Linux: las mismas
  líneas. En Linux empieza siendo root y baja a 1000 antes de empezar a decir nada; en Hélix ya es
  1000. Luego, como 1000:
  - `getresuid` y `getresgid`, y `setuid` a 0 y a 1001: `EPERM`; `setresuid(-1, 1000, -1)`: bien;
    `setgroups`: `EPERM`;
  - un fichero suyo 0000: abrirlo, `EACCES`; tras `chmod` 0600, bien. Una carpeta sin `x`:
    pasar por ella, `EACCES`. Sin `w`: hacer algo en ella, `EACCES`;
  - lo que hace es de 1000:1000. `chown` a 1001: `EPERM`. `chgrp` a un grupo que no es suyo:
    `EPERM`;
  - `access` de un fichero sin `x`, `EACCES`, y ejecutarlo, `EACCES`.
- En la pantalla, con QMP y las capturas, como K1:
  - una contraseña mal: «Login incorrect»;
  - `ana` con la suya: `id` dice `uid=1001(ana) gid=1001(ana) groups=1001(ana)`;
  - `cat /etc/shadow`: `Permission denied`. `cat /tmp/de-helix`, un fichero 0600 de `helix` que
    hizo el arranque: `Permission denied`. `ls -ld /home/ana`: `drwx------` de `ana`;
  - un fichero que hace en su casa sigue ahí, y suyo, tras otro arranque (con V1);
  - tras `exit`, otra vez «login:».
- El arranque mira lo suyo (`tests_u1.rs`):
  - con una contraseña mal, `/dev/helix/login` da `EACCES`, y las credenciales no cambian;
  - con la buena, son las de `ana`;
  - un proceso de `ana` no puede leer un fichero 0600 de `helix`, y `helix` no puede leer la casa
    de `ana`.

**Construida (2026-11-08)**:
- En el núcleo:
  - `users.rs` tiene las credenciales y las reglas de Linux para quien no es root, y los números
    con que las conocen los `fs`;
  - `login.rs` tiene el hilo que mira las cuentas y PBKDF2 con HMAC-SHA256. El SHA-256 es el de
    `helix-user` (`sha256.rs`, el mismo fichero);
  - `linux.rs` tiene las llamadas, `/dev/helix/login`, `chown` y `access` con los ids reales.
    `task.rs` pide `x` en `execve`, y `storage.rs` le dice a cada `fs` las credenciales
    (`CREDENTIALS`) antes de la primera petición que las lleva.
- En `fs` (`fs.rs` y `commit.rs`):
  - los nodos de la capa tienen dueño y grupo, y el *commit* los guarda;
  - `permits`, `may_change_in`, `may_own` y `own` hacen lo que dice el diseño. La caché de rutas
    de la mejora 11 va también por credenciales.
- `fs-protocol.rs`: `Request::cred`, `CREDENTIALS`, `CHOWN` y `error::NOT_PERMITTED`.
- En el anfitrión:
  - `kernel/accounts.py` hace `passwd`, `group` y `shadow`, y lo llama `wine-tree.sh`, donde
    nacía `/etc/passwd`;
  - `helixfs.py --owner` da dueño, grupo y permisos a una ruta: `/etc/shadow` 0:0 0600 y `/ana`
    1001:1001 0700.
- `helix-term --login` (`helix-term/src/login.rs`) pide entrar. `kernel/k1.py` entra como
  `helix`.
- La prueba es `tests_u1.rs`, `kernel/u1.sh`, `u1.py` y `linux-check usuarios` y `entra`
  (`ONLY=U1 RUNS=0 bash kernel/run.sh`).

Por el camino, al construir, más de lo que decía el diseño:
- `kill` y los grupos de `kill` también siguen las reglas de Linux (`kill_ok_by_cred`): solo a
  los procesos de su usuario, y `SIGCONT` también a los de su sesión. Si no, cualquiera podría
  parar los procesos de otro;
- `SO_PEERCRED` dice las credenciales del otro extremo, y `/proc/<pid>/status`, las del
  proceso;
- los grupos que da la entrada empiezan por el propio, como `initgroups` en Linux: `id` dice
  `groups=1001(ana)`.

En la primera ejecución de desarrollo:
- las 40 líneas de `linux-check usuarios`, las mismas que las de Linux;
- en la pantalla, 7 de 7 en el arranque 1 y 3 de 3 en el 2. Lo que `ana` hizo en su casa en el 1
  estaba en el 2, y era suyo;
- U1.1 y U1.3 pasaron en los dos arranques. U1.2 falló por la prueba, no por Hélix: ejecutaba
  `/bin/cat`, que no es un fichero en el disco de Hélix (`cat` es de BusyBox, y `linux-check
  entra` lo ejecuta sin intérprete). Corregido a `/usr/bin/busybox cat`; lo que se mira no
  cambió. En la segunda ejecución pasó todo, U1.2 también.

`ONLY=K1`, con la entrada de `helix` antes: sus 5 comprobaciones de la pantalla, y K1.1 y K1.2.

Como los permisos los mira ahora todo `fs` para todo programa de Linux, se volvieron a pasar
otras piezas:
- `ONLY=SYS`, sus 7 comprobaciones; `ONLY=M10`, sus 6;
- `ONLY=V1`, todo: los tres arranques, el anfitrión y las mismas líneas que Linux;
- `ONLY=D6`, N5 entero y la cadena de la mejora 7; `M8_ONLY=1`, 3 de 3 arranques;
- `ONLY=M11`: N11 entero (T1 y T2 también) y M11 menos M11.1, la medida: 525 024 ciclos por
  apertura, con un límite de 450 000. Antes de U1 había dado 438 115 y 476 035.

M11.1 subió porque cada `open` leía dos veces el inodo, una para los permisos y otra para la
respuesta, y la caché de rutas hacía una clave nueva en cada búsqueda. Ahora se lee una vez
(`permits_of`), y la caché va por credenciales y luego por ruta. Con eso:
- M11.1 dio 473 675 ciclos: lo de antes de U1, y aún por encima del límite, como en una de las
  dos ejecuciones de antes. Esa comprobación tiene poco margen; lo dirá su tanda;
- U1 volvió a pasar entera.

En esa última ejecución de `ONLY=M11`, `n11.sh` no llegó a hacer T2. `helixfs.py --tamper`
leyó mal un byte de `/out/disk.img`, la misma imagen con la que T2 había pasado en la ejecución
anterior. Es la carpeta de Windows que Docker Desktop comparte, no Hélix (está en
`papercuts.md`).

No probado: que se cumpla un `chown` de grupo a uno suplementario (las cuentas de prueba no
tienen grupos suplementarios), y el bit setgid de una carpeta.

No cuenta: falta su tanda.

## A1 · Programas instalados: corre lo que la persona aprueba

Con el sello (N11), solo es código lo que está en el disco sellado. Es lo que hace que nada extraño
corra, pero también que nadie pueda instalar un programa: en `/home` o en `/tmp`, un programa no
corre, y una biblioteca no se puede cargar.

**Diseño** (fijado el 2026-11-14, antes de construirlo). Es la idea de macOS, Gatekeeper: un
programa de fuera corre si alguien responde por él. Aquí responde la persona, por su canal (P1),
como pide R3.
- **Lo que se aprueba es el contenido**: el SHA-256 del fichero entero, no su nombre. Si se cambia
  un byte, ya no es el aprobado.
- **Proponer.** Una propuesta de un tipo nuevo, `program <ruta>`, en `/dev/helix/proposals`:
  - el núcleo lee el fichero con las credenciales de quien propone (U1): si no lo puede leer, no
    hay propuesta (`EACCES` o `ENOENT`);
  - el núcleo anota la ruta, el tamaño y el SHA-256 que tiene en ese momento. La consola de la
    persona lo muestra, junto con quién lo pide y por qué;
  - lo calcula un hilo del núcleo, y el proceso espera sin ocupar el procesador.
- **Aprobar.** Con A, el SHA-256 pasa a la lista de aprobados del núcleo:
  - se guarda en el volumen de datos (V1), en `/home/.helix/programs`, del usuario 0 y 0600, para
    que ningún programa lo lea ni lo cambie. El núcleo la lee al arrancar;
  - sin volumen de datos, la lista vive en memoria, hasta que se apague.
- **Correr.** Con sello, lo que no está en el disco sellado:
  - `execve` lo corre si su SHA-256 está en la lista. El núcleo ya lee el programa entero para
    cargarlo, y lo calcula entonces;
  - `mmap` con `PROT_EXEC` lo deja si el SHA-256 del fichero está en la lista (las bibliotecas de un
    programa instalado). Lo calcula el hilo del núcleo, mientras el proceso espera;
  - lo que se mapeó de un fichero aprobado, `mprotect` puede hacerlo ejecutable; lo demás, como
    hoy, no.
- Lo del disco sellado corre como hoy, sin mirar la lista, y los guiones (`#!`) siguen como en
  N11.
- Fuera de A1: quitar un programa de la lista, aprobar una carpeta entera de una vez, y las firmas
  de quien hace el programa (la notarización de macOS).

**Cómo se probará** (`kernel/a1.sh`, `ONLY=A1`, en Hélix: Linux no tiene nada igual). Dos
arranques con el disco sellado y un volumen de datos; QMP hace de persona, como en P1:
- **Arranque 1**:
  - `/tmp/lc`, una copia de `linux-check` con un byte de más al final, no corre: `EACCES`;
  - `helix` propone `program /tmp/lc`. La propuesta dice el tamaño y el SHA-256 que el anfitrión
    calculó de esa copia. La persona la aprueba (Ctrl+Alt+H, A, Esc), y entonces `/tmp/lc` corre;
  - con otro byte más, ya no corre;
  - una biblioteca copiada a `/tmp` con un byte de más, por `LD_LIBRARY_PATH`, no se carga (como en
    N11.4). Propuesta y aprobada, el mismo programa corre con ella;
  - `ana` copia `/tmp/lc` a su casa;
  - una propuesta de un fichero que quien propone no puede leer no se hace (`EACCES`).
- **Arranque 2**: la copia de `ana` corre sin aprobarla otra vez, porque la lista se guardó. Lo
  que nadie aprobó sigue sin correr.
- Durante los dos, el sello cuadra, y el disco sellado no cambia.

**Construida (2026-11-14)**:
- `helix-kernel/src/approvals.rs` tiene la lista y su hilo. Calcula el SHA-256 con las
  credenciales de quien lo pide (`storage::read_file_as`), y guarda la lista en el volumen de
  datos.
- `person.rs` tiene el tipo `program` (`program_path`, `propose_program`), y al aprobarlo lo pone
  en la lista.
- `task.rs` (`approved`) deja correr un programa aprobado. `linux.rs` deja mapear con
  `PROT_EXEC` un fichero aprobado, mientras el proceso espera al hilo (`Task::approved_map`), y lo
  que se mapeó de él puede hacerse ejecutable.
- La prueba es `tests_a1.rs`, `kernel/a1.sh` y `a1.py` (`ONLY=A1 RUNS=0 bash kernel/run.sh`).

En la primera ejecución de desarrollo:
- pasaron A1.1, A1.4 y A1.5. En el segundo arranque, la copia de `ana` corrió sin aprobarla otra
  vez;
- A1.2 y A1.3 fallaron por la prueba, no por Hélix. La biblioteca se copiaba de
  `/usr/lib/x86_64-linux-gnu/`, y en el disco está en `/lib/x86_64-linux-gnu/`. Y se esperaba un
  «Permission denied» que el `printf` de BusyBox no escribe cuando falla un `write`: Hélix sí
  rechazó la propuesta (`exit 1`). Lo que se mira no cambió: la propuesta no está en la lista.

En la segunda ejecución pasó todo: A1.1 a A1.5, y el disco sellado igual tras los dos arranques.

Lo que se mapea es lo que hay en el fichero al mapearlo. Entre que el hilo lo lee y que se mapea,
un fichero de la capa puede cambiar: eso no se mira todavía.

No cuenta: falta su tanda.

## R1 · La red como servicio: el cable, encenderla, y que los programas la vean

N15 hizo la red: el driver, la pila propia, DHCP, TCP, UDP e ICMP. Pero solo la enciende un
fichero de arranque de prueba, el cable no se ve, y ningún programa puede saber qué red hay: no
hay `/sys/class/net`, ni los `ioctl` de las interfaces, ni netlink. `ip addr`, `ifconfig` y el
escritorio no ven nada.

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **El cable.**
  - Cada driver mira en cada vuelta si la tarjeta tiene enlace, y lo pone en su página de
    control: `virtio-net`, por `VIRTIO_NET_F_STATUS` y el estado de su configuración;
    `e1000`, por el bit LU de su registro STATUS.
  - La pila lo ve cambiar. Sin cable, la interfaz está caída y no sale nada; la dirección se
    queda, como en Linux. Al volver el cable, con la red encendida, la pila comprueba su
    concesión de DHCP otra vez (RFC 2131, 3.7: INIT-REBOOT), o empieza de nuevo.
  - El puerto serie dice cada cambio.
- **Encenderla.**
  - El sistema arranca el driver y la pila en todo arranque con tarjeta. Nada sale hasta que
    está encendida (R9).
  - La enciende la persona: una propuesta `network on` (o `network off` para apagarla), que
    cualquier programa puede hacer y que se aprueba en su consola (P1). `helix-launchctl network
    on` la hace.
  - Se recuerda en el volumen de datos (V1), en `/home/.helix/network`, del usuario 0 y 0600.
    Sin volumen de datos, se pregunta en cada arranque.
- **Que los programas la vean**, como en Linux:
  - las interfaces son `lo` (índice 1) y `eth0` (índice 2);
  - `/sys/class/net/<interfaz>/`: `address`, `carrier`, `operstate`, `mtu`, `ifindex`, `type`
    y `flags`;
  - `/proc/net/dev` y `/proc/net/route`;
  - `/etc/resolv.conf`, con el DNS que dio DHCP, por encima del del disco sellado si lo hay;
  - los `ioctl` de `ifconfig`: `SIOCGIFCONF`, `SIOCGIFFLAGS`, `SIOCGIFADDR`, `SIOCGIFNETMASK`,
    `SIOCGIFBRDADDR`, `SIOCGIFHWADDR`, `SIOCGIFMTU`, `SIOCGIFINDEX` y `SIOCGIFNAME`;
  - netlink (`AF_NETLINK`, `NETLINK_ROUTE`): las listas `RTM_GETLINK`, `RTM_GETADDR` y
    `RTM_GETROUTE`, las que piden el `ip` de BusyBox y el `getifaddrs` de glibc;
  - cambiar direcciones o rutas desde un programa da `EPERM`, como en Linux sin
    `CAP_NET_ADMIN`: nadie es root.
- Fuera de R1: wifi, IPv6, más de una tarjeta, direcciones fijas, los avisos de netlink
  (`RTMGRP_*`) y el escritorio (R2).

**Cómo se probará** (`kernel/r1.sh`, `ONLY=R1`):
- La red de QEMU (la de usuario: DHCP da 10.0.2.15, el router es 10.0.2.2 y el DNS 10.0.2.3),
  con `virtio-net`. El cable se quita y se pone por QMP (`set_link`).
- `linux-check red`, en Hélix y en Linux: las mismas líneas. Linux, el de las demás piezas, con su
  `virtio_net` y el `udhcpc` de BusyBox. Lo que dicen:
  - `/sys/class/net/eth0` y lo que da netlink (las tres listas): con cable, sin él y con él otra
    vez;
  - las mismas tres cosas por los `ioctl`, la ruta por defecto y el `nameserver`.
- En Hélix, dos arranques con un volumen de datos y la persona por QMP, como en P1:
  - antes de encenderla, el driver no ha mandado ni una trama;
  - la persona aprueba `network on`, y DHCP da la dirección;
  - en el segundo arranque, la red se enciende sola, porque se recordó, y da la misma
    dirección.

**Construida (2026-11-14)**:
- Los drivers (`virtio-net.rs` y `e1000.rs`) ponen el enlace y los bytes en la página de control
  (`control::LINK`, `RX_BYTES` y `TX_BYTES`). `virtio-net` toma `VIRTIO_NET_F_STATUS` si el
  dispositivo lo ofrece.
- La pila (`helix-net`, `set_carrier` y `down`; la tarea `net`) le cuenta al núcleo, sin que se lo
  pida, su estado (`net-protocol.rs`, `State`) cuando cambia, y cada 2 s si cambian los
  contadores. `op::DOWN` la apaga.
- En el núcleo:
  - `net.rs` guarda el estado. `service` arranca la red con el sistema y la enciende si el
    volumen de datos lo recuerda; `want` la enciende o la apaga cuando la persona lo aprueba;
  - `person.rs` tiene el tipo `network on|off`, y `helix-launchctl network on|off` lo propone;
  - `netif.rs` hace los ficheros, los `ioctl` y netlink.
- La prueba es `tests_r1.rs`, `kernel/r1.sh`, `r1.py`, `r1-init.sh` y `linux-check red`
  (`ONLY=R1 RUNS=0 bash kernel/run.sh`).
- La vista previa (`kernel/preview.sh`) lleva ahora una tarjeta en la red de usuario de QEMU.

En la primera ejecución de desarrollo pasó todo:
- R1.1: con la red apagada, el driver no mandó ni una trama;
- R1.2: la persona la encendió, y DHCP dio 10.0.2.15, con el router 10.0.2.2 y el DNS 10.0.2.3;
- R1.3: el cable salió y volvió a entrar, y el puerto serie lo dijo;
- R1.4: en el segundo arranque se encendió sola, sin propuesta, con las mismas 15 líneas que el
  primero;
- las 45 líneas «R1 ...», las mismas que las de Linux, con su `virtio_net` y el `udhcpc` de
  BusyBox: `/sys/class/net/eth0`, las tres listas de netlink, los `ioctl` y `resolv.conf`, con el
  cable, sin él y con él otra vez.

Como la red arranca ahora con el sistema, y los drivers y la pila cambiaron, se volvieron a pasar
otras piezas:
- `ONLY=E1`: apagar y reiniciar, bien. `ONLY=U1`: todo, las 40 líneas iguales a Linux y la pantalla;
- `ONLY=N15` falló la primera vez: N15.1, R3, R5 y R8. La causa fue `/etc/resolv.conf`. El árbol
  de N15, que está en el disco sellado, fija su propio DNS de laboratorio (10.0.2.2), y R1 lo tapaba
  con el que da el DHCP de QEMU (10.0.2.3). Los nombres dejaron de resolverse, las descargas
  fallaron, y R5 vio preguntas al DNS que no eran de los programas;
- `ONLY=SYS` falló SYS.5: esperaba la red sin arrancar (`started no`), y ahora el sistema la
  arranca, apagada.

Cambiado después de esos arranques, antes de cerrar R1:
- el `resolv.conf` de DHCP solo vale cuando la red es el servicio del sistema (`net::is_service`).
  El arranque de N15 la arranca él mismo, y su disco dice cuál es su DNS. Es lo que dice el
  diseño de R1 para el sistema; N15 sigue como lo fijó N15;
- `/proc/helix/net` dice también si está encendida (`on`) y el cable (`cable`), y SYS.5 mira que
  la red no esté encendida sin la persona.

Con eso, otra vez: `ONLY=N15`, sus 10 comprobaciones y 6 de 6 criterios del anfitrión; `ONLY=SYS`,
sus 12; y `ONLY=R1` entero, con las 45 líneas iguales a Linux.

**Nota del 2026-11-14, al probar la cuarta tanda.** El arranque completo (`RUNS=1`), que no se pasó
al cerrar R1, falló en N8.4 (c): `linux-check inet` esperaba `EAFNOSUPPORT` para `AF_NETLINK`, como
fijó N15 (R7) cuando Hélix no tenía netlink. Con R1 sí lo tiene, para `NETLINK_ROUTE`. Cambia la
comprobación, no el criterio de N8.4 (ningún derecho de más): un `socket(AF_NETLINK, SOCK_STREAM)`
da `ESOCKTNOSUPPORT`, como en Linux (R1 daba `EINVAL`, que no es lo que da Linux, y se corrige), y
uno de datagramas de `NETLINK_ROUTE` se abre. `AF_INET6` sigue dando `EAFNOSUPPORT`.

No cuenta: falta su tanda.

## W1 · El sonido de los programas de Windows (construida el 2026-12-11, antes de fijar su prueba)

Un programa de Windows suena por Wine, y Wine suena por un driver suyo que habla con el sistema de
sonido de Linux. El Wine 9.0 de Ubuntu 24.04 trae dos: `winealsa.drv`, que usa `alsa-lib` y el
dispositivo directamente, y `winepulse.drv`, que usa `libpulse` y un servidor de PulseAudio. No trae
`wineoss`. La pieza dice «por el servidor de D4»: el sonido de Wine se mezcla con el resto.
Construida, como N20 y N21, antes de fijar su prueba (construir primero, integrar después): lo de
abajo es el diseño y una propuesta de prueba, y nada se ha probado aún en una máquina.

**Diseño**:
- **`helix-sound` habla el protocolo nativo de PulseAudio**, el que habla `libpulse` (la de Ubuntu,
  sin tocar). Es lo mismo que hace PipeWire en Linux, y vale para todo programa con `libpulse`, no
  solo para Wine.
  - Está escrito a partir de las fuentes de PulseAudio 16.1 (la versión de Ubuntu 24.04): el lado del
    servidor de lo que pide `libpulse`, campo a campo, en la versión 32 del protocolo.
  - Está en `kernel/helix-sound/src/pulse/`, código puro:
    - `tagstruct.rs`: los valores de un paquete;
    - `frame.rs`: las tramas del socket;
    - `convert.rs`: el formato de cada flujo, al de la mezcla;
    - `connection.rs`: un cliente y sus flujos.
- **Por el mismo socket que D4**, `/tmp/helix/sound.sock`, y el mismo servicio bajo demanda. Una
  conexión que no empieza por «HSND» ni por «HVOL» habla PulseAudio: sus cuatro primeros bytes son
  la longitud de una trama, y ninguna es tan larga.
- **Lo que hace**:
  - Un sumidero, `helix`, a 48000 Hz, 16 bits y estéreo, con el volumen de S2: se ve y se cambia
    también desde PulseAudio.
  - Flujos de reproducción en cualquier formato de PCM: U8, S16, S24, S24_32, S32 y float32, en los
    dos órdenes de bytes, a cualquier frecuencia (con interpolación lineal) y con cualquier número de
    canales (uno a los dos lados; de más, los dos primeros).
  - `REQUEST` según lo que el flujo tiene y su `tlength`. `STARTED` y `UNDERFLOW`. Pausa (*cork*),
    vaciado, arranque forzado, prebúfer, `DRAIN`.
  - La latencia: el índice de lectura (los bytes tomados) y lo que el dispositivo tiene sin sonar,
    de lo que `libpulse` saca la hora que Wine le pide.
- **Lo que no hace, y lo dice**:
  - Grabar: no hay fuentes, y un flujo de grabación falla como sin ninguna.
  - Memoria compartida: nunca la ofrece, así que el audio va en las tramas.
  - Muestras subidas, módulos, tarjetas y mover flujos: a lo demás contesta `PA_ERR_NOTSUPPORTED`,
    sin cerrar la conexión.
- **Cómo llega un programa de la sesión**:
  - Los sockets del sistema son de la cuenta 999 (L1), y `libpulse` se conecta a una ruta. Por eso
    `helix-session`, como la persona, escucha donde `libpulse` busca por defecto,
    `$XDG_RUNTIME_DIR/pulse/native`.
  - Por cada cliente pide al gestor una conexión `sound`, como las de antes, y pasa los bytes en los
    dos sentidos.
  - Sin variables nuevas ni sockets abiertos a todos.
- **El dispositivo** está abierto mientras algo suena. Un cliente de PulseAudio conectado pero en
  pausa no lo retiene.
- **En el disco**:
  - `libpulse0`, `libasyncns0` y `libsndfile1` con sus códecs, en `kernel/apps/w1.txt`. El árbol del
    escritorio ya tenía D-Bus, systemd, X11, xcb y AppArmor.
  - De Wine, `winepulse.drv` y su mitad de Unix, `mmdevapi`, `winmm`, `msacm32`, `dsound`, XAudio2
    2.7 a 2.9, X3DAudio, `avrt` y `ksuser`, en `kernel/w1-files.txt`, cada uno con su SHA-256.
    Salen del paquete, no de trazar un programa como los de W2: la integración dirá si falta algo.

**Cómo se probará** (la propuesta):
- En QEMU, con `-audiodev wav`, como D4: un programa de Windows hace sonar una señal fija con
  `waveOut` (un modo nuevo de `windows-check`), y otra con XAudio2. A la vez suena `helix-play`.
- En el WAV están las dos señales, mezcladas, muestra a muestra después de pasar de float a 16
  bits.
- El mismo programa en el Wine de Ubuntu sobre el PulseAudio de Ubuntu, para comparar lo que oye
  `libpulse`.

**Al construirlo** (2026-12-11):
- **El protocolo se prueba en el anfitrión** (`cargo test -p helix-sound --lib`, también en
  `check.sh`) con un cliente que escribe y lee como `libpulse`, con el orden y las comprobaciones de
  `context.c`, `introspect.c` y `stream.c`:
  - el saludo;
  - el servidor y su sumidero, como los lee `context_get_sink_info_callback`;
  - un flujo en float como lo pide Wine, sonando, pidiendo más y quedándose sin nada;
  - lo que no hace.
- **`alsa.rs` lleva sus llamadas al sistema tras `cfg(target_arch = "x86_64")`**, para que la
  biblioteca compile y se pruebe también en el Mac.

## B1 · Arrancar en el escritorio

Hoy el sistema arranca `helix-launch`, y este `helix-term` con su login: una consola. Un sistema de
verdad arranca en su pantalla gráfica, y la consola queda para cuando hace falta.

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **La pantalla de arranque.** Desde que el núcleo tiene la pantalla de UEFI hasta que la toma
  `helix-display`, el núcleo pinta el nombre de Hélix y una barra que avanza con lo que arranca (el
  disco, la entrada, el sistema, la pantalla). Sin texto de depuración, salvo si algo falla: entonces
  dice qué.
- **El orden.** `helix-launch` arranca, como servicios del sistema, `helix-display` y sobre él el
  gestor de sesiones (`helix-session`, de L1), que enseña la pantalla de entrada.
- **La consola, detrás.** `helix-term` sigue corriendo. Ctrl+Alt+F2 la trae y Ctrl+Alt+F1 vuelve al
  escritorio, como los terminales virtuales de Linux. La pantalla y la entrada son de uno solo a la
  vez: el núcleo se las da al que está delante, y el otro espera sin pintar.
- **Si el escritorio cae.** Si `helix-display` o el gestor no arrancan, o mueren tres veces seguidas,
  el sistema pasa a la consola y dice en ella por qué.
- La consola de la persona (Ctrl+Alt+H) sigue por encima de todo.

**Prueba** (`kernel/b1.sh`, QMP como la persona, sin fichero de prueba de arranque):

| # | Criterio |
|---|---|
| B1.1 | **Arranca en la pantalla de entrada.** Las fotos de la pantalla enseñan primero la de arranque y después la de entrada, sin que nadie toque nada |
| B1.2 | **La consola, detrás.** Ctrl+Alt+F2 trae `helix-term` con su «login:», y Ctrl+Alt+F1 devuelve la pantalla de entrada como estaba |
| B1.3 | **Si el escritorio cae.** Con `helix-display` sin poder arrancar (un fichero de prueba lo impide), el sistema acaba en la consola, y la consola dice por qué |
| B1.4 | **Lo demás, igual.** SYS, K1, U1 y P1 pasan |

**Diseño detallado** (2026-11-14, antes de construirlo):
- **Qué arranque es el del sistema.** Hoy un arranque sin fichero de arranque es el de las pruebas
  N1 a N11 (`kernel/run.sh`), y eso no cambia. El arranque del sistema es el que lleva en la
  partición de arranque `\HELIX\PROGRAMS\system.boot` (su texto da igual). Es el fichero que lleva un
  sistema instalado (I1 lo escribe), no uno de prueba: así se lee «sin fichero de prueba de
  arranque» en la prueba de B1. Lo hace `helix-kernel/src/startup.rs`.
- **La pantalla de arranque** (`bootscreen.rs`): el fondo de Hélix, «Hélix» en el centro con la
  letra del núcleo (`font.txt`) a escala de la pantalla (cada punto, `alto / 90` píxeles; la tilde
  de la é la dibuja aparte), y debajo una barra de un tercio del ancho que se llena en cuatro pasos:
  el disco, la entrada, el sistema (`helix-launch` arrancado) y la pantalla (`helix-display` la
  toma). El puerto serie dice cada paso (`HELIX-BOOT: step N of 4: ...`). Si algo del núcleo falla
  (el disco no arranca, `helix-launch` no arranca), lo dice debajo de la barra, en rojo, con la
  letra a escala 2, y en el puerto serie (`HELIX-BOOT: FAILED: ...`). El núcleo pinta mientras
  nadie tiene la pantalla delante.
- **La cuenta del sistema.** `helix-system` (999, grupo 999), en `/etc/passwd` y `/etc/group` del
  disco sellado (`kernel/accounts.py`), con `!` en `/etc/shadow`: no tiene contraseña, nadie entra
  como ella. En el arranque del sistema, el núcleo arranca `helix-launch` con sus credenciales
  (`system::start_desktop`), y todos los servicios son suyos. En los arranques de prueba (SYS, K1,
  U1, P1, R1...) siguen siendo `helix`, como fijó U1: sus pruebas no cambian.
- **El orden.** `helix-launch --desktop` lee también `/etc/helix/desktop.d/*`
  (`kernel/desktop.d/escritorio`): `pantalla` (`helix-display`, con
  `XDG_RUNTIME_DIR=/tmp/helix/display`) y `sesiones` (`helix-session`, de L1), que espera al socket
  de la pantalla. `consola` (`helix-term`) sigue, de `services.d`. Una línea de servicio acepta ahora
  `NOMBRE=VALOR` delante del programa (su entorno), y un modo nuevo, `desktop`: se mantiene vivo
  como `keep-alive`, pero si termina tres veces seguidas (sin haber corrido 60 s entre medias), el
  gestor deja de arrancar los servicios `desktop`, escribe por qué en `/tmp/helix/desktop.failed`
  (el servicio, su último código y la última línea de su registro) y pide al núcleo que traiga la
  consola delante.
- **Las consolas** (`consoles.rs`). La 1 es el escritorio (`helix-display`) y la 2 la terminal
  (`helix-term`). Cada una la reclama su programa con un `ioctl` sobre su descriptor de `/dev/fb0`,
  propio de Hélix (en Linux da `ENOTTY`, y los dos lo ignoran):
  - `HELIX_CONSOLE_CLAIM` (`0x48C0`, el número de la consola como argumento);
  - `HELIX_CONSOLE_STATE` (`0x48C1`): 1 si está delante, 0 si detrás, y olvida el aviso pendiente;
  - `HELIX_CONSOLE_SHOW` (`0x48C2`, la consola): la trae delante. Solo la cuenta del sistema (lo usa
    `helix-launch` al rendirse).

  Solo en el arranque del sistema (`consoles::enable`): en los demás, reclamar no hace nada y
  `STATE` dice siempre 1, así que `helix-term` y `helix-display` se portan como hoy en K1, N12 y N13.
- **De quién es la pantalla.** El núcleo lleva qué consola está delante (0 al principio: la suya,
  la de arranque).
  - Cuando la consola 1 la reclama por primera vez, pasa delante y la de arranque termina. Si la 2
    reclama antes, espera detrás.
  - Ctrl+Alt+F1 y Ctrl+Alt+F2, vistos en `input::deliver` como Ctrl+Alt+H, traen esa consola si
    alguien la reclamó y sigue vivo; si no, nada. Ninguna de esas teclas llega a nadie.
  - Lo que una consola de detrás pinta no llega a la pantalla, sin que ella colabore: el núcleo
    cambia las páginas de su `mmap` de `/dev/fb0` por una página propia que no se ve (todas a la
    misma), y al traerla delante le devuelve las del framebuffer (`memory::remap`). El núcleo apunta
    cada `mmap` de `/dev/fb0` (proceso, dirección, páginas), y antes de cambiar una página mira que
    sigue siendo la del framebuffer o la suya. Los hijos que hace `fork` no se tocan (`helix-term`
    hace `execve` en seguida).
  - Al cambiar, el núcleo avisa a las dos: `poll` de `/dev/fb0` da `POLLPRI` hasta que la consola
    pregunta con `HELIX_CONSOLE_STATE`. La que pasa delante lo pinta todo otra vez; la que pasa
    detrás deja de pintar y olvida las teclas que tenía apretadas (y `helix-display` quita el foco
    del teclado a su ventana, `wl_keyboard.leave`, y lo devuelve al volver).
- **De quién es la entrada.** Con las consolas en marcha, de `/dev/input/eventN` solo lee la consola
  de delante: para las demás no hay nada que leer (`poll` no avisa, `read` espera o da `EAGAIN`). Al
  cambiar de consola, lo que nadie leyó se tira.
- **Solo la cuenta del sistema** abre `/dev/fb0` y `/dev/input/eventN` en el arranque del sistema
  (`EACCES` para las demás): ningún programa de una persona puede pintar encima de la pantalla de
  entrada ni leer las teclas de otra.
- **Si el escritorio cae.** Lo decide `helix-launch` (los servicios `desktop`, arriba): pide
  `HELIX_CONSOLE_SHOW 2`, y `helix-term`, al pasar delante, escribe en su pantalla lo que dice
  `/tmp/helix/desktop.failed`, antes del «login:». Si es el núcleo el que falla, lo dice la pantalla
  de arranque.
- **La prueba** (`kernel/b1.sh`, `b1.py` y `tests_b1.rs`):
  - B1.1 y B1.2: `system.boot` y el disco sellado con un volumen de datos. El núcleo de prueba
    (`tests_b1.rs`, con el fichero `b1.boot` = `watch`) hace lo mismo que el arranque del sistema y
    dice por el puerto serie cada cambio de consola. `b1.py` saca fotos por QMP: la de arranque (el
    fondo, y la barra donde la pinta el núcleo) y luego la de entrada (`helix-session` dice
    `greeter shown`; su color de fondo, `#0b1220`, en la mayor parte de la foto). Ctrl+Alt+F2: lee
    «login:» con `font.txt`, como `k1.py`; Ctrl+Alt+F1: la foto, igual que antes de F2 (menos del
    0,5 % de los píxeles distintos, por el cursor de texto). Al final entra como `helix` en la
    consola y hace `touch /tmp/b1.done`.
  - B1.3: `b1.boot` = `no-desktop`: el núcleo no deja reclamar la consola 1 (`EPERM`), así que
    `helix-display` termina con error en cada arranque. El núcleo espera a que la consola 2 esté
    delante y `b1.py` lee en la foto la razón (`the desktop could not start`) y el «login:».
  - B1.4: los arranques de SYS, K1, U1 y P1, sin cambios.

**Construida en su rama, sin probar todavía en QEMU** (2026-11-14):
- En el núcleo: `startup.rs` (el arranque del sistema, con `system.boot`), `bootscreen.rs` (la
  pantalla de arranque), `consoles.rs` (las consolas: quién tiene la pantalla y la entrada, la
  página que nadie ve, los `ioctl` y `POLLPRI`), y lo poco que tocan en `linux.rs` (abrir `/dev/fb0`
  y `/dev/input`, su `mmap`, `poll` y `read`), `input.rs` (Ctrl+Alt+F1 y F2), `screen.rs`,
  `task.rs` (`spawn_from_disk_as`) y `system.rs` (`start_desktop`). La prueba, `tests_b1.rs`.
- `helix-launch --desktop`, `kernel/desktop.d/escritorio`, el modo `desktop` y el entorno en las
  líneas de servicio, y sus registros 0600 en ese arranque. `helix-display` y `helix-term` reclaman
  su consola, dejan de pintar detrás y lo pintan todo al volver; `helix-display` ya no dice las
  teclas en su registro si se lo piden (`HELIX_DISPLAY_KEYS=quiet`). `kernel/accounts.py` tiene
  `helix-system`.
- `kernel/b1.sh` y `b1.py`.
- Compilan el núcleo, el cargador, `helix-launch`, `helix-display`, `helix-term` y `linux-check`, y
  `cargo fmt --check` del espacio de trabajo pasa. Ninguna prueba de arranque se ha corrido: QEMU
  es de N13 durante la tanda.
- Lo que falta para correrla: que `run.sh` meta en el disco `/usr/bin/helix-session`,
  `/etc/helix/desktop.d/*` y los ficheros nuevos de `ui/`, y un brazo `ONLY=B1`. Y que el escritorio
  cargue en el núcleo propio (N13): sin eso, B1.1 no ve la pantalla de entrada.
- Sin probar, y donde puede fallar: que WebKit acepte la conexión de `WAYLAND_SOCKET` (L1); el
  cambio de páginas del `mmap` con más de una CPU (la mejora 13 tendría que avisar a las demás), y
  que el aviso de `POLLPRI` llegue a tiempo.

**Probada en QEMU** (2026-11-14, `ONLY=B1 RUNS=0`, en la copia de pruebas con `tanda4` en `4bf813b`;
no es la tanda):
- B1.1: el núcleo pasa (el sistema arriba, las consolas 0 → 1 → 2 → 1 → 2, la pantalla de entrada
  con el escritorio delante), y en las fotos, la pantalla de arranque y luego la de entrada
  (`['other', 'ground', 'boot', 'ground', 'other', 'greeter']`: lo de antes de `boot` es del
  firmware, y `other` entre las dos es la pantalla de entrada a medio pintar).
- B1.2: Ctrl+Alt+F2 trae `helix-term` con su `login:`, y Ctrl+Alt+F1 devuelve la pantalla de entrada
  como estaba (0,000 % de píxeles distintos).
- B1.3: con el escritorio caído tres veces, la terminal delante y `/tmp/helix/desktop.failed` lo
  dice.
- Cambios antes de que pasara (en las pruebas, no en los criterios): `b1.py` mira la pantalla cada
  medio segundo hasta ver la de arranque, vuelve a mirar la última hasta que es la de entrada, y
  juzga el orden desde `boot`; el núcleo calcula sus SHA-256 en Rust, sin las instrucciones SHA (el `#NM` del hilo
  de entrada); 512 hilos y 512 pilas del núcleo (eran 64).

**Nota** (2026-11-21, en la pasada final; los criterios no cambian). B1.1 dijo que no, con las
pantallas `['other', 'ground', 'other', 'greeter']`. La de arranque estaba, pero con la barra aún
vacía: el primer paso de la barra llega después de la prueba del disco (`storage::report()`), y esa
vez las fotos la vieron solo antes. `b1.py` la reconocía solo por el color de la barra ya empezada;
ahora también por el del carril vacío (`TRACK`, de `bootscreen.rs`). En la segunda pasada
(`addff10`), `['other', 'boot', 'ground', 'other', 'greeter']`, y B1 entera pasa.

## L1 · Entrar desde el escritorio

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **`helix-session`**, el gestor de sesiones: un servicio del sistema. Enseña la pantalla de entrada
  y arranca la sesión de quien entra.
- **La pantalla de entrada** es parte de `ui/`, con el mismo aspecto que el escritorio: las personas
  de `/etc/passwd` con número de 1000 en adelante, cada una con su nombre (el campo de nombre de
  `/etc/passwd`) y su inicial en un círculo de color. Se elige una, se escribe la contraseña y se
  entra.
- **Entrar.** El gestor hace un proceso hijo, que escribe el nombre y la contraseña en
  `/dev/helix/login` (U1). Si cuadra, el hijo ya es esa persona, y arranca su sesión: `serve.py` y
  el quiosco, con su `HOME`, y con los ajustes del escritorio en su casa. Ningún proceso de la sesión
  es de otra persona ni del gestor. Si no cuadra, «Contraseña incorrecta» a los 2 segundos.
- **Bloquear** pide la contraseña de la cuenta, no una del escritorio: el proceso de la sesión la
  comprueba en `/dev/helix/login` con su propio nombre, y nada cambia de dueño. La contraseña
  propia del escritorio (`ui/session.js`, hito H1 de Hélix Live) desaparece en el núcleo propio.
- **Cerrar sesión**, desde Inicio: termina todo lo de la sesión (su sesión de G1), y vuelve la
  pantalla de entrada. Una persona a la vez: cambiar de persona es cerrar sesión.

**Prueba** (`kernel/l1.sh`, QMP como la persona):

| # | Criterio |
|---|---|
| L1.1 | **Las personas.** La pantalla de entrada enseña a `helix` y a `ana`, con su nombre |
| L1.2 | **Contraseña mal.** Dice «Contraseña incorrecta» a los 2 s, y nada cambia |
| L1.3 | **Entra ana.** Su escritorio; `serve.py` y el quiosco de su sesión son ella (`/proc/<pid>/status`: uid 1001), y sus ajustes se guardan en su casa |
| L1.4 | **Bloquear.** Se bloquea y se desbloquea con la contraseña de su cuenta, y no con otra |
| L1.5 | **Cerrar sesión.** No queda ningún proceso de ana, vuelve la pantalla de entrada, entra `helix`, y `helix` no puede leer la casa de ana (`EACCES`) |

**Diseño detallado** (2026-11-14, antes de construirlo):
- **Quién es quién.** `helix-session` y `helix-display` son servicios, de la cuenta del sistema
  `helix-system` (999, ver B1), que no es una persona: no sale en la pantalla de entrada y no tiene
  contraseña. `helix` (1000) sigue siendo una persona, y en el arranque del sistema ya no es la de
  los servicios. Lo de cada persona queda entre ella y el núcleo:
  - la pantalla de entrada (su página, su servidor y su quiosco) es de `helix-system`;
  - la sesión de una persona (todos sus procesos) es suya, y solo suya;
  - `/dev/fb0` y la entrada son de `helix-system` (B1): un programa de una persona no puede pintar
    encima de la pantalla de entrada ni leer teclas.
- **`helix-session`** (`kernel/helix-session`, Rust con la biblioteca estándar, como
  `helix-launch`), en tres papeles:
  - **el gestor** (sin argumentos, de `helix-system`): espera al socket de la pantalla
    (`/tmp/helix/display/wayland-0`), enseña la pantalla de entrada, hace entrar y espera a que
    acabe cada sesión; y vuelta a empezar. Dice lo que hace en su registro
    (`/tmp/helix/log/sesiones.log`): `greeter shown`, `login NAME: wrong`, `session NAME started
    (process N)`, `session NAME ended`;
  - **el hijo que entra**: lo hace el gestor con `fork`. Escribe «nombre\ncontraseña\n» en
    `/dev/helix/login`. Si cuadra, ya es esa persona, y hace `execve` de
    `/usr/bin/helix-session --session`. Si no, termina con 1 (y el gestor responde «mal»);
  - **la sesión** (`--session`, ya la persona): lidera su propia sesión de G1 (`setsid`), prepara su
    sitio (`~/.config/helix-desktop`, 0700, para los ajustes del escritorio; `/tmp/run-<uid>`,
    0700, su `XDG_RUNTIME_DIR`), arranca `serve.py` y luego `helix-kiosk`, con `HOME`, `USER`,
    `LOGNAME` y `SHELL` de `/etc/passwd`, y los vigila: si uno termina, lo arranca otra vez, tres
    veces como mucho; después cierra la sesión.
- **Cómo se sirve la pantalla de entrada.** El gestor arranca `serve.py --greeter`, de
  `helix-system`, en el puerto de siempre (127.0.0.1:8090, el único que deja el quiosco): solo da
  `greeter.html`, `greeter.js`, `greeter.css`, `icons.js`, `GET /greeter/people` y
  `POST /greeter/login`; nada del escritorio. Habla con el gestor por un socket
  (`/tmp/helix/session/greeter.sock`, en una carpeta 0700 de `helix-system`), una petición por
  conexión: `login\nNOMBRE\nCONTRASEÑA\n`, y la respuesta `ok`, `wrong` o `error POR QUÉ`. El
  servidor no mira contraseñas: las pasa.
- **La página** (`ui/greeter.html`, `greeter.js`, `greeter.css`), con el aspecto del escritorio:
  - `/greeter/people` lee `/etc/passwd`: las cuentas de 1000 a 59999, por número, cada una con su
    nombre completo (el primer trozo del campo de nombre, hasta la coma) o, si no tiene, su nombre
    de cuenta, y su inicial en un círculo de un color que sale de su nombre (seis colores, los de
    acento del escritorio);
  - cada persona es un botón; con las flechas o el tabulador se elige, con Intro se abre su campo de
    contraseña, y Esc vuelve. Al empezar tiene el foco la primera, y la página no tiene nada que se
    mueva ni reloj (las fotos de B1 tienen que poder ser iguales);
  - con la contraseña mal, «Contraseña incorrecta» cuando responde el núcleo (a los 2 s), y el campo
    vacío otra vez; mientras, «Comprobando…».
- **Entrar**, paso a paso:
  1. el servidor pide `login`; el gestor hace el hijo y le da una pareja de sockets (`socketpair`),
     su enlace con la sesión, y una conexión ya hecha con `helix-display`;
  2. si el hijo termina con 1, el gestor responde `wrong`;
  3. si entra, la sesión dice `entered` por el enlace; el gestor responde `ok`, para el quiosco y el
     servidor de la pantalla de entrada (son suyos: puede), y dice `go`;
  4. la sesión arranca `serve.py` y el quiosco, y dice `ready`.
- **El quiosco de la sesión y `helix-display`.** El socket de la pantalla está en una carpeta 0700 de
  `helix-system`: ninguna persona puede conectar. La conexión la hace el gestor y la sesión la hereda,
  y el quiosco la recibe como `WAYLAND_SOCKET` (la variable de `libwayland` para una conexión ya
  hecha, con el descriptor sin `FD_CLOEXEC`). Si la sesión necesita otra (el quiosco arranca otra
  vez; los programas de C1), la pide por el enlace (`wayland\n`) y el gestor se la pasa con
  `SCM_RIGHTS`. `serve.py` puede pedirla igual a la sesión, por su propio enlace
  (`HELIX_SESSION_FD`): `wayland\n` da un descriptor, `logout\n` cierra la sesión.
- **Que nadie más hable con el `serve.py` de una persona.** 127.0.0.1 lo alcanza cualquier proceso
  del equipo (un servicio, un agente). El gestor da a cada servidor (el de entrada y el de cada
  sesión) un secreto nuevo, 16 bytes de `/dev/urandom` en hexadecimal, por el entorno
  (`HELIX_SESSION_TOKEN`), nunca en los argumentos. El quiosco abre `/?token=...`; el servidor
  responde con una cookie (`HttpOnly`, `SameSite=Strict`) y desde entonces pide la cookie en cada
  petición: sin ella, 403. Sin `HELIX_SESSION_TOKEN` (el prototipo, las pruebas de `ui/test`), no se
  pide nada, como hoy.
- **Los ajustes de cada persona** van a su casa: `serve.py --state-dir ~/.config/helix-desktop`.
  La casa de `helix` sigue siendo `/wine` (U1), en memoria.
- **Bloquear.** En una sesión de Hélix, `serve.py` bloquea siempre (no hace falta poner contraseña)
  y desbloquea escribiendo en `/dev/helix/login` el nombre de su propia cuenta y lo escrito. U1 ya lo
  deja sin efectos: si cuadra, las credenciales que da son las que el proceso ya tiene (`Credentials::of`
  de la misma cuenta, con los mismos grupos), y si no, `EACCES` a los 2 s. Nunca escribe otro nombre:
  con la contraseña de otra persona, no desbloquea (ni se hace esa persona). La espera de 2 s del
  núcleo es la única: la de H1 (`wait_s`) no se usa.
- **La contraseña propia del escritorio desaparece en Hélix.** `GET /lock` dice `account: true`;
  *Ajustes › Bloqueo* explica que se usa la de la cuenta y manda a *Ajustes › Personas*, y el paso del
  asistente del primer arranque no pide contraseña. Sin Hélix (no hay `/dev/helix/login`: el
  prototipo en Windows, Hélix Live), todo sigue como en H1.
- **Cerrar sesión** (Inicio › el menú de apagar, «Cerrar sesión»; o escribir «cerrar sesión» en la
  búsqueda de Inicio): `POST /session/logout`; `serve.py` lo dice a la sesión, y la sesión manda
  `SIGTERM` a todos los procesos de la persona (`kill(-1, ...)`, que en U1 llega solo a los suyos),
  espera 2 s, `SIGKILL` a los que queden, y termina. El gestor lo ve (`wait4`) y vuelve a la pantalla
  de entrada. En `ui/session.js`: `sessionInfo()` y `logout()`, para el menú de S2.
- **Lo que no cubre.** Si una persona mata su propio proceso de sesión, el gestor vuelve a la
  pantalla de entrada, pero lo demás de esa persona puede seguir corriendo: nadie más puede
  matarlo (no hay root). No puede leer nada de la siguiente (permisos, pantalla y entrada de
  `helix-system`, el secreto de su `serve.py`), pero si se queda con el puerto 8090, la siguiente
  sesión no arranca. Hace falta que el núcleo cierre una sesión entera (una señal a todo lo que
  salió de un `/dev/helix/login`): queda para después.
- **Nota** (2026-11-14, después de este diseño y antes de probarlo, a petición de la línea de los
  ajustes, S2): los servicios del sistema (`helix-launch`, `helix-sound`, `helix-time`) tienen sus
  sockets en `/tmp/helix`, de la cuenta del sistema; abrirlos a todos dejaría a cualquier programa
  apagar el equipo o parar servicios. El `serve.py` de una persona no los abre: le pide a su sesión
  `ask SERVICIO LÍNEA` por su enlace (`HELIX_SESSION_FD`, que solo tiene él), la sesión se lo pasa
  al gestor, y el gestor, como cuenta del sistema, lo manda al socket y devuelve la respuesta
  (`answer N` y N bytes). Solo lo pide la sesión que hay, que es la que está en la pantalla (una a
  la vez), y solo pasa lo permitido: de `launch`, `poweroff` y `reboot` (nunca parar un servicio);
  de `sound`, las líneas `HVOL` del volumen; de `time`, una línea corta. En `serve_session.py`,
  `broker(servicio, línea)`. La zona horaria de la persona (`~/.config/helix/timezone`, de S2) va en
  `TZ` a todo lo de su sesión, y el reloj de la pantalla de bloqueo la usa.
- **Nota** (2026-11-14, al juntar las piezas y antes de probarlo en QEMU): el sonido no cabe en
  `ask`. `HVOL` es binario (16 bytes, no una línea) y `HSND` manda muestras, no una línea corta.
  Así que el sonido va como la pantalla: `serve.py` pide `sound` por su enlace, la sesión se lo pide
  al gestor, y el gestor, como cuenta del sistema, abre una conexión nueva a
  `/tmp/helix/sound.sock` y se la pasa (`SCM_RIGHTS`), como hace con `wayland` y `ctl`. Una conexión
  para cada petición: `helix-sound` contesta un `HVOL` o toca un `HSND` y la cierra. Solo la pide la
  sesión que hay, la de la pantalla. `serve_system.py` la usa si la tiene (`SOUND_FD`), y si no,
  abre el socket como antes (fuera de una sesión). La línea `sound` de `ask` deja de hacer falta y
  se quita.
- **La prueba** (`kernel/l1.sh`, `l1.py`, `tests_l1.rs`): el arranque del sistema de B1 con un
  volumen de datos (`/home/ana`), y `l1.boot`. QMP hace de persona con el teclado (y Super, Intro,
  las flechas). El núcleo de prueba lee los registros (`sesiones.log`, los de `serve.py`) y
  `/proc/<pid>/status`, y dice por el puerto serie lo que ve:
  - L1.1: `serve.py --greeter` dice a quién enseña (`greeter: people helix (Hélix), ana (Ana)`);
  - L1.2: `ana` con una contraseña mal: `login ana: wrong` a los 2 s o más, y ningún proceso de ana;
  - L1.3: con la buena, `serve.py` y `helix-kiosk` de uid 1001, y tras pasar el asistente del primer
    arranque (Intro), `~/.config/helix-desktop/setup.local.json` en su casa, suyo;
  - L1.4: Super+L, una contraseña mal (la de `helix`): sigue bloqueado; la suya: desbloqueado (lo
    dice el registro de `serve.py`);
  - L1.5: «cerrar sesion» en Inicio; ningún proceso de 1001, `greeter shown` otra vez; entra
    `helix`, sus procesos son 1000, y `linux-check entra helix ... ls /home/ana` da `Permission
    denied`.

**Construida en su rama, sin probar todavía en QEMU** (2026-11-14):
- `kernel/helix-session`: el gestor, el hijo que entra y la sesión, con la conexión de la pantalla
  pasada por `WAYLAND_SOCKET` y `SCM_RIGHTS`, el secreto de cada servidor, el cierre de sesión con
  `kill(-1, ...)`, la zona horaria de la persona y lo que la sesión pide a los servicios del sistema
  (`ask`).
- En `ui/`: `serve_session.py` (lo importa `serve.py`, con cuatro líneas en él), `greeter.html`,
  `greeter.js` y `greeter.css`; en `session.js`, `sessionInfo()`, `logout()` y `accountLock()`; en
  `shell.js`, «Cerrar sesión» y «Bloquear» en el menú de apagar (por `addPowerItem` de `power.js`
  de S2 donde está) y «cerrar sesión» en la búsqueda de Inicio; *Ajustes › Bloqueo* y el
  asistente del primer arranque, con la contraseña de la cuenta.
- La prueba: `tests_l1.rs`, `kernel/l1.sh` y `l1.py`, sin correr. En el anfitrión,
  `ui/test/greeter_test.py` (Playwright y Edge sin pantalla, contra `serve.py --greeter` y un
  `helix-session` de mentira): 11 de 11, el secreto y su cookie, las personas con su nombre y su
  inicial, el teclado, «Contraseña incorrecta» a los 2,0 s, la entrada, nada del escritorio, dos
  fotos iguales y una persona nueva que aparece; y el bloqueo de la cuenta, que solo escribe el
  nombre de la propia sesión. `ui/test/desktop_test.py`: H1 a H3, H5, H6, I7 y J5 pasan; H4 (el
  aviso del temporizador «té», que espera 15 s) falló en dos ejecuciones y pasó en la tercera, y con
  el `ui/` de `main` también falló una vez: no viene de estos cambios.
- Sin probar: que GTK y WebKit tomen `WAYLAND_SOCKET` (con `GDK_BACKEND=wayland`); que el
  `serve.py` de una persona arranque en el núcleo propio (lo de N13); y el reparto de `ask` con los
  sockets de S2, cuyo formato (`HVOL`, `helix-time`) no he visto.

- **Nota** (2026-11-21, después de los arranques de Z1 y antes de la tanda; no cambia ningún
  criterio): con el escritorio ya ligero, L1.3 a L1.5 seguían fallando por dos fallos que no son de
  la pieza que se prueba. L1.3 decía «hers (FAILED)» porque `tests_l1.rs` leía la salida de
  `linux-check entra`, que la escribe como cadena de Rust, con `\n` de dos caracteres, como una sola
  línea; ahora la parte por ellos. L1.4 y L1.5 fallaban porque Super no llegaba a la página como
  `Meta`: WebKitGTK con Wayland no pone `metaKey` mientras Super está pulsada, y el nombre de la
  tecla puede ser `Super`. `ui/shell.js` lleva ahora la cuenta de Super él mismo (por `key` y por
  `code`), y Super+L y Super sola valen igual en Chromium que en WebKitGTK.

- **Nota** (2026-11-21 y 22, en la pasada final; no cambia ningún criterio). Con eso, L1.3 y L1.4
  pasaron, y L1.5 no. La foto de antes de cerrar sesión enseña el escritorio a medio pintar: al
  desbloquear, la página vuelve a cargar (`ui/session.js`), y Super llegó mientras cargaba. La
  persona espera ahora a que su escritorio haya vuelto, y 20 s más. El primer intento esperaba un
  `GET /apps` en el registro de `serve.py` (`addff10`), y no sirvió: `serve.py` solo escribe sus 80
  primeras peticiones y las lentas, la espera llegó a su límite (40 minutos) y, mientras, la pantalla
  de ana se bloqueó sola por no usarla. Ahora (`70cd28d`) es: la página cargada otra vez y, después,
  que `helix-kiosk` diga que su indicador del sistema inmune enseña algo (vacío hasta que `shell.js`
  ha pintado el escritorio; lo dice cada 15 s).

**Probada en QEMU** (2026-11-22, `ONLY=L1 RUNS=0`, `tanda5` en `70cd28d`; no es la tanda): **pasa
entera**, por primera vez. L1.1: la pantalla de entrada enseña a `helix` y a `ana` con su nombre, y no
la cuenta del sistema; L1.2: con la contraseña mal, «wrong in 2540 ms», ningún proceso de ana y
ninguna sesión; L1.3: su sesión y su escritorio, `serve.py` y `helix-kiosk` son 1001 y ninguno de
`helix`, y sus ajustes en `/home/ana/.config/helix-desktop/setup.local.json`, suyos; L1.4: bloqueado,
la contraseña de `helix` rechazada y la suya lo desbloquea; L1.5: su sesión acabó, ningún proceso
suyo, la pantalla de entrada otra vez, entra `helix`, su `serve.py` es suyo, y `helix` no puede leer
`/home/ana`. En 7 minutos.

## U2 · Contraseñas y cuentas nuevas

Las cuentas de U1 están en el disco sellado, que no se escribe. Un sistema de verdad deja cambiar
la contraseña y hacer cuentas nuevas.

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **Lo que cambia, en el volumen de datos.** Las cuentas nuevas y las contraseñas cambiadas van a
  `/home/.helix/passwd`, `group` y `shadow`, del usuario 0 y con permisos 0600 (`shadow`) o 0644. El
  hilo de U1 lee las del disco sellado y luego estas: una contraseña de aquí manda sobre la del disco
  sellado. Los números de las cuentas nuevas no repiten ninguno.
- **Cambiar la propia contraseña**: escribiendo en `/dev/helix/passwd` la actual y la nueva. Si la
  actual no cuadra, `EACCES` a los 2 s y nada cambia. Nadie cambia la de otra persona.
- **Una cuenta nueva** es una propuesta, `account <nombre>`, con su nombre completo. Al aprobarla, la
  persona escribe en su consola (Ctrl+Alt+H) la contraseña de la cuenta nueva: ningún programa la ve.
  El núcleo hace la cuenta, su grupo y su casa (suya, 0700) en el volumen de datos.
- **En el escritorio**: *Ajustes › Personas* cambia la contraseña y propone cuentas nuevas.
- Fuera de U2: borrar cuentas y cambiar su nombre.

**Prueba** (`kernel/u2.sh`, dos arranques, QMP como la persona):

| # | Criterio |
|---|---|
| U2.1 | **La contraseña.** ana cambia la suya: la vieja ya no entra y la nueva sí, también en el segundo arranque |
| U2.2 | **Mal, nada.** Con la actual mal, `EACCES`, y la de antes sigue valiendo |
| U2.3 | **Una cuenta nueva.** `account luis`, aprobada con su contraseña escrita en la consola de la persona: luis aparece en la pantalla de entrada, entra, y su casa es suya y 0700 |
| U2.4 | **Sin la persona, nada.** Una propuesta rechazada no hace ninguna cuenta, y ningún fichero de `/home/.helix` cambia |

**Diseño detallado** (2026-11-14, antes de construirlo):
- **Los ficheros** (lo que también escribe el instalador de I1 para la primera persona). En el
  volumen de datos, en `/home/.helix` (carpeta del usuario 0, 0700, como la de A1 y R1):
  - `passwd`, 0644, una línea por cuenta como las de `/etc/passwd`:
    `luis:x:1002:1002:Luis García:/home/luis:/bin/sh`;
  - `group`, 0644: `luis:x:1002:`;
  - `shadow`, 0600, como `/etc/shadow`, con la contraseña en el formato de U1
    (`$helix-pbkdf2-sha256$100000$<sal, 16 bytes en hexadecimal>$<clave, 32 bytes en
    hexadecimal>`, con una sal nueva de `rdrand` cada vez): `luis:$helix-pbkdf2-sha256$...:::::::`.
    Una línea por nombre: al cambiar una contraseña se reescribe el fichero entero;
  - la casa, `/home/<nombre>`, del uid y el gid de la cuenta, 0700. Los tres ficheros y la carpeta,
    del usuario 0.
- **Cómo se juntan** (`helix-kernel/src/accounts_text.rs`, sin nada del núcleo, para poder probarlo
  en el anfitrión): primero las líneas del disco sellado, luego las del volumen de datos.
  - En `passwd` y `group`, una línea de datos cuyo nombre o cuyo número ya está se ignora: las
    cuentas del disco sellado no se pueden tapar ni cambiar de número;
  - en `shadow`, la línea de datos de un nombre manda sobre la del disco sellado;
  - el número de una cuenta nueva es uno más que el mayor uid o gid, de 1000 a 59999, de los cuatro
    ficheros (el gid es el mismo). Como no se borran cuentas, no se repite ninguno.
- **Lo que ven los programas.** El núcleo lleva en memoria las líneas de datos (las lee su hilo, el
  de U2, al empezar y después de cada cambio). Mientras haya alguna, abrir `/etc/passwd` o
  `/etc/group` da lo juntado (de la personalidad, como `/etc/resolv.conf` en R1; 0644 y del usuario
  0), y la pantalla de entrada, `ls -l` o `id` ven las cuentas nuevas. `/etc/shadow` no cambia: no
  lo lee nadie.
- **Entrar** (U1) mira lo juntado: el hilo de `login.rs` lee los seis ficheros.
- **`/dev/helix/passwd`**, de todos, solo se escribe: «actual\nnueva\n» en un solo `write` (512 bytes
  como mucho). La cuenta es la del uid real del proceso: nadie cambia la de otro. El hilo del núcleo
  (`accounts.rs`) comprueba la actual como `login.rs`, y el proceso espera sin ocupar el procesador:
  - mal: `EACCES` a los 2 s, y nada cambia;
  - la nueva, de 4 a 128 bytes: si no, `EINVAL`;
  - sin volumen de datos: `EROFS`;
  - bien: reescribe `/home/.helix/shadow` con la línea de esa cuenta nueva, hace un *commit*
    (`SYNC`) y da los bytes escritos.
- **La propuesta `account`**: la primera línea, `account <nombre> <nombre completo…>`; la segunda,
  por qué (P1). El nombre: de 1 a 31 letras de `a` a `z`, cifras, `-` o `_`, empezando por una letra;
  el nombre completo, de 1 a 64 caracteres, sin `:`, `,` ni saltos de línea. Si no, `EINVAL`. Si el
  nombre ya es de una cuenta (lo que el núcleo tiene en memoria), `EEXIST`.
- **En la consola de la persona**, al pulsar A en una propuesta `account`, la consola no la aprueba
  aún: pide la contraseña de la cuenta nueva, dos veces, sin enseñarla (ni por el puerto serie), con
  el teclado de EE. UU. (Mayús, letras, cifras y signos), Retroceso, Intro para seguir y Esc para
  volver a la propuesta sin aprobarla. Si las dos no son iguales o es de menos de 4, lo dice y la
  pide otra vez. Con las dos iguales, la propuesta queda aprobada y el hilo de U2 hace la cuenta:
  las tres líneas, la casa (`MKDIR`, `CHOWN`, `CHMOD`) y un *commit*. Si no puede (sin volumen de
  datos, el nombre ya está), la propuesta queda `failed: ...`. La contraseña solo vive en la memoria
  del núcleo hasta que el hilo la convierte en su clave, y entonces se borra.
- **Para eso**, `input.rs` le pasa a la consola de la persona también las teclas que se sueltan
  (por Mayús): `person::key_event`.
- **En el escritorio**, *Ajustes › Personas* (`ui/people.js`):
  - quién eres (tu cuenta y tu nombre) y las personas del equipo;
  - cambiar tu contraseña: la actual, la nueva y otra vez la nueva. `POST /people/password` en
    `serve.py`, que escribe en `/dev/helix/passwd` (como la persona de la sesión). «Hecho», «La
    contraseña actual no es esa» (`EACCES`), «Tiene que tener 4 caracteres o más» (`EINVAL`);
  - proponer una persona nueva: su nombre de cuenta, su nombre completo y por qué.
    `POST /people/propose` escribe la propuesta en `/dev/helix/proposals` y explica que la persona
    la aprueba con Ctrl+Alt+H, donde escribe su contraseña;
  - sin Hélix, la página lo dice y no deja nada.
- **La prueba** (`kernel/u2.sh`, `u2.py`, `tests_u2.rs`): dos arranques del sistema de B1 con el
  mismo volumen de datos (con `/home/ana`), y `u2.boot`:
  - arranque 1: `ana` cambia su contraseña de `puerta-ana` a `nueva-ana` (U2.1) y la cambia mal
    (U2.2), con `linux-check entra` y `/dev/helix/passwd`; entrar con cada una, por
    `/dev/helix/login`. Una propuesta `account eva Eva` rechazada en la consola (R): ninguna cuenta,
    y los SHA-256 de los ficheros de `/home/.helix`, los mismos (U2.4). `account luis Luis García`,
    aprobada (A, `puerta-luis` dos veces): `/etc/passwd` lo dice, la pantalla de entrada también
    (`greeter: people ...`), `luis` entra por ella (QMP) y su sesión es suya; `ls -ld /home/luis`,
    `drwx------` de `luis` (U2.3);
  - arranque 2: `nueva-ana` entra y `puerta-ana` no (U2.1); `luis` sigue y entra.

**Construida en su rama, sin probar todavía en QEMU** (2026-11-14):
- En el núcleo: `accounts_text.rs` (juntar las cuentas, sin nada del núcleo), `accounts.rs` (su
  hilo, `/dev/helix/passwd`, hacer la cuenta y la contraseña en la consola de la persona), y en
  `login.rs` (entra con lo juntado), `person.rs` (el tipo `account`, `key_event`, `settle`),
  `linux.rs` (`/dev/helix/passwd`) y `procfs.rs` (`/etc/passwd` y `/etc/group` juntados).
  `linux-check clave`.
- En `ui/`: `people.js` (*Ajustes › Personas*) y sus tres llamadas en `serve_session.py`.
- La prueba: `tests_u2.rs`, `kernel/u2.sh` y `u2.py`, sin correr. En el anfitrión,
  `kernel/accounts-test.rs` (`rustc --test`): 6 de 6, las cuentas de datos no tapan las selladas,
  la contraseña de datos manda, los números no se repiten, los nombres, las líneas de `shadow` y
  los formatos de U1.
- Sin probar: todo lo del núcleo, también que el *commit* de `/home/.helix` vuelva en el segundo
  arranque, y *Ajustes › Personas* en un navegador (solo compila y carga).

**Probada en QEMU** (2026-11-14, `ONLY=U2 RUNS=0`, `tanda4` en `4bf813b`; no es la tanda): pasa
entera, en los dos arranques. U2.1: ana cambia la suya, entra la nueva y no la vieja; U2.2: con la
actual mal, `EACCES` a los 2784 ms y la vieja sigue entrando; U2.3: `account luis` aprobada con su
contraseña, uid 1002, su casa suya y 0700, sale en la pantalla de entrada y entra; U2.4: `account
eva` rechazada y nada cambia en `/home/.helix`. En el segundo arranque, ana entra con la nueva y no
con la vieja, y luis entra. Antes, en la prueba: el segundo arranque lee `ls` dentro de la línea de
`linux-check`.

## R2 · El escritorio con la red

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **`serve.py`, `GET /network`**: si hay tarjeta, su nombre y su MAC, si hay cable, si está
  encendida, la dirección con su prefijo, el router y el DNS. Lo lee como cualquier programa, de lo
  que dio R1: `/sys/class/net`, los `ioctl` de las interfaces, `/proc/net/route` y
  `/etc/resolv.conf`.
- **`POST /network`** con `{on}` escribe la propuesta `network on` u `off` en
  `/dev/helix/proposals`. Donde ese fichero no existe (el prototipo en Windows, Hélix Live), dice
  que no se puede.
- **El indicador de la bandeja** sigue el estado: sin tarjeta, sin cable, apagada, esperando
  dirección y conectada. **El panel «Red»** lo enseña, con el botón para encenderla o apagarla, y
  explica que la persona lo aprueba con Ctrl+Alt+H.

**Prueba**:

| # | Criterio |
|---|---|
| R2.1 | **Los cinco estados**, en Playwright contra `serve.py` con una raíz de red de prueba: el icono y el panel de cada uno |
| R2.2 | **Lo mismo que `ip`.** En Hélix, con el cable y sin él, `GET /network` dice lo mismo que `linux-check red` |
| R2.3 | **El botón.** Hace la propuesta; aprobada en la consola de la persona, el indicador pasa a «conectada» |

**Diseño detallado** (2026-11-14, antes de construirlo):
- **Dónde va.** Lo de la red va en un fichero nuevo, `ui/serve_network.py`, de la biblioteca estándar
  de Python, como `serve.py`, que lo importa y le pasa sus rutas. Así `serve.py` cambia poco y las
  otras piezas que lo tocan a la vez (L1, F1, T1) no chocan. Como `serve.py`, no ejecuta ningún
  programa: lee ficheros, hace dos `ioctl` y escribe una propuesta.
- **Lo que lee**, de lo que dio R1, como cualquier programa:
  - la tarjeta: la primera interfaz de `/sys/class/net` que no es la de bucle (su `type` no es 772).
    Si no hay ninguna, el estado es «sin tarjeta»;
  - de ella, su nombre y su MAC (`address`), si está encendida (el bit `IFF_UP`, 0x1, de `flags`) y
    el cable (`carrier`: 1 con cable y 0 sin él). De una interfaz apagada Linux da `EINVAL` al leer
    `carrier`, y entonces el cable no se sabe;
  - la dirección y la máscara, con `SIOCGIFADDR` (0x8915) y `SIOCGIFNETMASK` (0x891b) por
    `fcntl.ioctl` sobre un socket `AF_INET` de datagramas. `EADDRNOTAVAIL` es «sin dirección». El
    prefijo es la cuenta de unos de la máscara;
  - el router: la línea de `/proc/net/route` de esa interfaz con destino `00000000`. Su `Gateway`
    está en hexadecimal, con los bytes al revés (los del núcleo, en x86);
  - el DNS: las líneas `nameserver` de `/etc/resolv.conf`;
  - si hay una propuesta `network on` u `off` pendiente, leyendo `/dev/helix/proposals`.
- **Los cinco estados**, en este orden: `none` (sin tarjeta), `off` (apagada), `unplugged` (encendida
  y sin cable), `waiting` (con cable y sin dirección) y `connected` (con dirección). Apagada gana a
  «sin cable», porque apagada no se sabe el cable.
- **`GET /network`** da `state`, `name`, `mac`, `on`, `cable` (verdadero, falso o nulo si no se
  sabe), `address`, `prefix`, `router`, `dns` (una lista), `pending` (`on`, `off` o nulo) y
  `can_propose` (si hay `/dev/helix/proposals`).
- **`POST /network {"on": true}`** (o `false`) escribe, de una vez, `network on\nfrom the desktop\n`
  (u `off`) en `/dev/helix/proposals`, y lee del mismo descriptor lo que el núcleo guardó (P1), para
  decir su número. Si ya hay una pendiente igual, no hace otra y dice cuál. Sin el fichero, 501. Pasa
  por `locked_out`, como todo lo demás.
- **Para probarlo en el anfitrión**, `serve.py --net-root DIR`: lee `DIR/sys/class/net`,
  `DIR/proc/net/route`, `DIR/etc/resolv.conf` y `DIR/dev/helix/proposals`, que ahí es un fichero
  normal donde `POST` añade la propuesta como la contaría el núcleo. Un árbol de prueba no contesta
  `ioctl`: lo que darían va en `DIR/ioctl/<interfaz>`, una línea `addr 10.0.2.15` y otra
  `mask 255.255.255.0`. Sin `--net-root`, la raíz de verdad y los `ioctl` de verdad.
- **La bandeja** (`ui/network.js`, nuevo): pide `/network` cada 5 s, y en el acto tras el botón. El
  icono de `tray-net` cambia con el estado: cinco iconos nuevos en `ui/icons.js`, del mismo trazo
  (`lanNone`, `lanOff`, `lanUnplugged`, `lanWait` y `lan`), con su texto en `title` y `aria-label`:
  «Red: sin tarjeta», «Red apagada», «Red: sin cable», «Red: esperando dirección» y «Red: conectada
  (10.0.2.15)». Sin servidor (el prototipo en un navegador), el de apagada. Pulsarlo abre *Ajustes ›
  Red*.
- **El panel «Red»**, una página nueva de *Ajustes*:
  - el estado en una frase, y una lista: la tarjeta y su MAC, la dirección con su prefijo, el router
    y el DNS (lo que no hay, «—»);
  - el botón «Encender la red» o «Apagar la red», que hace la propuesta, y la nota: «Lo apruebas tú
    en la consola de la persona: pulsa Ctrl+Alt+H y luego A. Ningún programa puede aprobarlo por
    ti.»;
  - con una propuesta pendiente, el botón espera y lo dice. Donde no se puede proponer (sin
    `/dev/helix/proposals`), lo dice.
- Fuera de R2: wifi, elegir entre varias tarjetas, direcciones fijas y los avisos de netlink (se
  pregunta cada 5 s).

**Cómo se prueba, en detalle**:
- R2.1, en el anfitrión: `ui/test/settings_test.py` (Playwright con Edge sin pantalla, como
  `desktop_test.py`) arranca `serve.py` con `--net-root` sobre un árbol que cambia entre los cinco
  estados. En cada uno mira el icono (su `aria-label` y qué dibujo es) y el panel (sus filas y su
  botón). Y el botón: añade la propuesta al `proposals` de prueba, y el panel pasa a «esperando tu
  aprobación».
- R2.2 y R2.3, en Hélix: `kernel/r2.sh`, como `r1.sh` (la red de usuario de QEMU, `virtio-net`, el
  teclado virtio y QMP), con el fichero de arranque `settings.boot` (`r2`) y `tests_settings.rs`. El
  núcleo arranca el sistema y `serve.py` como un programa más, sin quiosco, y
  `kernel/settings-check.py` (Python, en Hélix) hace las peticiones:
  - R2.2: con la red encendida, con el cable y sin él (QMP `set_link`), `GET /network` y
    `linux-check red` en la misma máquina: la MAC, encendida, el cable, la dirección y su prefijo,
    el router y el DNS, iguales;
  - R2.3: antes, la red apagada (`off`); `POST /network {"on": true}` hace la propuesta; la persona
    la aprueba por QMP (Ctrl+Alt+H, A y Esc), y `GET /network` llega a `connected` en 60 s. Que el
    icono siga a `GET /network` es lo de R2.1.

**Construida en su rama, sin probar todavía en QEMU** (2026-11-14):
- Lo que hay:
  - `ui/serve_network.py`, con `GET` y `POST /network` enganchados en `serve.py` (una tabla de
    rutas, `ROUTES_GET` y `ROUTES_POST`, que pasan por `locked_out` como todo);
  - `ui/network.js`, la bandeja y el panel *Ajustes › Red*, y los cinco iconos en `ui/icons.js`;
  - las pruebas del anfitrión: `ui/test/settings_test.py` (Playwright) y
    `ui/test/serve_system_test.py` (las de Python, con árboles de prueba en `ui/test/fixtures.py`);
  - la prueba de Hélix, escrita para el final y sin correr: `kernel/r2.sh`, `kernel/r2.py`,
    `tests_settings.rs` (`settings.boot` con `r2`) y `kernel/settings-check.py`.
- En el anfitrión pasó R2.1: en Edge sin pantalla, los cinco estados, cada uno con su texto y su
  icono en la bandeja, y su frase y sus filas en el panel; y el botón, que dejó en el
  `proposals` de prueba `proposal 1 network on pending` y puso el panel a «Esperando tu
  aprobación». Las pruebas de Python de `serve_network.py` (los estados, la ruta, el prefijo y las
  propuestas) pasaron en Windows y en un contenedor de Ubuntu. `r2.py compare` se probó con un
  registro hecho a mano, igual y distinto.
- Cambiado al construirla: R2.3 espera `connected` hasta 90 s, no 60, como espera R1 a DHCP.
- Falta: R2.2 y R2.3 en Hélix, al juntar las ramas. Necesitan en el disco `settings-check.py` en
  `/usr/share/helix`, y los ficheros nuevos de `ui/` en el árbol de N13 (`n13-tree.sh` copia una
  lista fija). Y, con L1, que `serve.py` corra como la persona: entonces depende de que su proceso
  pueda abrir `/dev/helix/proposals` (es 0666) y de lo que dé `SIOCGIFADDR` a un usuario que no es
  0, que R1 probó solo como `helix`.

**Probada en QEMU** (`ONLY=R2 RUNS=0`; no es la tanda): pasa entera desde la cadena del 2026-11-14
con `096cb58`, otra vez en la de regresión del 2026-11-21 y en la pasada final (`426cacc`). R2.2:
`GET /network` dice lo mismo que `linux-check red`, con el cable y sin él (sacado y metido por QMP);
R2.3: la red apagada antes, la propuesta desde el escritorio, aprobada en la consola, y `GET /network`
dice conectada. Lo que hubo que cambiar antes: `settings-check.py` se arranca por la ruta entera de
`python3.12` (el `sh` del núcleo no tiene `/usr/bin` en su `PATH`), y `stat` encuentra los ficheros
propios de Hélix en `/dev/helix` (`proposals` daba `ENOENT`).

## S2 · Los ajustes del sistema, de verdad

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **Sonido.** El volumen y el silencio del servidor de D4 (`helix-sound`), con su indicador en la
  bandeja y un sonido de prueba. El volumen se aplica en el servidor, a las muestras.
- **Fecha y hora.** El reloj de la barra sale de la hora de la máquina (la del firmware, N13) y de la
  zona horaria de la persona, con los ficheros de zonas de Ubuntu (`tzdata`) en el disco sellado.
  Ponerla en hora por la red (SNTP, RFC 4330) es opcional, y solo con la red encendida: la persona lo
  aprueba una vez (propuesta `clock sync on`), y entonces el núcleo acepta la hora de ese programa
  del disco sellado, y de ningún otro.
- **Energía.** Apagar y reiniciar desde Inicio, por E1. Cerrar sesión y bloquear, por L1.
- **«Acerca de» y el Monitor**, de verdad: la versión de Hélix (el commit del que se hizo), la CPU,
  la memoria, los volúmenes con su espacio libre, el tiempo encendido, y los procesos de `/proc`.

**Prueba**:

| # | Criterio |
|---|---|
| S2.1 | **El volumen.** Un WAV por `helix-play` con el volumen a la mitad sale con cada muestra a la mitad; en silencio, a cero |
| S2.2 | **La hora.** El reloj de la barra dice lo mismo que `date` con la zona de la persona |
| S2.3 | **Apagar y reiniciar**, desde el escritorio: QEMU acaba por ACPI, o vuelve a arrancar |
| S2.4 | **«Acerca de»** dice la misma CPU, memoria y discos que `/proc` |

**Diseño detallado** (2026-11-14, antes de construirlo):

*Dónde va.* Lo nuevo de `serve.py` va en `ui/serve_system.py` (sonido, hora, energía, «Acerca de» y
procesos), y lo de la página en ficheros nuevos de `ui/` (`sound.js`, `datetime.js`, `power.js`,
`system.js`). `serve.py`, `shell.js`, `apps.js` e `index.html` solo cambian para engancharlos. Nada
de eso ejecuta programas: habla por sockets y lee ficheros.

**Sonido.**
- **El control, en el servidor de D4.** El mismo socket, `/tmp/helix/sound.sock`. Un cliente que
  empieza con `HVOL` en vez de `HSND` no toca: pregunta o cambia el volumen, y el servidor contesta y
  lo despide.

  ```text
  cliente → servidor  "HVOL", orden (u32: 0 preguntar, 1 cambiar), volumen (u16, 0 a 100),
                      silencio (u16, 0 o 1), 0 (u32): 16 bytes
  servidor → cliente  0 o -EINVAL (i32), volumen (u16), silencio (u16): 8 bytes
  ```
- **La cuenta.** El volumen es lineal, en amplitud: a 50, la mitad. Al mezclar cada periodo, cada
  muestra de la suma es `trunc(suma × volumen / 100)`, en enteros de 64 bits, y luego se satura a 16
  bits como ya hacía D4; en silencio, 0. El redondeo es hacia cero, el de la división entera: a 50,
  una muestra par sale exactamente a la mitad, y una impar, a la mitad sin decimales (7 → 3, −7 →
  −3). Un cambio se oye en el periodo siguiente que se mezcla, detrás de lo que ya está en el búfer
  (cuatro periodos, unos 85 ms).
- **Dónde se recuerda.** El servidor empieza a 100 y sin silencio: así D4 y H1, que comparan las
  muestras una a una, no cambian. Como termina tras 30 s sin clientes y vuelve a arrancar bajo
  demanda, guarda lo que tiene en `/tmp/helix/sound.state` y lo lee al arrancar. Los servicios son
  del usuario `helix` y no pueden escribir en `/home/.helix`, así que entre arranques el volumen es de
  la persona, como en GNOME: `serve.py` lo guarda en su carpeta de estado (`sound.local.json`, en su
  casa con L1) y se lo pone al servidor cuando arranca la sesión.
- **`helix-volume`**, un programa nuevo de `helix-sound`: `helix-volume` dice `volume 50 muted no`;
  `helix-volume 50` lo cambia; `helix-volume mute` y `unmute`.
- **`/sound` en `serve.py`**: `GET` da `available`, `volume` y `muted`; `POST {volume, muted}` los
  cambia; `POST /sound/test` toca un sonido de prueba que hace el propio `serve.py` (0,4 s a 440 Hz y
  0,4 s a 660 Hz, a 48000 Hz y 16 bits, con 10 ms de subida y de bajada), como un cliente más, en un
  hilo. Sin servidor de sonido, `available` es falso y el `POST`, 503.
- **La bandeja**: el icono de `tray-vol` sigue al volumen (`volume`, `volumeLow`, `volumeMute`). Al
  pulsarlo, un panel con la barra del volumen (0 a 100), el botón de silencio y «Probar sonido». Sin
  sonido, el panel lo dice y la barra no se mueve.

**Fecha y hora.**
- **La hora de la máquina** es `CLOCK_REALTIME`, la del firmware que dio N13, que se toma como UTC
  (como hace Linux, y como da el reloj de QEMU). Un PC con el reloj en hora local se verá con la
  diferencia, y se dice.
- **La zona de la persona**: un nombre de zona (`Europe/Madrid`) de la lista del asistente
  (`ui/setup-lists.json`), guardado en su casa, en `~/.config/helix/timezone`, una línea. Es lo que
  lee la sesión: L1 pone `TZ` con ese nombre a los programas de la sesión (la terminal, el quiosco),
  y sin el fichero, UTC. `serve.py` también la pone en su propio `TZ`.
- **Los ficheros de zonas** son los de `tzdata` de Ubuntu, que ya van en el disco sellado con el árbol
  de N13 (`kernel/n13-debs.txt`). `kernel/s2-debs.txt` lo dice con su SHA-256, por si un disco
  se hace sin ese árbol.
- **`GET /time`** da la zona, su nombre en español, el desfase de ahora en segundos y su abreviatura
  (`CET`), cuándo cambia el desfase la próxima vez (el horario de verano), y el estado de la puesta
  en hora. El desfase lo calcula `zoneinfo` de Python con los ficheros de `/usr/share/zoneinfo`, los
  mismos que lee `date`. `POST /time {"zone"}` la cambia (solo de la lista, y si su fichero está).
- **El reloj de la barra**, el del escritorio y el panel enseñan `Date.now()` más ese desfase, en UTC
  (`timeZone: "UTC"`): lo mismo que `date`, sin depender de la zona del quiosco ni de las tablas de
  ICU. Vuelve a pedir `/time` cada minuto y justo después de cada cambio de desfase. Donde Python no
  tiene los ficheros de zonas (el prototipo en Windows), el desfase va nulo y la página usa la zona
  con `Intl`.
- **El panel «Fecha y hora»**, una página nueva de *Ajustes*: la hora y la fecha, la zona (para
  elegirla), de dónde sale la hora, y la puesta en hora por la red.
- **La puesta en hora por la red (SNTP, RFC 4330)**:
  - `helix-time` (`kernel/helix-time`, nuevo; Rust con la biblioteca estándar, para la personalidad
    Linux y en el disco sellado) es el cliente: un paquete de 48 bytes por UDP al puerto 123
    (versión 4, modo 3), con su hora de salida como «transmit». Acepta la respuesta solo si viene del
    servidor al que preguntó, en modo 4, con estrato de 1 a 15, sin aviso de no sincronizado (LI
    distinto de 3), con su «originate» igual a lo que mandó y su «transmit» distinto de cero. El
    desfase es ((T2 − T1) + (T3 − T4)) / 2 y el retardo (T4 − T1) − (T3 − T2), y las horas de NTP de
    después de 2036 se leen con su era (RFC 4330, sección 3). Entonces llama a `clock_settime`;
  - el servidor es el de `/etc/helix/time` (una línea `server NOMBRE`) o `pool.ntp.org`;
  - solo pregunta si la persona lo aprobó (`/proc/helix/system` dice `clock_sync on`) y la red está
    encendida y con dirección (`/proc/helix/net`). Si no, no manda nada;
  - es un servicio de `helix-launch` bajo demanda, en `/tmp/helix/time.sock`
    (`/etc/helix/services.d/hora`). `serve.py` se conecta al arrancar la sesión, al aprobarse y cada
    hora, solo si está aprobado; `helix-time` se pone en hora, contesta una línea y sigue, en hora
    cada hora mientras pueda; si deja de estar aprobado, termina. A mano: `helix-time once
    [SERVIDOR]` y `helix-time status`.
- **En el núcleo** (`helix-kernel/src/clock.rs`, nuevo):
  - `clock_settime(CLOCK_REALTIME)` y `settimeofday` solo los acepta del programa
    `/usr/bin/helix-time` del disco sellado (la ruta del programa del proceso, con el sello), y solo
    con la puesta en hora aprobada. A cualquier otro, `EPERM`, como Linux sin `CAP_SYS_TIME`; otros
    relojes, `EINVAL`;
  - mover la hora es mover la base de `CLOCK_REALTIME` (la de N13): `CLOCK_MONOTONIC` no cambia. El
    puerto serie lo dice: `HELIX-CLOCK: set by helix-time (process N): moved +X ms`;
  - la propuesta `clock sync on` (o `off`) es un tipo nuevo de P1, `clock`, en `person.rs` con lo
    mínimo; lo demás, en `clock.rs`. Aprobada, se recuerda en el volumen de datos, en
    `/home/.helix/clock`, del usuario 0 y 0600, como la red de R1, y un hilo del núcleo lo lee al
    arrancar el sistema;
  - `/proc/helix/system` dice `clock_sync on|off` y, tras un cambio, `clock_set` con cuándo (ms desde
    el arranque) y cuánto se movió. Ningún fichero nuevo en `/proc/helix` (SYS.5 cuenta 8);
  - lo que espera a una hora de `CLOCK_REALTIME` ya calculada (un `timerfd` absoluto, un `futex`) no
    se recalcula al moverla, como sí hace Linux. Queda dicho.
- `POST /time {"sync": true}` (o `false`) escribe la propuesta. El panel explica que se aprueba con
  Ctrl+Alt+H, y que solo pregunta a ese servidor de fuera con la red encendida.

**Energía.**
- `POST /power {"action": "poweroff"}` (o `reboot`) va por E1: `serve.py` se conecta al socket de
  `helix-launch`, `/tmp/helix/launch.sock`, escribe `poweroff` o `reboot` como `helix-launchctl`, y
  lee su línea `ok:`. `helix-launch` para los servicios y apaga o reinicia. En Hélix Live sigue
  `--power-dir`, y en un navegador sin ninguno de los dos, 501.
- El menú de Inicio (`ui/power.js`) tiene Reiniciar y Apagar, cada uno con su diálogo de
  confirmación. Sus entradas están en una lista (`powerItems`) a la que L1 añade «Cerrar sesión» y
  «Bloquear».

**«Acerca de» y el Monitor.**
- En el núcleo propio (si hay `/proc/helix/system`), `/system` dice:
  - el sistema, «Hélix», y la versión: el commit del que se hizo el disco, de `/etc/helix/version`
    (una línea que escribe `kernel/run.sh`; si no está, «sin versión»), y el núcleo, de
    `/proc/helix/system`;
  - la CPU, de `/proc/cpuinfo`: el núcleo no lo tenía, y ahora lo da (`procfs.rs` llama a un
    `cpuinfo.rs` nuevo): `processor`, `vendor_id`, `cpu family`, `model`, `model name` (la marca de
    CPUID, hojas 0x80000002 a 0x80000004), `stepping` y `flags` (de las hojas 1 y 7), como proc(5);
  - la memoria (`MemTotal` y `MemAvailable` de `/proc/meminfo`) y el tiempo encendido
    (`/proc/uptime`);
  - los volúmenes: el sistema (`/`) y, si hay volumen de datos, `/home`, con `os.statvfs`. Hoy
    `statfs` contesta lo mismo de todo (1 GiB, la mitad libre, N13). Ahora contesta lo de verdad del
    volumen de la ruta: los bloques y los libres que da `fs` (su `DISK`, bloques de 4 KiB). Un hilo
    del núcleo (`space.rs`, nuevo, arrancado con el sistema) se lo pregunta a cada volumen cada 2 s.
    Hasta la primera respuesta, y en los arranques de prueba, como antes. `/proc/helix/disk` dice lo
    mismo, con líneas `volume system blocks N free M` (y `data`).
- El Monitor, de `/proc/<pid>`: el nombre (`comm`), el usuario (el `Uid` de `status`, por
  `/etc/passwd`), el estado y la memoria (`rss` de `stat`), con una columna nueva, «Estado». La CPU de
  cada proceso sale a 0 % en el núcleo propio, que aún no cuenta su tiempo; se dice.
- Para el anfitrión, `serve.py --proc-root DIR` lee un `/proc` (y `/etc/helix/version`) de prueba.

**Cómo se prueba, en detalle**:
- En el anfitrión:
  - S2.1: pruebas de Rust de la cuenta del volumen (`helix-sound`, `volume.rs`): a 50, cada valor
    de −32768 a 32767 sale `trunc(s/2)`; a 100, igual; a 0 y en silencio, 0; y la saturación con dos
    clientes. Y la del cliente SNTP (`helix-time`): un paquete y su respuesta, la era, y lo que se
    rechaza. Se compilan para musl y corren en un contenedor de Ubuntu;
  - pruebas de Python (`ui/test/serve_system_test.py`) de lo que leen `serve_network.py` y
    `serve_system.py` con árboles de prueba, y del protocolo `HVOL` contra un servidor de prueba (en
    el contenedor: Windows no tiene `AF_UNIX` en Python);
  - Playwright (`ui/test/settings_test.py`): la barra de volumen y el silencio con un `/sound` de
    prueba; el reloj de la barra con una zona de prueba (un TZif escrito por la prueba, `--zoneinfo`)
    igual a UTC más su desfase; el diálogo de apagar; «Acerca de» y el Monitor con un `/proc` de
    prueba.
- En Hélix, `kernel/s2.sh` (con `s2.py`, `tests_settings.rs` y `settings-check.py`):
  - S2.1: como `d4.sh`, `virtio-sound` a un WAV: `helix-volume 50`, `helix-play` de la señal de D4,
    `helix-volume mute` y otra vez: en el WAV, la señal con cada muestra a `trunc(s/2)`, y luego
    ceros;
  - S2.2: con la zona de la persona en `Europe/Madrid`, `GET /time` (de lo que se pinta el reloj
    de la barra) y `TZ=Europe/Madrid date +%H:%M` dicen la misma hora. Que la barra pinte
    exactamente lo de `GET /time` es lo de Playwright;
  - S2.3: dos arranques, como `e1.sh`: `POST /power` con `poweroff`, y QEMU acaba con
    `guest-shutdown`; con `reboot`, con `guest-reset`;
  - S2.4: `GET /system` y `/proc/cpuinfo`, `/proc/meminfo` y `/proc/helix/disk`: el mismo nombre
    de CPU, la misma memoria total y los mismos bloques de cada volumen.

*Fuera de S2*: el brillo de la pantalla, dormir, el volumen de cada programa por separado, grabar,
otros servidores de hora a la vez (NTP completo, con su disciplina del reloj), y mover el reloj del
firmware (RTC).

**Construida en su rama, sin probar todavía en QEMU** (2026-11-14):
- Lo que hay:
  - `ui/serve_system.py` (`/sound`, `/sound/test`, `/time`, `/power`, `/system` y `/processes`;
    `serve.py` ya no tiene `system_info` ni `processes`), y en la página `sound.js`, `datetime.js`,
    `power.js`, `system.js` y `system.css`, enganchados en `shell.js`, `apps.js` e `index.html`.
    *Ajustes* tiene tres páginas nuevas: «Red», «Sonido» y «Fecha y hora»;
  - `helix-sound`: `volume.rs` (la cuenta, el control `HVOL` y lo que guarda), el servidor que lo
    aplica, y `helix-volume`;
  - `kernel/helix-time`, un paquete nuevo del espacio de trabajo, y su servicio,
    `kernel/services.d/hora`;
  - en el núcleo: `clock.rs`, `cpuinfo.rs` y `space.rs`, nuevos; y en lo compartido, poco:
    `person.rs` (el tipo `clock`), `linux.rs` (`clock_settime`, `settimeofday`, `statfs` y la base
    de `CLOCK_REALTIME`), `procfs.rs` (`/proc/cpuinfo` y las líneas de `/proc/helix`), `system.rs`
    (arranca lo nuevo), `main.rs` y `tests.rs`;
  - la prueba de Hélix, escrita para el final y sin correr: `kernel/s2.sh`, `kernel/s2.py`,
    `tests_settings.rs` (`s2`, `s2-poweroff` y `s2-reboot`) y `kernel/settings-check.py`; y
    `kernel/s2-debs.txt`.
- Compila: el núcleo (sin avisos), `helix-user`, el cargador, y los programas de musl, con
  `helix-time`.
- En el anfitrión pasó:
  - las pruebas de Rust, compiladas para musl y corridas en un contenedor de Ubuntu: 6 de
    `helix-sound` (a 50, cada una de las 65536 muestras sale `trunc(s/2)`; a 100, igual; a 0 y en
    silencio, 0; la suma de dos que pasa de 16 bits; el control y lo que se guarda) y 6 de
    `helix-time` (las marcas de tiempo y la era de 2036, lo que se rechaza de una respuesta, las
    fórmulas, y un intercambio por UDP con un servidor hecho en la prueba);
  - las de Python, en el mismo contenedor: lo que lee `serve_system.py` de un `/proc` de prueba, el
    desfase y el próximo cambio de una zona de prueba, el desfase de cuatro zonas de `tzdata`
    igual al de `date`, `/power` y `/time` contra sockets de prueba, y el `helix-sound` y el
    `helix-volume` de verdad, sin tarjeta: preguntar, cambiar, silenciar, rechazar un 150, y
    recordarlo al volver a arrancar;
  - Playwright: la barra del volumen y el silencio (con `/sound` contestado por la prueba), y sin
    sonido; el reloj de la barra con una zona de prueba de +05:30, igual a UTC más el desfase; el
    diálogo de apagar, que con «Cancelar» no pide nada y al confirmar pide `poweroff`; «Acerca de» y
    el Monitor con un `/proc` de prueba;
  - y `s2.py` con WAV hechos a mano: bien, con una muestra cambiada y con ruido en el silencio.
- Cambiado al construirla:
  - el sistema arranca también el driver de la tarjeta de sonido (`sound::start`, en
    `system::start`, junto a la red): hasta ahora solo lo arrancaba la prueba de D4, y en un
    arranque normal `helix-sound` no tenía nada debajo. Lo vio la línea de H1;
  - `space.rs` pregunta el volumen del sistema una vez (sellado, su disco no cambia) y el de datos
    cada 10 s, no cada 2: `DISK` recorre todos los inodos, y en la máquina emulada no es gratis;
  - el próximo cambio de desfase se busca semana a semana, no día a día, por lo mismo.
- Falta, todo en Hélix, al juntar las ramas: S2.1 a S2.4. Necesitan en el disco `helix-time`,
  `helix-volume` y `settings-check.py`, `/etc/helix/version` y los ficheros nuevos de `ui/` en el
  árbol de N13. Lo que no se ha visto nunca correr: `clock_settime` de verdad, el arranque bajo
  demanda de `helix-sound` (D4 lo arrancaba a mano), y `serve.py` como la persona (L1): entonces
  tiene que poder conectarse a los sockets de `/tmp/helix`, que hace `helix-launch` como `helix`.
- Se queda dicho: los relojes que ya esperan una hora de `CLOCK_REALTIME` no se recalculan al
  moverla; la CPU de cada proceso sale a 0 % en el Monitor; el reloj de la pantalla de bloqueo
  (`session.js`, de L1) sigue con la zona del quiosco.

**Probada en QEMU** (`ONLY=S2 RUNS=0`, sus tres arranques; no es la tanda): pasa entera en la cadena
del 2026-11-14 (`b34b53a`) y en la pasada final (`426cacc`). S2.1: el WAV de QEMU tiene la señal a la
mitad (`trunc(s/2)`) entera desde la primera muestra, luego 144 768 muestras de silencio (al menos las
144 000 de la señal silenciada) y la señal entera a 100; S2.2: el reloj de la barra dice lo mismo que
`date` con la zona de la persona; S2.3: «Apagar» acaba QEMU por ACPI (`guest-shutdown`) y «Reiniciar»
lo reinicia (`guest-reset`); S2.4: «Acerca de» dice la misma CPU, memoria y volúmenes que `/proc`.
Lo que hubo que cambiar antes: arrancar `settings-check.py` por la ruta entera de `python3.12`, como
en R2. En la cadena de regresión del 2026-11-21, con los siete agentes de la quinta tanda compilando en el mismo PC, a la
tercera señal del WAV le faltaba un trozo: lo mismo que H1 (abajo), el sonido bajo carga.

## F1 · Archivos y Notas sobre los ficheros de verdad

Hoy *Archivos*, *Notas* y *Papelera* trabajan sobre un sistema de ficheros de prueba guardado en el
navegador (`ui/vfs.js`).

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **`serve.py`, `/files`**: listar, leer, escribir (de una vez, sin dejar ficheros a medias), hacer
  carpetas, renombrar, mover a la papelera y sacar de ella, sobre la casa de la persona de la
  sesión. Las rutas son relativas a la casa: `..` y los enlaces que salen de ella se rechazan. Como
  `serve.py` es la persona (L1), los permisos los pone el núcleo.
- **La papelera**, la de freedesktop.org: `~/.local/share/Trash`, con sus ficheros `.trashinfo`.
- **Las carpetas de siempre**: Escritorio, Documentos, Descargas, Imágenes, Música y Vídeos.
- *Archivos*, *Notas* y *Papelera* usan `/files`. El sistema de prueba solo queda para el prototipo
  servido sin Hélix. Abrir un fichero según su tipo: texto en *Notas*, imágenes en un visor nuevo, y
  lo demás dice que no hay programa para él.

**Prueba**:

| # | Criterio |
|---|---|
| F1.1 | **En el anfitrión**, Playwright contra `serve.py` con una casa de prueba: hacer, renombrar, llevar a la papelera, sacar y editar una nota, y los ficheros del disco son los que dice la pantalla |
| F1.2 | **En Hélix**, lo escrito en *Notas* lo lee `cat` en la terminal (T1), y sigue ahí en el arranque siguiente |
| F1.3 | **Cada uno lo suyo.** Lo de fuera de la casa, rechazado por `serve.py`; y la casa de otra persona, por el núcleo (`EACCES`) |

**Diseño detallado** (2026-11-14, antes de construirlo):
- **Dónde.** `ui/serve_files.py`, importado por `serve.py`, que solo le pasa las peticiones de `/files`
  (unas pocas líneas en `serve.py`). Se enciende con `--home DIR`: la sesión de L1 pasa su `HOME`.
  Sin `--home` todo sigue como hoy, con el sistema de prueba de `vfs.js`: el prototipo en Windows,
  Hélix Live y el arranque de N13, que mira la nota rápida en `vfs.local.json`.
- **Las rutas** van relativas a la casa, con `/`, en el JSON o en `?path=` (`""` es la casa).
  - Se rechaza (400, `bad path`) una ruta absoluta, con `..` o `.`, con partes vacías o con un byte 0.
  - Luego se resuelven los enlaces (`realpath`), y lo que acaba fuera de la casa se rechaza (403,
    `outside`). Lo que se lee o se escribe se resuelve entero. Lo que se renombra, se mueve o va a la
    papelera es la entrada misma: un enlace se mueve como enlace, y nunca se sigue fuera de la casa.
    Los ficheros se abren con `O_NOFOLLOW`.
  - Los permisos no los mira `serve.py`: es la persona (L1), y el núcleo dice que no con `EACCES`.
- **Los errores**, de `errno` a HTTP: `ENOENT` 404; `EACCES`, `EPERM` y `EROFS` 403; `EEXIST`,
  `ENOTEMPTY`, `EXDEV` y `EBUSY` 409; `ENOTDIR`, `EISDIR`, `EINVAL`, `ENAMETOOLONG` y `ELOOP` 400;
  `ENOSPC` y `EDQUOT` 507; `EFBIG` 413; lo demás, 500. El cuerpo lleva el nombre (`{"error":
  "EACCES"}`), y la página lo cuenta en español.
- **Las llamadas:**

  | Llamada | Qué hace |
  |---|---|
  | `GET /files/info` | Si hay ficheros de verdad: la casa, la persona y las carpetas de siempre, que hace si faltan |
  | `GET /files/list?path=` | Lo que hay en una carpeta: nombre, tipo (carpeta, fichero, enlace u otro), clase (texto, imagen u otra, por la extensión), tamaño, fecha de cambio, permisos y si está oculto (empieza por punto) |
  | `GET /files/read?path=` | El texto de un fichero (UTF-8 sin bytes 0, hasta 8 MiB) y su fecha de cambio en ns. Si no es texto, 415; si es más grande, 413 |
  | `GET /files/raw?path=` | Los bytes de una imagen (png, jpg, gif, webp y svg), si su extensión y su firma cuadran. Lo demás, 415 |
  | `POST /files/write` | `{path, text, mode, expect}`, de una vez: un fichero temporal en la misma carpeta (`O_EXCL`), `fsync`, `rename` encima y `fsync` de la carpeta. `mode`: `replace` (con `expect`, la fecha de cuando se leyó: si cambió, 409), `new` (si existe, 409) o `free` (si existe, «nombre (2).txt»). Al reemplazar, quedan los permisos del que había |
  | `POST /files/mkdir`, `rename`, `move`, `copy` | Nunca encima de algo que ya está (409), y una carpeta no va dentro de sí misma. Copiar a un nombre ocupado da uno libre, como el prototipo; los enlaces se copian como enlaces |
  | `POST /files/trash`, `GET /files/trash`, `POST /files/restore`, `delete` y `empty` | La papelera: llevar, listar, sacar, borrar una del todo y vaciarla |
  | `GET /files/folders?path=` | Las carpetas para Mover y Copiar: hasta tres niveles y 500 |
  | `GET /files/find?q=&content=1` | Buscar por nombre o en el texto: hasta 200, sin entrar en lo oculto ni en la papelera |

- **La papelera**, la de la especificación de freedesktop.org (Trash 1.0): `~/.local/share/Trash`
  (0700), con `files/` e `info/`.
  - Llevar algo: primero `info/N.trashinfo` con `O_EXCL`, que reserva el nombre N (si está,
    «N (2)»). Lleva `[Trash Info]`, `Path=` con la ruta absoluta escapada como en las URL (RFC
    2396), y `DeletionDate=` con la hora local, `AAAA-MM-DDThh:mm:ss`. Luego, `rename` a `files/N`.
  - Sacar: a su `Path`, rehaciendo sus carpetas si faltan, y con un nombre libre si el suyo está
    ocupado, como el prototipo. Un `Path` de fuera de la casa no se saca (403).
  - Vaciar y borrar del todo, sin seguir enlaces. Lo que está en `files/` sin su `.trashinfo`
    también se lista, sin origen.
  - Las carpetas de siempre no van a la papelera, como en el prototipo.
- **Las carpetas de siempre** (las *XDG user dirs*): si existe `~/.config/user-dirs.dirs`, sus
  nombres para el escritorio, los documentos, las descargas, las imágenes, la música y los vídeos
  (solo los de dentro de la casa). Si no, Escritorio, Documentos, Descargas, Imágenes, Música y
  Vídeos, y se escribe ese fichero con ellas, para que los programas de Linux usen las mismas.
- **Las imágenes** salen con su tipo, `X-Content-Type-Options: nosniff` y una CSP propia
  (`default-src 'none'; style-src 'unsafe-inline'; sandbox`): un SVG abierto como página no corre
  nada. La CSP de la página no cambia: `img-src 'self'` ya las deja ver.
- **La llave de la sesión.** Con `--home` o `--terminal` (T1), `/files` y `/pty` solo contestan a
  la página de la sesión. Por `127.0.0.1` llega cualquier programa de la máquina: los servicios son
  `helix` (U1), y otra persona podría leer los ficheros o abrir una terminal como la de la sesión.
  - `serve.py` hace una llave al arrancar (32 bytes al azar) y la escribe en `--key-file` (por
    defecto, `key.local.json` en su carpeta de estado), 0600. Nunca la escribe en su salida.
  - La página entra una vez por `/?key=LLAVE`. `serve.py` le da una cookie (`helix-key-PUERTO`,
    `HttpOnly`, `SameSite=Strict`) y la manda a `/`, sin la llave en la dirección.
  - Además, contra otras páginas del navegador: el `Host` tiene que ser `127.0.0.1` o `localhost`
    (contra el *DNS rebinding*), el `Origin`, si viene, el de la propia página, y lo que se manda,
    `application/json`, que una página de fuera no puede mandar sin preguntar antes (y `serve.py`
    no contesta a esa pregunta).
  - **Lo que pide a L1**: arrancar `serve.py` con `--home "$HOME" --terminal --key-file F`, esperar
    a «Hélix shell:», y abrir el quiosco con `HELIX_SHELL` igual a la `url` de ese fichero.
- **En la página.** `ui/files.js` pregunta `GET /files/info` al empezar. Si hay ficheros de verdad,
  *Archivos*, *Notas* y *Papelera* trabajan con `/files`, con el mismo aspecto: los sitios a la
  izquierda (ahora con «Carpeta personal», Escritorio y Vídeos), nueva carpeta, nueva nota,
  renombrar, mover, copiar, a la papelera, restaurar, vaciar, buscar, y «Ocultos» para ver lo que
  empieza por punto. Sin la llave, *Archivos* lo dice, en vez de enseñar el sistema de prueba.
  *Archivos* sigue pidiendo su permiso.
  - Abrir según la clase: el texto en *Notas*; las imágenes en el *Visor de imágenes*, nuevo
    (`ui/viewer.js`: la imagen ajustada a la ventana o a su tamaño, y la anterior y la siguiente de
    la carpeta); y lo demás dice «No hay ningún programa para abrir esto». Un fichero de clase
    «otra» se prueba como texto antes de decirlo.
  - *Notas* guarda de una vez. Si el fichero cambió en el disco desde que lo abrió (por ejemplo,
    con `vi` en la terminal), lo dice y pregunta antes de pisarlo. Una nota nueva toma un nombre
    libre.
  - El buscador de la barra busca también en los ficheros de verdad.
  - La nota rápida y el *Calendario* siguen en el sistema de prueba (el arranque de N13 mira la nota
    rápida ahí).
- Fuera de F1: arrastrar y soltar, seleccionar varios, miniaturas, abrir con otros programas (C1),
  las papeleras de otros discos (`$topdir/.Trash`) y `directorysizes`.

**Cómo se probará, en detalle**:
- `ui/test/serve_files_test.py` (`unittest`) prueba `serve_files.py` sobre una casa de prueba: las
  rutas que se rechazan, los enlaces que salen, escribir de una vez (y que nada quede a medias si
  falla), los conflictos, la papelera con sus `.trashinfo`, sacar a un nombre ocupado, vaciar, los
  errores, las carpetas de siempre y la llave. En Windows y en el Ubuntu 24.04 de un contenedor.
- F1.1 es `ui/test/files_test.py`: Edge sin pantalla, como `desktop_test.py`, con una casa vacía.
  Hace una carpeta y una nota, la renombra, la lleva a la papelera, la saca y la edita; abre una
  imagen y un fichero sin programa; y compara lo que enseña la pantalla con lo que hay en el disco
  (`.trashinfo` incluidos). Una vez con `serve.py` en el anfitrión, y otra en el contenedor, como
  una persona sin privilegios.
- F1.2 y F1.3 en Hélix: `ui/test/session_check.py`, que corre dentro de Hélix, en la sesión de la
  persona, y habla con `serve.py` como la página, con su llave: escribe una nota como *Notas*, la
  lee con `cat` en una terminal de T1, y la vuelve a leer en el arranque siguiente; pide rutas de
  fuera (400 y 403 de `serve.py`) y, en la terminal, la casa de otra persona (`Permission denied`,
  del núcleo). Se escribe ahora y se corre al juntar las ramas, con la sesión de L1.

**Construida en su rama, sin probar todavía en QEMU** (2026-11-14):
- `ui/serve_files.py` (`/files`), `ui/serve_guard.py` (la llave de la sesión y las comprobaciones
  de `Host`, `Origin` y `Content-Type`) y unas 30 líneas en `serve.py`: los argumentos y un
  `extra()` que pasa `/?key=`, `/files` y `/pty` a sus módulos, detrás de `locked_out`.
- En la página: `ui/files.js` (*Archivos*, *Notas* y *Papelera* sobre `/files`), `ui/viewer.js` (el
  visor) y `ui/files.css`. En `apps.js`, `shell.js` e `index.html`, una línea por cosa: cada app
  mira primero si hay ficheros de verdad, y el buscador de la barra también los busca.
- Por el camino, al construir:
  - en *Archivos*, elegir algo ya no vuelve a dibujar la vista, y los botones están siempre (los
    que no valen, apagados). Si no, el segundo clic de un doble clic caía en otro sitio: los
    botones nuevos empujaban la rejilla hacia abajo;
  - «Restaurar» dice de dónde venía en la línea de abajo, no en el botón, por lo mismo;
  - copiar acaba con un `sync`, para que en Hélix sea un solo *commit* y no uno por fichero;
  - mover, renombrar, hacer carpetas y la papelera hacen `fsync` de sus carpetas: en Hélix,
    cada uno es un *commit* del volumen de datos (V1), y así siguen ahí en el arranque siguiente.
- Pruebas del anfitrión, todas pasadas:
  - `ui/test/serve_files_test.py`: 26 de 26 en el Ubuntu 24.04 del contenedor, como `ana`; y en
    Windows, 22 (las 4 de enlaces, permisos y modos de POSIX no se pueden allí);
  - F1.1 (`ui/test/files_test.py`), 9 de 9 con `serve.py` en Windows y 9 de 9 con `serve.py` en
    el contenedor, como `ana`: las carpetas de siempre y `user-dirs.dirs`, hacer, renombrar, la
    papelera con su `.trashinfo`, sacar, editar (y preguntar si cambió en el disco), el visor,
    «No hay ningún programa», la pantalla igual al disco, vaciar, y una página sin la llave;
  - la parte de F1.3 que es de `serve.py`, en las dos: `../`, rutas absolutas y enlaces que salen,
    400 y 403;
  - el hito H (`ui/test/desktop_test.py`, sin `--home`), 8 de 8 con la ventana a 1600 px. A
    1280 px se para en H4, también en `main` sin esta rama (07101b0): el aviso de la alarma tapa
    el botón de cerrar del Reloj.
- `ui/test/session_check.py` (F1.2 y F1.3 en Hélix) se probó en el contenedor, no en Hélix.
- Falta:
  - F1.2 y F1.3 en Hélix, con la sesión de L1 y dos arranques;
  - que el disco de Hélix lleve los ficheros nuevos de `ui/`, y que L1 arranque `serve.py` con
    `--home`, `--terminal` y `--key-file`, y el quiosco con la `url` de la llave.
- Sin hacer: la nota rápida y el *Calendario* siguen en el sistema de prueba; una ruta con bytes
  que no son UTF-8 se ve, pero no se abre por `GET` (el navegador no la sabe escribir en la
  dirección); ni arrastrar, ni miniaturas.

**Nota** (2026-11-21, en la pasada final). Ninguna prueba de arranque corre `session_check.py`: está
en el disco, pero nadie abre con él una sesión con su llave, ni hace el segundo arranque de F1.2, ni
pide la casa de otra persona desde la terminal. F1.2 y la parte de F1.3 que es del núcleo siguen sin
probar en Hélix. Falta ese arranque: con la sesión de ana de L1 y un segundo arranque, como U2.

**Diseño de la prueba de arranque de F1.2, F1.3 y T1.3** (2026-11-28, antes de escribirla; los
criterios no cambian):
- **`kernel/f1.sh`**, `ONLY=F1 RUNS=0 bash kernel/run.sh` (`F1_TIMEOUT`, 7200 s por arranque). Dos
  arranques del sistema (`system.boot`) de un mismo volumen de datos, como U2, con el fichero de
  prueba `f1.boot` (1 o 2). El volumen lleva `/ana` (1001, 0700) y `/helix` (1000, 0700) con
  `/helix/secreto.txt` (0600): la casa de otra persona, con algo dentro. El teclado virtio de QEMU
  y su QMP hacen de la persona (`kernel/f1.py`): en la pantalla de entrada elige a ana y escribe
  su contraseña; luego, sentada a su escritorio, pulsa Mayúsculas cada 30 s hasta que el arranque
  acaba. Sin uso, el escritorio se bloquea solo a los 5 minutos (la nota de L1), y bloqueado
  `serve.py` no contesta nada.
- **El arranque, `tests_f1.rs`.** El sistema arriba, la pantalla de entrada, «HELIX-F1: enter», la
  sesión de ana empezada y su página cargada («shell loaded: http://127.0.0.1:8090/»), y la llave de
  su sesión en `/tmp/run-1001/key.json`. Entonces, como ana (`linux-check entra ana puerta-ana`),
  `python3.12 /usr/share/helix/ui/test/session_check.py --key-file /tmp/run-1001/key.json`:
  - en el arranque 1, `write` (F1.2: la nota por `/files/write`, como *Notas*, y `cat` de ella en una
    terminal de T1), `outside /home/helix/secreto.txt` (F1.3: las rutas de fuera, rechazadas por
    `serve.py`; y `cat` del fichero de `helix` en la terminal, `Permission denied` del núcleo) e
    `id ana 1001` (T1.3);
  - en el arranque 2, `read` (F1.2: la nota sigue ahí, para `/files/read` y para `cat`).
  Cada línea que dice `session_check.py` va al puerto serie («HELIX-F1: ...»). El arranque juzga
  F1.2, F1.3 y T1.3 por sus líneas PASS; el anfitrión, que la marca de la nota (`F1.2 token ...`) es
  la misma en los dos arranques, y el volumen de datos entero (`helixfs.py --check`) entre ellos.
- **Lo que cambia fuera de la prueba**, poco, y nada de quién puede hablar con `serve.py`:
  - `helix-session` le pasa a `serve.py` `--key-file /tmp/run-<uid>/key.json`, en la carpeta de la
    sesión (0700, de la persona);
  - en una sesión, `serve.py` escribe ahí su llave, que es el secreto de la sesión, 0600, con el
    nombre de su *cookie*, como dice de `--key-file` el diseño de F1. Ese secreto ya está en la
    dirección del quiosco y en el registro de la sesión, los dos de la persona;
  - `session_check.py` toma de la llave el nombre de la *cookie* (sin él, el de `serve_guard.py`), y
    un `--timeout` para cada orden de la terminal (30 s por omisión; en Hélix, 180, por la emulación).

**Probada en QEMU** (2026-11-28, `ONLY=F1 RUNS=0`, en la copia de pruebas; no es la tanda): **pasa
entera, F1.2 y F1.3 en Hélix**, con T1.3 (su sección). En el arranque 1, como ana: la nota, por
`/files/write` (200), y `cat ~/Documentos/f1.txt` en una terminal de su escritorio la escribe; fuera
de su casa, `serve.py` dice 400 a `../x`, a `/etc/shadow` y a escribir `../fuera.txt`, y 403
(`outside`) a un enlace que sale de ella; y en la terminal, `cat /home/helix/secreto.txt` da «cat:
can't open '/home/helix/secreto.txt': Permission denied», del núcleo. En el arranque 2, la nota sigue
ahí, para `/files/read` y para `cat`, con la misma marca que en el 1 (`7552dce58a9c`, y en la
segunda ejecución `ece1f130cf36`); el volumen de datos, entero (`helixfs.py --check`, *good*) tras
cada arranque. En cada arranque, la llave de la sesión estaba en `/tmp/run-1001/key.json`. L1 volvió
a pasar entera con el cambio de `helix-session`, y U2 también.

Lo que hubo que cambiar después de la primera ejecución: nada de Hélix. Todo pasó, pero `f1.sh` dijo
que la persona no había podido hacer lo suyo, porque `f1.py` hacía una última foto cuando QEMU ya se
había ido (con su QMP). Ya no la hace.

## T1 · Una terminal de verdad en el escritorio

Hoy la *Terminal* del escritorio es un cascarón con órdenes propias: no corre ningún programa.

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **`serve.py`** abre un pseudoterminal (Y1) con el intérprete de la persona (`/etc/passwd`), en su
  casa, y pasa los bytes en los dos sentidos por HTTP. El tamaño de la ventana llega con
  `TIOCSWINSZ`.
- **`ui/terminal.js`** es un emulador de terminal propio, con lo de xterm que usan BusyBox y
  coreutils: mover el cursor, borrar, colores (16 y 256), la pantalla alternativa, la región de
  desplazamiento y UTF-8. Copiar y pegar, y varias pestañas.

**Prueba**:

| # | Criterio |
|---|---|
| T1.1 | **Órdenes.** `ls --color`, `echo` y `printf` con colores: el texto y los colores de la pantalla son los esperados (`serve.py` en un contenedor de Linux, Playwright en el anfitrión) |
| T1.2 | **Programas de pantalla completa.** `vi` de BusyBox abre, se escribe y guarda, y el fichero tiene lo escrito; `top` pinta y sale con `q` |
| T1.3 | **En Hélix**, `id` en la terminal del escritorio dice la persona de la sesión |

**Diseño detallado** (2026-11-14, antes de construirlo):
- **Dónde.** `ui/serve_pty.py`, importado por `serve.py`, que le pasa las peticiones de `/pty`. Se
  enciende con `--terminal`. Sin él, `serve.py` no ejecuta nada, como hasta ahora, y la *Terminal*
  sigue con sus órdenes propias.
- **El intérprete** es el de la persona en `/etc/passwd` (`pwd.getpwuid(os.getuid())`; si falta o no
  se puede ejecutar, `/bin/sh`). Corre como intérprete de entrada (`argv[0]` con «-», como lo
  arranca `login`), en su casa (`--home`), y con un entorno limpio, como el de `login`: `HOME`,
  `USER`, `LOGNAME`, `SHELL`, `PATH`, `TERM=xterm-256color` y `COLORTERM=truecolor`; de `serve.py`
  solo pasan `LANG`, `LC_ALL`, `TZ`, `XDG_RUNTIME_DIR` y `WAYLAND_DISPLAY`.
- **Cómo se arranca:** con `os.forkpty()`, que hace una pareja de Y1 (`/dev/ptmx`) y deja al hijo
  como líder de su sesión, con el esclavo como terminal de control (`setsid` y `TIOCSCTTY`).
  - El hijo solo devuelve `SIGPIPE` a lo de siempre (Python lo ignora, y se heredaría), entra en la
    casa y hace `execve`. Todo lo demás se prepara antes de `fork`, porque `serve.py` tiene hilos.
  - Ningún descriptor de `serve.py` pasa al intérprete: todos son `O_CLOEXEC`.
  - En Hélix, `fork` copia la memoria de `serve.py`, unos MB, una vez por pestaña.
- **Las llamadas:**

  | Llamada | Qué hace |
  |---|---|
  | `GET /pty` | Si hay terminal: el intérprete y las sesiones que hay, para volver a ellas al recargar la página |
  | `POST /pty` | `{cols, rows}`: una sesión nueva. Ocho a la vez como mucho (429) |
  | `POST /pty/poll` | `{sessions: {id: desde}}`: espera hasta 20 s a que alguna tenga algo nuevo, y da lo de cada una desde ese byte (en base64, hasta 256 KiB), dónde sigue, y si su intérprete acabó y cómo. Una sola espera por página para todas sus pestañas: el navegador abre 6 conexiones por origen como mucho |
  | `POST /pty/ID/input` | `{data}`: lo tecleado, en UTF-8, hasta 64 KiB |
  | `POST /pty/ID/resize` | `{cols, rows}`: `TIOCSWINSZ` en el maestro, y el núcleo manda `SIGWINCH` (Y1) |
  | `DELETE /pty/ID` | Cerrar: `SIGHUP` y `SIGCONT` a su grupo; si a los 3 s sigue, `SIGKILL`. Luego se cierra el maestro, y el núcleo cuelga el esclavo |

  - Un hilo por sesión lee el maestro (`poll` y `read`) y guarda lo último (512 KiB) por su
    posición en bytes. La página pide desde donde se quedó: si una petición falla, no se pierde nada.
  - Al acabar el intérprete se recoge con `waitpid`. Si `serve.py` muere, el núcleo cuelga los
    esclavos y los intérpretes reciben `SIGHUP`.
  - Las sesiones no caducan: con el escritorio bloqueado (423), siguen.
  - La llave (F1), el bloqueo (`locked_out`) y las comprobaciones de `Host`, `Origin` y
    `Content-Type`, como en `/files`.
- **`ui/vt.js`, el emulador**, sin DOM (se prueba en Node):
  - una rejilla de celdas, cada una con su letra y su estilo (un número: cada estilo distinto se
    guarda una vez);
  - las líneas, con la marca de las que siguen en la siguiente; el historial hacia atrás (5000
    líneas) y la pantalla alternativa.
- **El analizador** es una máquina de estados escrita aquí, desde ECMA-48 y la documentación de
  xterm (*ctlseqs*): ground, ESC, CSI (parámetros, `?` y `>`, intermedios), OSC, y las cadenas que
  se ignoran (DCS, SOS, PM y APC). Entiende:
  - C0: BEL, BS, HT, LF, VT, FF, CR, SO y SI;
  - ESC: `7` y `8` (DECSC y DECRC), `D` (IND), `E` (NEL), `M` (RI), `H` (HTS), `c` (RIS), `=` y `>`
    (el teclado numérico), y `( 0` y `( B` (las líneas de DEC);
  - CSI: CUU, CUD, CUF, CUB, CNL, CPL, CHA, CUP, HVP, VPA, VPR, HPA, HPR, CHT, CBT, ED, EL, ECH, ICH,
    DCH, IL, DL, SU, SD, REP, TBC, DECSTBM, `s` y `u` (guardar y devolver el cursor), SGR (16, 256 y
    24 bits, también con «:»), DSR 5 y 6, DA primario y secundario, y SM y RM 4 (insertar);
  - DECSET y DECRST: 1 (las teclas del cursor de aplicación), 6 (origen), 7 (saltar de línea al
    final), 25 (ver el cursor), 47, 1047, 1048 y 1049 (la pantalla alternativa y el cursor), y 2004
    (pegar entre corchetes). Los demás se ignoran;
  - OSC 0 y 2: el título de la pestaña;
  - UTF-8: lo decodifica el navegador, con un `TextDecoder` por sesión que aguanta los cortes entre
    trozos; las letras anchas de Asia oriental y los emoji ocupan dos celdas, y las marcas que se
    combinan van con la letra de antes.
  - Lo que el programa pide que se conteste (DSR, DA) vuelve por `/pty/ID/input`.
- **La vista** (`ui/vtview.js`): una fila del DOM por línea, dibujada en trozos (`span`) de un
  mismo estilo, con `textContent`, nunca HTML.
  - El trabajo se junta, porque en Hélix la página corre sin JIT: lo que llega se analiza al
    llegar, y se pinta una vez por fotograma (`requestAnimationFrame`), solo las filas que cambiaron.
    Al subir la pantalla se mueven filas del DOM en vez de repintarlas todas, y una tira de letras
    ASCII va por un camino corto del analizador.
  - Las teclas, a bytes como xterm: las flechas (con el modo de aplicación, `ESC O`), Inicio, Fin,
    RePág, AvPág, Insert, Supr y F1 a F12, con Mayús, Alt y Ctrl (`CSI 1;m`); Ctrl+letra; Alt, un
    `ESC` delante; Retroceso, DEL (127); Intro, CR.
  - Copiar y pegar: se selecciona con el ratón (con doble clic, una palabra). Ctrl+Mayús+C copia;
    Ctrl+Mayús+V y Mayús+Insert pegan (con 2004, entre `ESC [200~` y `ESC [201~`).
  - La rueda y Mayús+RePág/AvPág recorren el historial. En la pantalla alternativa, la rueda manda
    flechas.
  - Las teclas del escritorio (Alt+Tab, Ctrl+Alt+T, Super) siguen siendo del escritorio. Las demás,
    con la terminal delante, son del intérprete (también Ctrl+K y Esc).
- **Las pestañas** (`ui/terminal.js`): «+» o Ctrl+Mayús+T abren otra, Ctrl+Mayús+W la cierra, y
  Ctrl+RePág y Ctrl+AvPág cambian de una a otra; cada una con su título. Cerrar la ventana cierra
  sus sesiones. Tras recargar la página (desbloquear la recarga, por ejemplo), abrir la *Terminal* vuelve a las
  sesiones que seguían, con lo que guardaba `serve.py`.
- Sin `/pty` (el prototipo en Windows, Hélix Live, `serve.py` sin `--terminal`), la *Terminal* de
  siempre, con sus órdenes.
- **Nota (2026-11-14), un cambio en el hito H.** H2 (`docs/sistema.md`) fijó que `serve.py` «no
  tiene forma» de ejecutar programas, y `ui/test/desktop_test.py` lo comprueba buscando en su
  código. T1 lo cambia porque su diseño lo pide: con `--terminal`, `serve.py` ejecuta un programa,
  el intérprete de la persona, como ella. Sin `--terminal`, sigue sin ejecutar nada. La comprobación
  de H2 pasa a mirar justo eso: que `serve.py` no tiene ninguna llamada que ejecute, que la única de
  `serve_pty.py` es el `execve` del intérprete, y que un `serve.py` sin `--terminal` dice 404 a
  `POST /pty`. La línea de `AGENTS.md` que lo dice la cambia quien junta las ramas.
- Fuera de T1: el ratón para los programas (modos 1000 a 1006), imágenes en la terminal, recolocar
  las líneas al cambiar el ancho, y el modo paquete.

**Cómo se probará, en detalle**:
- `ui/test/vt_test.mjs`, en Node: el analizador y la rejilla, secuencia a secuencia.
- `ui/test/terminal_test.py`: `serve.py` en un Ubuntu 24.04 de Docker, como una persona sin
  privilegios cuyo intérprete es el `sh` de BusyBox, como en Hélix; Edge sin pantalla en el
  anfitrión. T1.1: `ls --color`, `echo` y `printf` con colores de 16, 256 y 24 bits, mirando el
  texto y el color de cada trozo en la pantalla. T1.2: `busybox vi` abre, se escribe, se guarda con
  `:wq`, y el fichero del contenedor tiene lo escrito; `busybox top` pinta y sale con `q`. También
  las pestañas, copiar y pegar, y volver a las sesiones tras recargar.
- T1.3 en Hélix: `ui/test/session_check.py` (el de F1) abre una sesión y comprueba que `id` dice la
  persona de la sesión.

**Construida en su rama, sin probar todavía en QEMU** (2026-11-14):
- `ui/serve_pty.py` (`/pty`), detrás de la llave de F1; `ui/vt.js` (el emulador, sin DOM),
  `ui/vtview.js` (la vista y las teclas), `ui/vt.css`, y en `ui/terminal.js` la *Terminal* con
  pestañas. Las órdenes propias de H2 siguen ahí, para cuando no hay `/pty`.
- La comprobación de H2 en `ui/test/desktop_test.py` mira ahora lo que dice la nota de arriba,
  leyendo las llamadas con `ast`; y `docs/sistema.md` lleva una nota en H2 que lo cuenta.
- Por el camino, al construir:
  - el historial se recorta de 256 en 256 líneas (guarda entre 5000 y 5256): quitar una a una,
    con el historial lleno, movía las 5000 en cada línea nueva;
  - la rejilla se mide en píxeles de la maqueta: mientras la ventana se abre está escalada, y
    salían filas de menos;
  - si el navegador corta una espera de `/pty/poll` (cambian las pestañas), `serve.py` ya no
    escribe un error.
- Pruebas del anfitrión, todas pasadas:
  - `ui/test/vt_test.mjs` en Node: 25 de 25;
  - `ui/test/terminal_test.py` (`serve.py` en el contenedor, como `ana`, con el `sh` de BusyBox;
    Edge en el anfitrión): 6 de 6, con JIT y sin él (`JITLESS=1`, el `--jitless` de V8):
    - T1.1: `ls --color` (la carpeta, azul brillante y en negrita; el programa, verde), `echo`,
      y `printf` con 16, 256 y 24 bits, mirando la celda y el color con que se pinta; `stty
      size` dice el tamaño de la rejilla, e `id`, `uid=1001(ana)`;
    - T1.2: `busybox vi` en la pantalla alternativa, escribe dos líneas (una con ñ), `:wq`, y el
      fichero del contenedor las tiene; `busybox top` pinta y sale con `q`;
    - también dos pestañas, pegar (con 2004), copiar con doble clic y Ctrl+Mayús+C, volver a las
      dos sesiones tras recargar la página, y que cerrar la ventana acaba sus intérpretes;
  - el analizador, en Node sin JIT: unos 1,8 MB/s con `seq` y 3 MB/s con `ls --color`. En Hélix
    no se ha medido: su WebKit sin JIT, en QEMU, irá bastante más lento.
- `ui/test/session_check.py id` (T1.3) se probó en el contenedor, no en Hélix.
- Falta: T1.3 en Hélix, con la sesión de L1. En Hélix, cada pestaña nueva copia la memoria de
  `serve.py` (`fork` copia, no comparte); no se ha medido cuánto tarda.
- Sin hacer: el ratón para los programas, recolocar las líneas al cambiar el ancho, y el teclado
  numérico en modo de aplicación (se apunta, pero las teclas mandan lo mismo).

**Nota** (2026-11-21, en la pasada final). Como F1.2: ninguna prueba de arranque corre
`session_check.py id`, así que T1.3 sigue sin probar en Hélix. Su arranque, con el de F1.2 y F1.3:
el diseño, en F1 (2026-11-28).

**Probada en QEMU** (2026-11-28, `ONLY=F1 RUNS=0`; no es la tanda): T1.3 pasa. En una terminal del
escritorio de ana (`/pty` de su `serve.py`, con el `sh` de BusyBox por un pseudoterminal de Y1), `id`
dice `uid=1001(ana) gid=1001(ana) groups=1001(ana)`; y en esas terminales corrieron también los `cat`
de F1.2 y F1.3. Es la primera vez que la terminal de T1 corre en Hélix.

## C1 · Ventanas de programas

Hoy `helix-display` da toda la pantalla a una sola ventana, la del escritorio. Un sistema de verdad
enseña los programas en sus ventanas.

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **Varias ventanas.** El escritorio (el quiosco) queda debajo, a pantalla completa, y las demás
  ventanas encima.
- **El marco lo dibuja `helix-display`**: el título, cerrar, minimizar y maximizar. Ofrece la
  decoración del servidor (`xdg-decoration` y la de KDE, que pide GTK 3) para que los programas no
  dibujen la suya.
- Mover arrastrando el título, cambiar el tamaño por los bordes, el foco con un clic, Alt+Tab, y
  cerrar con `xdg_toplevel.close`.
- **Una conexión de control** por la que `serve.py` lista las ventanas, y la barra de tareas las
  enseña junto a las del escritorio: traerlas al frente y minimizarlas.
- **Lanzar programas.** Los programas del disco con su fichero `.desktop` aparecen en Inicio. Los
  lanza `serve.py`, como la persona, y los que no son del disco sellado pasan por A1.

**Prueba** (`kernel/c1.sh`, como N12: el mismo `helix-display` y los mismos programas en Hélix y en
Linux, y las fotos tienen que ser iguales):

| # | Criterio |
|---|---|
| C1.1 | **Dos programas, dos ventanas**, con su marco, encima del escritorio |
| C1.2 | **Mover, el foco y cerrar** con el ratón de QMP: las fotos, iguales en los dos |
| C1.3 | **La barra de tareas** las lista (`serve.py`), en los dos |

**Diseño detallado** (2026-11-14, antes de construirlo):

*Las capas de la pantalla.* `helix-display` pinta, de abajo arriba:
1. el fondo de Hélix;
2. **el escritorio**: la ventana cuyo `app_id` es `helix-desktop`. Lo pone `helix-kiosk` con
   `g_set_prgname` antes de `gtk_init` (GTK 3 manda el `prgname` como `app_id`). Siempre abajo, a
   pantalla completa (se le manda el tamaño de la pantalla aunque no lo pida), sin marco, fuera de la
   lista de ventanas y sin cerrar ni minimizar;
3. **las ventanas de los programas**, en su orden, cada una con su marco;
4. **las zonas del escritorio que van encima**: rectángulos del escritorio que la página dice que
   no se tapan (la barra de arriba, la barra de tareas y, mientras están abiertos, Inicio, la
   búsqueda, las notificaciones, los menús y los diálogos). Se pintan otra vez encima de las
   ventanas, y el ratón ahí va al escritorio. Así una ventana no tapa la barra de tareas, e Inicio
   se ve encima de todo;
5. **los menús** (`xdg_popup`), los de las ventanas y los del propio escritorio;
6. el cursor.

*Qué ventanas llevan marco.* Toda ventana (`xdg_toplevel`) que no sea el escritorio ni esté a
pantalla completa, salvo que el programa diga que dibuja el suyo:
- `zxdg_decoration_manager_v1` (versión 1): el modo que pida el programa (`client_side` o
  `server_side`), y `server_side` si no pide ninguno;
- `org_kde_kwin_server_decoration_manager` (versión 1), la que mira GTK 3: el modo por defecto es
  `Server` (2), y GTK 3 entonces no dibuja el suyo. Si el programa pide `Client` o `None`, sin marco;
- un programa que no usa ninguna de las dos (`wev`, `weston-simple-shm`) lleva marco.

*El marco.* Un borde de 1 píxel y una barra de título de 28 encima del contenido. En la barra, el
título con la letra del núcleo (`font.txt`, la de `helix-term`, a 12 por 18 píxeles; lo que no es
ASCII pasa a su letra sin tilde, o a «?»), cortado con «...» si no cabe, y a la derecha tres botones
de 36 píxeles: minimizar, maximizar (o volver) y cerrar. Con el foco, la barra es más clara, el
título blanco y el borde del color de acento del escritorio (el verde, `#4fc3a1`); sin el foco,
más oscura y con el título gris. El botón bajo el ratón se ilumina (cerrar, en rojo). Maximizada,
sin borde. El tamaño que se le pide al programa es siempre el del contenido: el marco va aparte.

*Dónde va cada ventana.*
- **La primera**, con su contenido en (32, 32) desde la esquina del área de trabajo, y cada
  siguiente 48 píxeles más abajo y a la derecha, y de vuelta al principio cada 8. Con el área de
  trabajo de por defecto (la pantalla entera) quedan donde las ponía N12: `wev` en 32,32 y el
  siguiente en 80,80. La línea «window APP at X,Y, WxH» dice, como en N12, dónde está el contenido.
- **Una ventana con padre** (`set_parent`, un diálogo), centrada sobre su padre.
- **El área de trabajo** la dice la página (la pantalla sin la barra de arriba ni la de tareas). Es
  donde se colocan y donde se maximizan.

*Con el ratón.*
- **Un clic en cualquier parte de una ventana** la sube arriba y le da el foco del teclado
  (`wl_keyboard.enter`, y `ACTIVATED` en su `configure`). Un clic en el escritorio le da el foco, y
  el escritorio se queda abajo.
- **Arrastrar el título** la mueve. El título no puede salir por arriba del área de trabajo, y de la
  barra siempre se ven al menos 64 píxeles. Doble clic en el título (menos de 400 ms y 4 píxeles):
  maximizar o volver.
- **Arrastrar un borde o una esquina** cambia el tamaño. Los bordes se cogen desde 6 píxeles fuera
  del marco hasta el borde. El tamaño nuevo se pide con `xdg_toplevel.configure` y el estado
  `RESIZING`, respetando `set_min_size` y `set_max_size` (y un mínimo propio de 64 por 32). Se pide
  uno a la vez: el siguiente, cuando el programa contestó al anterior (`ack_configure` y su
  `commit`). Al estirar por la izquierda o por arriba, el lado contrario no se mueve.
- **Los botones** actúan al soltar encima del mismo botón. Cerrar manda `xdg_toplevel.close`, y el
  programa decide. Maximizar pide el tamaño del área de trabajo menos la barra de título, con
  `MAXIMIZED`, y guarda el sitio y el tamaño de antes para volver. Minimizar la quita de la pantalla
  y el foco pasa a la de debajo; vuelve con la barra de tareas o con Alt+Tab.
- Los programas pueden pedir lo mismo: `move` y `resize` (los que dibujan su propio marco),
  `set_maximized`, `unset_maximized`, `set_minimized`, `set_fullscreen` y `unset_fullscreen`.
- **Mientras se aprieta un botón sobre un programa**, el ratón sigue siendo suyo aunque salga de la
  ventana (como en Wayland: lo que se arrastra no se pierde).
- **El cursor.** Sobre un programa, el que el programa pone con `wl_pointer.set_cursor` (una
  superficie suya, con su punto caliente; ninguna, sin cursor), hasta que el ratón sale de él. Sobre
  el marco y el fondo, el de `helix-display`: la flecha de N12, y flechas dobles en los bordes y las
  esquinas.

*Con el teclado.*
- **Alt+Tab** (y Mayúsculas+Alt+Tab, hacia atrás) recorre las ventanas de arriba abajo, y el
  escritorio al final. Cada Tab sube la siguiente (y la saca si estaba minimizada) y le da el foco;
  mientras no se suelta Alt, se sigue por la misma lista. Si no hay ninguna ventana de programa, Alt+Tab
  llega al escritorio como hasta ahora, y la página cambia entre sus propias ventanas.
- **Alt+F4** cierra la ventana con el foco (`xdg_toplevel.close`), si no es el escritorio.
- Las teclas que se queda `helix-display` no le llegan a nadie, ni al bajar ni al subir. Todo lo
  demás va a quien tiene el foco, como en N12.

*Menús: `xdg_popup` y `xdg_positioner`.* El sitio de un menú sale de su posicionador, relativo a la
geometría de su padre (otra ventana o otro menú): el punto de anclaje en el rectángulo de anclaje
(`anchor`), hacia dónde crece (`gravity`) y el desplazamiento (`offset`). Si se sale de la pantalla,
lo que permita `constraint_adjustment`: primero darle la vuelta (`flip_x`, `flip_y`), luego
deslizarlo (`slide_x`, `slide_y`) y por último encogerlo (`resize_x`, `resize_y`). Con `grab`, el
teclado va al menú, y un clic fuera de las superficies de ese programa cierra todos sus menús
(`popup_done`, de arriba abajo) y no llega a nadie. Si el padre se va, sus menús también.

*Subsuperficies: `wl_subcompositor`* (versión 1; GTK y WebKit pueden usarlas). Cada
subsuperficie se pinta en su sitio relativo a su padre (`set_position`), encima o debajo de él y de
sus hermanas (`place_above`, `place_below`). En modo `sync` (el de por defecto) lo que hace su
`commit` espera al `commit` del padre; en `desync`, va enseguida. El ratón llega a la subsuperficie
que está debajo.

*También* `set_window_geometry` (la parte de la superficie que es la ventana: el marco va alrededor
de ella, y lo de fuera, como las sombras de GTK, se pinta pero no cuenta), `set_title` y
`set_app_id` en cualquier momento.

*Lo que cuesta.* Una ventana quieta no cuesta nada:
- **El daño.** Se pinta otra vez solo lo que cambió: lo que dice `damage` o `damage_buffer` de
  cada `commit`, lo que tapaba y destapa una ventana que se mueve, aparece, se va, sube o cambia de
  tamaño, el título y los botones cuyo aspecto cambia, las zonas de encima que cambian, y dónde
  estaba y dónde está el cursor. Son hasta 16 rectángulos; con más, el que los contiene a todos. Cada
  uno se compone entero (fondo, ventanas, marcos, zonas, menús y cursor) y se copia a `/dev/fb0`. Del
  búfer de un programa se copia solo la parte dañada, si no cambió de tamaño.
- **Los `frame` callbacks** se contestan después de pintar, y solo los de las superficies que están
  en la pantalla: los de una ventana minimizada esperan a que vuelva, así que un programa que anima
  minimizado se para. Una ventana tapada por otra sí recibe los suyos.
- **Como mucho 60 veces por segundo**: entre pintar y pintar pasan al menos 16 ms. Sin nada que
  hacer, `helix-display` duerme en su `poll` sin límite de tiempo.
- La medida de N12 (Q6, «the whole screen composed and shown») sigue siendo la de pintar la
  pantalla entera, que ahora solo pasa al arrancar y cuando cambia toda: se dice cuántas veces fue,
  y aparte cuánto tarda pintar una parte. Y `weston-simple-shm` ya no hace tantos cuadros como
  puede (en un contenedor, sin límite, fueron 4554 en 4 s), sino unos 60 por segundo.

*La conexión de control: `$XDG_RUNTIME_DIR/helix-display.ctl`* (`/tmp` si no está la variable),
un socket `AF_UNIX` de tipo `SOCK_STREAM`, con permisos 0600, para quien es la sesión (`serve.py`).
Una orden por línea, en UTF-8; la respuesta, una o varias líneas:

| Orden | Respuesta |
|---|---|
| `list` | una línea `window ID ESTADO FOCO APP_ID TÍTULO` por ventana, de arriba abajo, y `end VERSIÓN`. `ESTADO` es `normal`, `maximized`, `minimized` o `fullscreen`; `FOCO`, `focused` o `-`. `APP_ID` y `TÍTULO` van con `%XX` en los bytes de control, el espacio, `%` y 0x7f |
| `focus ID` | la saca si estaba minimizada, la sube y le da el foco: `ok`, o `error POR QUÉ` |
| `minimize ID`, `maximize ID` (maximizar o volver), `close ID` | `ok` o `error POR QUÉ` |
| `area X Y W H` | el área de trabajo: `ok`. Las maximizadas se ajustan a la nueva |
| `top X Y W H [X Y W H]...` | las zonas del escritorio que van encima, hasta 16 (ninguna, sin números): `ok` |
| `watch` | `ok`, y luego una línea `changed VERSIÓN` cada vez que cambia la lista |

- `ID` es un número de `helix-display` para cada ventana mientras existe, no el de Wayland.
  `VERSIÓN` sube con cada cambio de la lista: una ventana nueva o que se va, su título, su
  `app_id`, su estado o el foco. El escritorio y los menús no están en la lista.
- Hasta 16 conexiones de control y líneas de 4096 bytes; lo que pase de ahí se corta.
- **`helix-display ctl ORDEN...`** es el mismo programa como cliente, para los guiones y las
  pruebas: escribe la respuesta, y sale con 0 si acabó en `ok` o `end`.

*`serve.py`* (en `ui/serve_windows.py`, que `serve.py` importa; en `serve.py`, solo el reparto de las
rutas). Todas pasan por `locked_out`, como las demás:
- **`GET /windows`**: `{available, version, windows: [{id, app_id, title, state, focused, app,
  name}]}`, de `list`. `app` y `name` son la aplicación cuyo `.desktop` corresponde al `app_id`
  (por su nombre de fichero, su `StartupWMClass` o el programa de su `Exec`). Sin
  `helix-display` (el prototipo en el navegador), `available: false` y ninguna. Con
  `?wait=VERSIÓN` espera hasta 20 s a que la versión cambie (`watch`), para que la barra se
  entere al momento sin preguntar sin parar.
- **`POST /windows/ID/focus`, `/minimize`, `/maximize` y `/close`**, **`POST /windows/area`**
  (`{x, y, w, h}`) y **`POST /windows/top`** (`{rects: [[x, y, w, h], ...]}`).
- **`GET /apps`**: los `.desktop` de `/usr/share/applications` (los del disco sellado) y de
  `~/.local/share/applications` (los de la persona, que mandan si se llaman igual), del tipo
  `Application`, sin `NoDisplay`, `Hidden` ni `Terminal`, y con su `TryExec` si lo tienen. De cada
  una: su id (el nombre del fichero sin `.desktop`), `Name[es]` o `Name`, y si tiene icono.
  **`GET /apps/ID/icon`**: el icono, si es un PNG o un SVG (una ruta, o un nombre en
  `/usr/share/icons/hicolor` y `/usr/share/pixmaps`).
- **`POST /launch`** (`{id}`): arranca el `Exec` de esa aplicación, y nada más: la orden sale del
  fichero, partida como dice la especificación de freedesktop.org (comillas y `\`), sin los códigos
  de campo (`%f`, `%U`...) y sin pasar por una shell. De la página solo llega el id. Corre como
  `serve.py` (la persona, L1), en su propia sesión (`setsid`), sin entrada ni salida, en la casa de la
  persona, con `WAYLAND_DISPLAY` y `XDG_RUNTIME_DIR`; un hilo lo recoge al acabar.
  - **A1**: si el núcleo no lo deja correr (`EACCES`: no es del disco sellado y nadie lo aprobó),
    y existe `/dev/helix/proposals`, propone `program RUTA` con el nombre de la aplicación como
    porqué, y contesta 403 con `approval: proposed`: la persona lo aprueba en Ctrl+Alt+H y lo
    vuelve a abrir. Sin ese fichero, 403 sin propuesta.
- **Esto cambia una regla de `AGENTS.md`**: «`serve.py` no ejecuta programas, y no debe poder
  hacerlo» (hito H, H2). C1 lo pide: «Los lanza `serve.py`, como la persona». Lo que puede correr
  queda acotado a lo de arriba. La comprobación de H2 solo busca en el texto de `serve.py`, así que
  sigue pasando, pero ya no dice toda la verdad: hay que cambiar esa línea de `AGENTS.md` y lo que
  mira H2 (lo hace quien junta las ramas; aquí no se toca).

*La página.* En `ui/windows.js`, nuevo; en `shell.js`, solo importarlo y llamarlo:
- **La barra de tareas** lleva, después de las aplicaciones de la página, un botón por ventana de
  programa: su icono (el de su `.desktop`, o un cuadrado), su título al pasar el ratón, un punto si
  está abierta y el del color de acento si tiene el foco, como las de la página. Un clic: si tiene el
  foco, la minimiza; si no, la trae. Con el botón derecho, un menú: traer, minimizar, maximizar y
  cerrar.
- **Inicio** lleva una sección «Programas de este equipo» con los de `GET /apps`; un clic los lanza.
  Si hace falta la aprobación, lo dice con un aviso. Sin programas, la sección no está.
- **El área de trabajo y las zonas de encima**: la página las calcula de la barra de arriba, la
  barra de tareas (con 44 píxeles más hacia dentro para sus etiquetas) y lo que esté abierto encima
  (Inicio, la búsqueda, las notificaciones, el menú, los diálogos, los avisos, el bloqueo y el
  asistente), y las manda cuando cambian.
- Sin `helix-display` (el prototipo en el navegador, las pruebas del hito H) no cambia nada: ni
  botones ni sección.

*Para probar en el anfitrión.*
- **La lógica pura** (la pila, el foco, Alt+Tab, dónde va cada ventana, qué hay bajo el ratón,
  mover y cambiar el tamaño con sus límites, el marco y sus botones, los menús y su posicionador, y
  el texto de la conexión de control) va en módulos sin llamadas al sistema, con sus pruebas
  (`cargo test`). El programa entero solo compila para Linux: las pruebas se compilan para
  `x86_64-unknown-linux-musl` en Windows y se corren en un contenedor de Ubuntu.
- **Con programas de verdad**, en un contenedor de Ubuntu 24.04 con `weston`, `wev` y
  `gtk-3-examples`: `helix-display` pinta en un fichero (`HELIX_DISPLAY_FB_FILE`, de N12) y lee la
  entrada de una FIFO (`HELIX_DISPLAY_INPUT`, nuevo: rutas de más, separadas por «:», con eventos
  de evdev; la abre para leer y escribir, para que no se cierre). Solo para probar: la pone quien
  arranca el servidor, no un programa de la sesión. `ui/serve.py` contra la misma conexión de
  control.

*La prueba de arranque* (`kernel/c1.sh`, `c1.py`, `c1-steps.sh`, `c1-init.sh` y
`helix-kernel/src/tests_c1.rs`, como N13: Hélix con el fichero de arranque `c1.boot`, y el Linux 6.8
de Ubuntu con OVMF, los dos con 2 GiB, el teclado y la tableta virtio y QMP):
- **Los programas**: `wev` (de N12) y `weston-simple-touch` (del mismo paquete de Weston de N12, con
  las mismas bibliotecas que `weston-simple-shm`: ninguna nueva en el disco). Ninguno dibuja marco, y
  los dos se quedan quietos (mirado en un contenedor: dos fotos a 2 s, iguales); si no, las fotos no
  podrían ser iguales. `weston-simple-shm` anima, y se prueba en el anfitrión. Los programas de
  Weston con marco propio (`weston-eventdemo` y los demás de su `toytoolkit`) no conocen
  `xdg-decoration`, y llevarían dos marcos. Cada uno con un `.desktop` de Hélix en
  `/usr/share/applications` (`kernel/c1-applications/`), así que también salen en Inicio.
- **Los pasos**, los mismos en los dos (`c1-steps.sh`, como el usuario 1000):
  1. `helix-display`, `serve.py` y `helix-kiosk` en modo de prueba, como N13, hasta que el
     escritorio carga y se asienta; los dos programas, lanzados con `POST /launch`; cuando están en
     la pantalla, `helix-display ctl list` y `GET /windows`, y la foto 1 (C1.1 y C1.3).
  2. El host arrastra por su título la ventana de abajo: sube, coge el foco y se mueve. Foto 2.
  3. Un clic en el contenido de la otra: sube y coge el foco. Foto 3.
  4. Un clic en su botón de cerrar: el programa se va, y el foco vuelve a la que queda. Foto 4,
     con la barra de tareas con una.

  Tras cada paso, la lista de `helix-display ctl` y la de `GET /windows`, y las líneas de lo que
  hizo el gestor. Dónde hacer clic lo calcula `c1.py` de las líneas «window ... at» y de la
  disposición del marco (los mismos números que `deco.rs`).
- **Se compara**: las cuatro fotos, byte a byte, entre Hélix y Linux, y todas las líneas «C1 ...».
  Además, en la foto 1, `c1.py` mira por su cuenta que alrededor de cada ventana está su marco
  (los colores del borde y de la barra, con foco y sin él) y que fuera se ve el escritorio.
- **Lo que hay que añadir al disco y a `run.sh`** (lo hace quien junta las ramas): los `.desktop`,
  `weston-simple-touch`, `c1-steps.sh`, `windows.js` y `serve_windows.py` en el árbol de N13, y
  `ONLY=C1`.

*Fuera de C1*: el portapapeles y arrastrar entre programas, el tacto y las tabletas, más de una
pantalla y otras escalas, `xdg-activation`, `layer-shell`, colocar en mosaico o pegar a los bordes,
animaciones y sombras, y no pintar lo que está tapado. El escritorio queda siempre debajo: una
ventana de la página no puede subir por encima de una de un programa.

**Construida en su rama, sin probar todavía en QEMU** (2026-11-14):
- **`helix-display`**: `wm.rs` (el gestor de ventanas, sin llamadas al sistema), `deco.rs` (el
  marco, la letra y los cursores), `paint.rs` (el daño, los 60 por segundo y los `frame`
  callbacks), `surface.rs` (las superficies, las subsuperficies y lo que copia cada `commit`),
  `seat.rs` (el ratón, el teclado y el cursor) y `ctl.rs` (la conexión de control y
  `helix-display ctl`). `main.rs` queda con el protocolo y el bucle; `screen.rs` ya no compone,
  solo copia rectángulos al framebuffer; `input.rs` lee además `HELIX_DISPLAY_INPUT`.
- **`helix-kiosk`** se llama `helix-desktop` (`g_set_prgname`). Y al asentarse dice, si las hay, las
  ventanas de programas de la barra de tareas («; taskbar: ...»); sin ninguna, lo mismo que antes, así
  que las líneas de N13 no cambian.
- **La página**: `ui/serve_windows.py` y `ui/windows.js`; en `serve.py`, el `import`, tres
  líneas de rutas y dos de opciones (`--apps-dir`, para las pruebas); en `shell.js`, el `import` y la
  llamada.
- **La prueba de arranque** (`kernel/c1.sh`, `c1.py`, `c1-steps.sh`, `c1-init.sh`, `tests_c1.rs` y
  su entrada en `tests.rs`) y los dos `.desktop` (`kernel/c1-applications/`), escritos y sin correr.

Lo que se probó, en el anfitrión:
- **Las pruebas de Rust**: 26 (`wm.rs`, `deco.rs`, `paint.rs`, `ctl.rs`), compiladas para Linux en
  Windows y corridas en un contenedor de Ubuntu. Pasan.
- **`kernel/c1-host.sh`**: `helix-display` con `wev`, `weston-simple-touch`, `weston-simple-shm`, una
  ventana de GTK 3 con su menú y `serve.py`, en un contenedor, con la entrada por la FIFO y la
  pantalla leída píxel a píxel. Pasan las 14 comprobaciones: el marco con foco y sin él, en los sitios
  de N12; el clic que sube y da el foco; mover por el título; cerrar con el botón; GTK 3 pide la
  decoración del servidor (la de KDE) y no dibuja la suya; cambiar el tamaño por el borde (GTK se
  pinta a 520×300); su menú se abre, se elige en él y se cierra con un clic fuera; maximizar (GTK a
  1280×772), volver con doble clic, minimizar y volver con `focus`; Alt+Tab y Alt+F4; el escritorio
  abajo, sin marco y fuera de la lista, con sus zonas encima; `weston-simple-shm` a 60 cuadros por
  segundo, y a ninguno minimizado; `serve.py` (`/windows`, `/apps`, `/launch`, la espera de
  `?wait`); `watch`; y terminar con `SIGTERM`.
- **El escritorio de verdad**, en otro contenedor de Ubuntu: `helix-kiosk` con WebKitGTK, `ui/` y
  `serve.py` sobre este `helix-display`, con los dos programas abiertos por `POST /launch`. Las
  ventanas salen con su marco sobre el escritorio, la barra de tareas las enseña, un clic en su botón
  minimiza la que está delante y trae la otra, e Inicio lleva «Programas de este equipo» con los dos.
- **Los pasos de la prueba de arranque, ensayados sin QEMU**: `c1-steps.sh` tal cual, en ese mismo
  contenedor, con la FIFO en lugar de QMP y el fichero de la pantalla en lugar de `screendump`, y
  `c1.py compare` de ese ensayo contra sí mismo. Las comprobaciones propias de `c1.py` dan C1.1, C1.2
  y C1.3; que Hélix y Linux den lo mismo no se puede ensayar así.
- **La prueba del hito H** (`ui/test/desktop_test.py`, en Edge): 8 de 8. Sin `helix-display` no se
  ve nada nuevo.
- `helix-kiosk` compila como en `n13-build.sh` (`-Wall -Wextra -Werror`), y el núcleo con
  `tests_c1.rs`, como en `check.sh`.

Lo que cambió al construirlo, y por qué:
- **El siguiente tamaño de un cambio de tamaño** se pide cuando el programa contesta con
  `ack_configure`, no con el `commit` de después: GTK contesta enseguida, pero no pinta si el tamaño
  no cambió, y el arrastre se quedaba sin pedir ninguno.
- **Las zonas de encima no llevan los 44 píxeles** de las etiquetas de la barra de tareas: el fondo
  de la página que hay ahí cortaba una caja negra en la ventana que pasaba por debajo. Las etiquetas
  quedan tapadas por las ventanas. Y como las zonas son rectángulos, en las esquinas redondeadas de
  la barra se ve un poco del fondo de la página sobre la ventana que pasa por debajo.
- **Un clic en el botón de la barra de tareas**: al apretarlo, el escritorio coge el teclado (es una
  de sus zonas), y la lista cambiaba antes de soltar. Los botones se cambian ahora en su sitio, y el
  clic minimiza la ventana que tuvo el teclado la última vez, o trae la otra.
- **La prueba de arranque empieza con el asistente del primer arranque hecho**, como la del hito H:
  abierto tapa toda la página, y por tanto también las ventanas.
- **`weston-simple-touch` es medio transparente** (ARGB con alfa): se ve el escritorio a través.
  `helix-display` mezcla ahora los píxeles con alfa (N12 los tomaba opacos). `wev` es opaco y su trama
  de N12 queda igual.

Lo que falta: correr `kernel/c1.sh` (necesita N13: el escritorio sobre el núcleo propio), y lo que
`run.sh` y el disco tienen que añadir: `weston-simple-touch` (de `n12-debs.txt`, SHA-256
`efde3b27…a105`) en el disco y en el árbol de N12, `c1-steps.sh` y los `.desktop` en el disco,
`windows.js` y `serve_windows.py` en la lista de `n13-tree.sh`, y `ONLY=C1`. Y que `AGENTS.md` diga
que `serve.py` ya abre programas (C1), y H2 lo mire también en `serve_windows.py`.

**Probada en QEMU** (2026-11-21, `ONLY=C1 RUNS=0`, `tanda4` en `61b8c37`; no es la tanda): pasa
entera, en Hélix y en Linux 6.8. Las 55 líneas «C1 ...» iguales en los dos; las cuatro fotos (las
dos ventanas, la de abajo movida por su título, el foco en la otra, y cerrada) iguales byte a byte;
C1.1 con los colores del marco y la barra de cada ventana con y sin foco, y el escritorio alrededor;
C1.2 movida, enfocada y cerrada, el foco de vuelta en `wev`; C1.3 `GET /windows` y la barra de tareas
con las dos, luego con una. Lo que hubo que cambiar antes (2026-11-15):
- **El área de trabajo.** Los pasos abrían los programas a los 15 s de cargar la página, y en Hélix
  la página aún no había dicho su área: `wev` salía en 32,32, con su título debajo de la barra de
  arriba del escritorio, y el arrastre iba al escritorio. `helix-display` dice ahora el área que le
  da la página (`the work area ...`), los pasos esperan esa línea, y un área nueva mete dentro las
  ventanas normales que dejaba debajo de una barra (como al moverlas; con su prueba en `wm.rs`).
- **El Linux de la prueba**: el archivo del `initramfs` va comprimido (sin comprimir, «Initramfs
  unpacking failed»), y su `init` levanta `lo` (sin él, el quiosco nunca llegaba a `serve.py`), como
  ya hacía el de N13.

**Nota** (2026-11-21, en la pasada final; los criterios no cambian). C1.2 dijo que no por la foto 4:
el paso `end` cerraba el quiosco y `helix-display` antes de que el anfitrión hiciera la última foto de
Hélix. Ahora `c1.py` pulsa F12 después de la foto 4, y `end` espera esa tecla (`key 88 up`) antes de
cerrar nada, como N13. En la segunda pasada (`addff10`), C1 entera, con las cuatro fotos iguales. W2 y
J1 esperan igual desde el 2026-11-22 (`5b9c302`, sus notas); X1 ya esperaba: su paso `events` espera
la F12 que manda el anfitrión después de la foto 6.

## I1 · Un instalador

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **`helix-install`** instala desde el sistema arrancado del medio a un disco vacío:
  - una tabla GPT con tres particiones: la de arranque (FAT32, escrita por código propio), la del
    sistema sellado y la de datos;
  - la del sistema es la imagen sellada, byte a byte, así que el sello sigue valiendo;
  - la de datos es un volumen de datos de V1, vacío, con la casa de la primera persona.
- **Escribir un disco entero exige a la persona**: una propuesta `install <disco>`, que en su consola
  enseña el modelo y el tamaño del disco. Solo discos vacíos (sin tabla de particiones), salvo que la
  persona confirme borrarlo. Hasta que la apruebe, el núcleo no deja a nadie escribir en él, y
  después solo a ese proceso.
- **Particiones.** El núcleo encuentra el sistema y los datos por el tipo GPT de cada partición, con
  tipos propios de Hélix, no por el orden de los discos.
- **En el escritorio**, la app «Instalar Hélix»: el disco, el nombre y la contraseña de la primera
  persona. También por la línea de órdenes.

**Prueba** (`kernel/i1.sh`, QEMU con un segundo disco vacío):

| # | Criterio |
|---|---|
| I1.1 | **Sin la persona, nada.** Sin aprobar, el disco vacío no cambia (su SHA-256) |
| I1.2 | **Instala.** Aprobado, el disco tiene su GPT y sus tres particiones, y la del sistema es la imagen sellada, byte a byte |
| I1.3 | **Arranca de él.** Sin el medio, el disco instalado arranca, el sello vale, y la pantalla de entrada enseña a la primera persona |

**Diseño detallado** (2026-11-14, antes de construirlo):

*Lo que ya hay.* El cargador (`helix-boot`) lleva dentro el núcleo, y lee `\HELIX\PROGRAMS` de la
partición de la que arrancó. En un disco instalado, el firmware arranca `\EFI\BOOT\BOOTX64.EFI` de
su ESP (el camino de los medios extraíbles, el que usa con un disco sin entradas de arranque
propias), y el cargador lee sus ficheros de esa misma partición. **El cargador no cambia.** El
núcleo que lleva es el del medio, con el sello del disco sellado: por eso la partición del sistema
tiene que ser la imagen sellada, byte a byte.

*Los tipos de partición.* Los de Hélix son GUID aleatorios, hechos una vez el 2026-11-14 y fijos
desde hoy:

| Partición | Tipo GPT |
|---|---|
| Arranque (ESP, FAT32) | `C12A7328-F81F-11D2-BA4B-00A0C93EC93B`, el de la especificación de UEFI |
| Sistema de Hélix (sellado) | `F87C865D-E8D9-42E5-9ECA-8CD40ED4F002` |
| Datos de Hélix | `03DFA575-B7A5-4FE3-9F04-D7D19E241960` |

*El disco instalado* (sectores de 512 bytes, un disco de N sectores; UEFI 2.10, capítulo 5):
- el sector 0, el MBR protector: una sola entrada, de tipo `0xEE`, del sector 1 al final (2³²−1
  como mucho);
- el sector 1, la cabecera GPT, y del 2 al 33, sus 128 entradas de 128 bytes. La copia de las
  entradas va en los 32 sectores de antes del último, y la de la cabecera en el último;
- la ESP, desde el sector 2048 (1 MiB), de 100 MiB;
- el sistema, justo detrás (sector 206 848), del tamaño exacto de la imagen sellada: así su
  SHA-256 es el de `disk.img`;
- los datos, desde el MiB siguiente hasta el último sector que se puede usar;
- los GUID del disco y de cada partición, aleatorios (versión 4). El CRC32 es el de IEEE 802.3
  (polinomio `0x04C11DB7`, reflejado), escrito aquí desde su definición. Se prueba con el valor
  de comprobación de `123456789`, `0xCBF43926`.

*La GPT se lee en el anillo 3, no en el núcleo.* Un formato de disco no entra en el anillo 0
(`nucleo.md`, «Qué entra en el anillo 0»), y la GPT lo es. La lee el driver:
- `kernel/gpt.rs` es código propio, sin nada de fuera ni memoria dinámica, compartido como
  `block-protocol.rs`: lo incluyen `virtio-blk`, `helix-install` y sus pruebas en el anfitrión. Lee
  y escribe el MBR protector, las cabeceras y las entradas, con sus CRC32.
- Con un bit nuevo al arrancar (`start::PROBE`), `virtio-blk` lee antes de nada los 34 primeros
  sectores, y le dice al núcleo lo que hay en un mensaje nuevo, `PROBED`, por su canal de informes:
  - el tamaño y el número de serie del dispositivo (`VIRTIO_BLK_T_GET_ID`);
  - si los 34 sectores son todo ceros (vacío), si hay una GPT buena (la primaria: firma, tamaño y
    sus dos CRC32), y si está la marca de helixfs en el bloque 0 o en el 1;
  - dónde empieza y cuántos sectores tiene la primera partición de sistema de Hélix, y la primera
    de datos.
- El núcleo decide con eso, sin leer el disco: solo compara los números que le da el driver.

*Un disco, dos volúmenes: un driver con dos clientes.* El sistema y los datos están en el mismo
disco, y un dispositivo solo tiene un driver. `virtio-blk` aprende a servir a dos:
- El núcleo le manda un `LAYOUT`, que solo acepta del núcleo. Dice, de cada cliente, qué tarea es
  (el remitente que el núcleo pone en cada mensaje, que nadie falsifica), su primer sector, cuántos
  tiene y si es de solo lectura. El canal de respuestas del segundo llega concedido en el mismo
  mensaje.
- Cada cliente tiene su ventana (32 páginas de DMA más) y su `READY`, con el tamaño de su
  partición. Cada petición se cuenta desde su primer sector, y una que se sale de ella da
  `BAD_REQUEST`. Una escritura del cliente de solo lectura (el sistema) da `READ_ONLY`. Nadie más
  recibe respuesta.
- El driver espera el `LAYOUT` solo si encontró una partición de sistema de Hélix, o si lo arranca
  el guardián con otro bit, `start::LAYOUT`. Si no, sigue como hoy: un cliente, el disco entero, y
  quien le pida.
- Su prueba propia (`SELF_TEST`, N5.1 y N5.6) lee entera la partición del primer cliente, el
  sistema, como hace `xhci` con el pendrive en la mejora 14.

*Cómo arranca el disco* (`storage.rs`; lo nuevo, en `partitions.rs`, un módulo suyo):
- El disco del sistema es el de hoy (`find_device`). Si es un `virtio-blk`, su driver arranca con
  `PROBE`, y el núcleo espera su `PROBED`, 10 s como mucho (si no llega, sigue como hoy).
  - **Con una partición de sistema de Hélix**: el volumen del sistema es esa partición, y el de
    datos, la partición de datos del mismo disco, si la hay. Un driver, dos `fs` y un `LAYOUT`. El
    guardián del sistema, al volver a arrancar el driver, le manda el mismo `LAYOUT`. El volumen de
    datos no tiene guardián propio: su driver es el del sistema.
  - **Sin ella**, como hoy. El segundo `virtio-blk` arranca también con `PROBE`, y es el volumen de
    datos si tiene la marca de helixfs y no tiene GPT. Si no (vacío, con GPT o con otra cosa), no se
    monta: queda, con su driver, para `/dev/helix/disks`. Hasta hoy se tomaba sin mirar; ahora un
    disco vacío, o uno ya instalado, puesto de segundo, no acaba de `/home` por error.
- NVMe y AHCI, como hoy, sin particiones.

*`/dev/helix/disks`* (un módulo nuevo del núcleo, `disks.rs`):
- Leerlo da una línea por disco: su número, si es del sistema que corre (`system` o `data`) o está
  libre (`free`), su tamaño en bytes, lo que tiene (`empty`, `helix`, `gpt`, `helixfs` u `other`) y
  su modelo (de un virtio, «virtio-blk» y su número de serie).
- La primera vez que se abre, el núcleo arranca un driver con `PROBE` en cada `virtio-blk` libre, y
  el proceso espera a que digan lo que tienen (10 s como mucho). El cliente de esos drivers es el
  propio núcleo: saca su `READY` y su ventana del canal con `ipc::pop`, como saca hoy el informe de
  la prueba propia, sin tocar el camino de los mensajes.
- **`/dev/helix/disk/N`**: el disco N entero, para leer y escribir con `pread` y `pwrite` (múltiplos
  de 512 bytes, 128 KiB por llamada como mucho), y `fsync`, que manda `FLUSH`. Solo lo abre el
  proceso cuya propuesta `install N` aprobó la persona, mientras vive; cualquier otro recibe
  `EACCES`, también sus hijos si lo abren ellos (un descriptor heredado vale, como en Linux). Un
  disco del sistema que corre no se abre nunca.
- **`/dev/helix/system`**: la imagen del sistema sellado que corre, de solo lectura, para el mismo
  proceso. La lee `fs` de su propio volumen con una petición nueva, `RAW` (solo del núcleo, sin
  pasar por su caché), en páginas que le presta el núcleo, como `READ_INTO`.
- **`/dev/helix/loader`**: el cargador que arrancó el medio, para el mismo proceso. Es un fichero de
  arranque más, `\HELIX\PROGRAMS\BOOTX64.EFI`, copia de `\EFI\BOOT\BOOTX64.EFI`: `run.sh` lo pone
  ahí.
- Lo hace un hilo del núcleo (`disks`): el proceso espera sin ocupar el procesador, como con
  `/dev/helix/login`.

*La propuesta `install N`*, un tipo nuevo de `person.rs`:
- Al proponerla, el núcleo pone en su texto lo que sabe del disco: el modelo, el tamaño y lo que
  tiene. Si el disco no existe, o es del sistema que corre, `EINVAL`.
- La consola de la persona enseña el modelo, el tamaño y si está vacío. Si no lo está, A no basta:
  avisa de que se borrará todo y pide **A otra vez**. R, N o Esc lo dejan sin aprobar. La consola
  sigue en inglés, como la de P1: su letra solo tiene ASCII.
- Aprobada, el núcleo apunta que ese proceso (por su pid, que no se repite) puede abrir ese disco,
  y nada más.

*`helix-install`* (`kernel/helix-install`, Rust para la personalidad Linux, solo la biblioteca
estándar, en el disco sellado como `/usr/bin/helix-install`):
- `helix-install --list`, y `helix-install N --user NOMBRE [--full-name TEXTO] --password-stdin`.
- Antes de proponer mira que el disco esté libre y quepa todo (1 MiB, 100 MiB, la imagen y al menos
  64 MiB de datos), que el nombre valga (`[a-z_][a-z0-9_-]*`, 32 letras como mucho) y no esté en
  `/etc/passwd`, y calcula la entrada de la contraseña. Luego propone, y lee `/dev/helix/proposals`
  hasta que la persona decide.
- Aprobada, escribe por este orden:
  1. la ESP, en FAT32 (abajo), con el cargador en `\EFI\BOOT\BOOTX64.EFI` y
     `\HELIX\PROGRAMS\system.boot`, el fichero de arranque con el que el núcleo arranca el sistema
     (es de B1: si B1 lo llama de otra forma, cambia una constante);
  2. la imagen sellada, de `/dev/helix/system`, hasta el final del helixfs (los bloques que dice su
     superbloque), con su SHA-256;
  3. el volumen de datos (abajo);
  4. `FLUSH`, y lee otra vez la partición del sistema: su SHA-256 tiene que ser el de la imagen;
  5. la tabla de particiones, al final: primero la copia del final del disco, luego el MBR
     protector, la cabecera primaria y sus entradas, y otro `FLUSH`. Hasta ahí el disco no tiene
     tabla de Hélix: una instalación cortada no deja un disco que parezca instalado.
- Dice por dónde va con una línea por paso: `I1 disk N <bytes> <lo que tiene> <modelo>`,
  `I1 proposal <id> pending`, `I1 approved` o `I1 rejected`, `I1 esp <bytes>`,
  `I1 system <hechos> <total>` (cada 16 MiB), `I1 data <bytes>`, `I1 verify <hechos> <total>`,
  `I1 table`, `I1 done`, y `I1 error <por qué>`.
- `helix-install --image FICHERO --size BYTES --system-image IMAGEN --loader EFI ...` hace lo mismo
  en un fichero, sin propuesta: para las pruebas en el anfitrión, o para hacer un disco instalado
  sin arrancar. `helix-install --check FICHERO` lee un disco instalado con su propio código y dice
  lo que tiene.
- `helix-install --serve` es el servicio bajo demanda `instalar` (`tcp:127.0.0.1:7072`): una
  petición por conexión, para la app.

*La ESP, en FAT32*, de la especificación de Microsoft (*FAT: General Overview of On-Disk Format*,
1.03), con código propio:
- 100 MiB, sectores de 512 bytes y un sector por cluster: unos 203 000 clusters, FAT32 (pide
  65 525 o más). 32 sectores reservados, dos FAT con el tamaño que da la cuenta de la
  especificación, la raíz en el cluster 2, FSInfo en el sector 1 y las copias del sector de arranque
  y de FSInfo en el 6 y el 7.
- Cada fichero y cada carpeta en clusters seguidos. Los nombres, 8.3 en mayúsculas. Un nombre que no
  cabe así (`system.boot`) lleva además su nombre largo (entradas VFAT de 13 caracteres UTF-16, con
  la suma de comprobación del corto), y el corto es `SYSTEM~1.BOO`.
- Las fechas, fijas, las de helixfs (2026-11-02). Sin etiqueta («NO NAME»), con un número de serie
  aleatorio.

*El volumen de datos* es el que hace hoy `helixfs.py --empty --version 3`, byte a byte, con:
- la raíz (`/home`) del usuario 0 y 0755: nadie que no sea el núcleo hace ni quita nada en ella;
- `/.helix` (0:0, 0755), con `passwd` y `group` (0:0, 0644) y `shadow` (0:0, 0600): donde U2 pone
  las cuentas que no son del disco sellado, y donde A1 guarda los programas aprobados;
- la casa de la primera persona, `/NOMBRE`, vacía, suya y 0700. Su número es el primero libre desde
  1000 en el `/etc/passwd` del sistema sellado (hoy, 1002: 1000 y 1001 son `helix` y `ana`), su
  grupo tiene el mismo, y su intérprete es `/bin/sh`;
- del disco solo se escriben los dos superbloques (el segundo, a ceros), la tabla y los contenidos.
  Lo libre no se toca: helixfs no lo guarda.
- U2 no ha fijado más formato que esos tres ficheros: se usan los de U1 (`kernel/accounts.py`). Si
  U2 cambia algo, cambia `helix-install`.

*La contraseña* pasa por `helix-install` y no se guarda en ningún sitio. La lee de su entrada (o de
la conexión de la app), calcula PBKDF2 con HMAC-SHA256 (RFC 8018 y RFC 2104, código propio, con el
SHA-256 de `helix-user`), 100 000 vueltas y 16 bytes de sal de `/dev/urandom`, como `accounts.py`, y
escribe solo `$helix-pbkdf2-sha256$100000$<sal>$<clave>` en `shadow`. La app la manda a `serve.py`,
y este al servicio, siempre por 127.0.0.1; ninguno la escribe en un registro.

*En el escritorio*, la app «Instalar Hélix» (`ui/install.js` y `ui/serve_install.py`; en `apps.js`
y `serve.py`, solo su registro):
- `GET /install/disks` lee `/dev/helix/disks`; `POST /install` abre la conexión con el servicio y le
  pasa la petición; `GET /install/progress` da las líneas que van llegando. `serve.py` no ejecuta
  nada: habla con el servicio por un socket. Donde no hay `/dev/helix/disks` (el prototipo en
  Windows, Hélix Live), dice que ahí no se puede instalar.
- La app enseña los discos (los del sistema, sin poder elegirlos), pide el nombre, el nombre de
  usuario y la contraseña dos veces, avisa si el disco no está vacío, y luego el progreso. Mientras
  espera: «Pulsa Ctrl+Alt+H para aprobarlo». Al acabar: «Apaga, quita el medio y arranca desde el
  disco».

*Lo que no cambia*: el sello (N11) vale igual en el disco instalado, porque la partición del sistema
es la imagen y el núcleo es el mismo; y sin GPT todo arranca como hoy.

*Fuera de I1*, y se dice:
- instalar en NVMe y AHCI: sus drivers no sirven particiones (y en el PC de Marcos la mejora 14 no
  deja escribir en sus discos);
- discos de sectores de 4096 bytes, y GPT con más de 128 entradas (el driver las da por `gpt`, no de
  Hélix);
- arreglar una GPT primaria rota con su copia: el driver no lee la copia;
- las cuentas de prueba del disco sellado (`helix` y `ana`, con las contraseñas de `accounts.py`)
  siguen en el sistema instalado. Un sistema para alguien de verdad tendrá que hacerse sin ellas;
- elegir el tamaño de las particiones, y dejar otro sistema al lado.

*La prueba* (`kernel/i1.sh`, `i1.py` y `tests_i1.rs`, `ONLY=I1`), escrita ahora y corrida al final:
- **Arranque 1, el medio**: la ESP (con `i1.boot` = 1), `disk.img` sellado, `home.img` y un tercer
  `virtio-blk` vacío de 2 GiB (`serial=helix-destino`); el teclado virtio y QMP, como la persona.
  - Antes de nada, `dd` de BusyBox no puede abrir `/dev/helix/disk/2`: `Permission denied`.
  - `helix-install 2 ...` propone; `i1.py` mira el SHA-256 del disco (el de 2 GiB de ceros), y la
    persona rechaza (Ctrl+Alt+H, R, Esc). `helix-install` acaba con `I1 rejected`, y el disco sigue
    igual (I1.1).
  - Otra vez, y la persona aprueba (Ctrl+Alt+H, A, Esc). Mientras instala, `dd` sigue sin poder
    abrirlo. `helix-install` acaba con `I1 done`.
  - Fuera, `i1.py` lee el disco con su propio código (la GPT con sus CRC32, las tres particiones
    con sus tipos), y como vara de medir, `sgdisk --verify`, `fsck.fat -n` y `mdir`. La partición del
    sistema tiene que ser `disk.img` byte a byte, y la de datos, buena para `helixfs.py --check`,
    con `/.helix/passwd` y la casa de la persona, suya y 0700 (I1.2).
- **Arranque 2**: solo el disco instalado, sin el medio ni `home.img`. Para que el núcleo haga su
  parte, `i1.sh` añade a su ESP, con `mcopy`, el fichero de arranque `i1.boot` (= 2): es lo único
  que cambia del disco instalado. El núcleo encuentra el sistema y los datos por su tipo, el sello
  vale (`fs` sellado sobre la partición, y `VERIFY`), la casa de la persona es suya y 0700, y la
  persona entra con su contraseña (`/dev/helix/login`, que necesita U2). La pantalla de entrada con
  la persona (I1.3) se juzga como la juzgue L1, cuando esté.

**Lo que cambió al construirlo** (2026-11-14), sin tocar los criterios:
- **La partición de datos acaba en un bloque entero de 4 KiB**, no justo en el último sector que se
  puede usar: así helixfs la lee entera, y `helixfs.py --check` también. Lo que sobra son menos de
  8 sectores sin usar.
- Los nombres de las particiones: «Arranque (EFI)», «Hélix: sistema» y «Hélix: datos».
- Los números nuevos de los protocolos: en `block-protocol.rs`, `PROBED` (9) y `LAYOUT` (10), y los
  bits de arranque `PROBE` (1 << 59) y `LAYOUT` (1 << 58), apartados de los de la mejora 14
  (`STICK`, 1 << 60, y `LOG_SAVED`, 8); en `fs-protocol.rs`, `RAW` (43).
- `/dev/helix/disks` dice `written` de un disco en el que el instalador ya escribió: lo que tiene lo
  dijo su driver al empezar, y el núcleo no lee formatos para saber más.
- `helix-install` dice además `I1 image <bytes> <SHA-256>` antes de `I1 done`, y tiene
  `--data-volume`, que hace solo el volumen de datos, para compararlo con el de `helixfs.py`.
- **Algo de `helixfs.py`, visto al comparar con él, y sin arreglar aquí**: en `tree()`, el bucle de
  los ficheros reutiliza el nombre `folders`, así que con `--text` o `--file` los `--folder` no se
  hacen, y aparecen en la raíz las carpetas del último fichero. Con lo que pasa hoy `run.sh`, el disco
  sellado no tiene `/home` (V1 lo da por hecho: el núcleo envía `/home` al volumen de datos por la
  ruta, y por eso no se notó) y tiene una carpeta `/helix` de más. Arreglarlo cambia el disco y el
  sello: es decisión de quien junte las ramas. La comparación de I1 hace el árbol con `--import`.

**Construida en su rama, sin probar todavía en QEMU** (2026-11-14):
- **En el núcleo**: `partitions.rs` (de `storage.rs`) arranca el disco por lo que dice su driver:
  con las particiones de Hélix, el sistema y los datos en el mismo disco, un driver y dos `fs`, y el
  `LAYOUT` otra vez tras cada vuelta a arrancar del driver; sin ellas, como antes, y el segundo
  `virtio-blk` solo es `/home` si tiene helixfs y no tiene GPT. `disks.rs` hace `/dev/helix/disks`,
  `/dev/helix/disk/N`, `/dev/helix/system` y `/dev/helix/loader`, con su hilo. `person.rs` tiene el
  tipo `install` y la A dos veces. `linux.rs`, solo los enganches (`What::Raw`: abrir, leer,
  escribir, `pwrite64`, `fsync`).
- **En el anillo 3**: `kernel/gpt.rs`; `virtio-blk` con `PROBE`, `LAYOUT` y dos clientes; `fs` con
  `RAW`.
- **`helix-install`** (`kernel/helix-install`) y el servicio `instalar` (`kernel/services.d`).
- **En el escritorio**: `ui/install.js`, `ui/serve_install.py`, y su registro en `apps.js` y
  `serve.py`.
- **La prueba**: `tests_i1.rs`, `kernel/i1.sh` e `i1.py`, escritos y sin correr; y
  `kernel/i1-host.sh`, que sí corre en el anfitrión.
- **Compila**: el núcleo (sin sello), el cargador, los programas del anillo 3 y `helix-install`
  para musl, sin avisos; `cargo fmt --check` del espacio de trabajo del núcleo, bien.
- **Lo que corrió en el anfitrión**, todo bien:
  - las 21 pruebas de `helix-install` (GPT y CRC32, con el valor de comprobación; FAT32; el volumen
    de datos; PBKDF2 y HMAC con los vectores de los RFC 4231 y 7914, y la clave de `ana` igual que
    la de `hashlib`; una instalación entera en memoria y su lectura), en Windows y en Linux (musl,
    en un contenedor);
  - `kernel/i1-host.sh` en el contenedor `helix-os-builder`: un disco de 1 GiB hecho por
    `helix-install --image` con un `disk.img` de `helixfs.py` y el `BOOTX64.EFI` de verdad. Lo leen
    bien `helix-install --check` e `i1.py` (la GPT, sus CRC32 y la copia, las tres particiones por
    su tipo, el sistema byte a byte, la casa 1002:1002 0700 y `/.helix` del usuario 0); `sgdisk
    --verify` no encuentra problemas (solo avisa de que el sistema y los datos no acaban en un
    múltiplo de 2048 sectores); `fsck.fat -n` da la ESP por buena, FAT32; `mtools` saca el cargador
    byte a byte y lee `system.boot` por su nombre largo; y el volumen de datos solo es, byte a byte,
    el que hace `helixfs.py --empty --version 3` del mismo árbol;
  - `ui/test/install_test.py --browser`: `serve.py` con una lista de discos de prueba y un servicio
    de mentira, y la app en Edge sin pantalla, hasta «Apaga, quita el medio y arranca desde el
    disco»; y la prueba del hito H (`ui/test/desktop_test.py`), 8 de 8 con la app nueva.
- **Lo que falta**:
  - correr `ONLY=I1` (QEMU), y antes `run.sh`: compilar `helix-install`, ponerlo en el disco
    sellado, poner la copia del cargador en `\HELIX\PROGRAMS\BOOTX64.EFI`, y llamar a `i1.sh`;
  - con el driver y `storage.rs` cambiados para todos los arranques, volver a pasar N5 (con su
    prueba propia y el driver parado a mitad), la cadena de la mejora 7, la de la mejora 8, M11, V1,
    U1 y A1;
  - de otras piezas: el fichero de arranque del sistema (`system.boot`, de B1), que el hilo de la
    entrada lea las cuentas de `/home/.helix` (U2), y cómo se juzga la pantalla de entrada (L1);
  - instalar en NVMe y AHCI.
- **Riesgos que se ven ya**: el driver nuevo corre en todos los arranques (el sondeo de 34 sectores
  antes de la prueba propia); el hilo `disks` y el arranque del sistema esperan como mucho 10 s a
  cada driver que no contesta; y si un driver de un disco libre se para a mitad de una escritura, esa
  llamada da `EIO` y la siguiente lo arranca otra vez.

**Probada en QEMU** (2026-11-21, `ONLY=I1 RUNS=0`, `tanda4` en `61b8c37`; no es la tanda): pasa
entera. I1.1: sin la persona, el disco libre sigue igual (su SHA-256 antes y después) y otro proceso
no lo abre; I1.2: aprobada, `helix-install` escribe la tabla, el ESP, el sistema y el volumen de
datos, y en el anfitrión la partición del sistema es `disk.img` byte a byte, `sgdisk --verify` y
`fsck.fat -n` no ven nada, el cargador es el del medio y el volumen de datos tiene la casa de marcos
(1002, 0700) y sus cuentas; I1.3: del disco instalado solo, las particiones por su tipo, el sello
vale (VERIFY entero), y la pantalla de entrada enseña a marcos («greeter: people helix (Hélix), ana
(Ana), marcos (Marcos)»); I1.4: `marcos` entra con la contraseña dada al instalador. El disco
sellado, igual tras los dos arranques. Lo que hubo que cambiar antes:
- **Cómo se juzga la pantalla de entrada.** `i1.sh` llamaba a `l1.py persons`, que L1 nunca tuvo. Se
  juzga en el arranque como L1.1: la línea de la pantalla de entrada con sus personas, en el registro
  de las sesiones (la foto queda para verla).
- **El segundo arranque arranca el sistema con su escritorio**, como el arranque del sistema (las
  cuentas, las consolas de la cuenta del sistema y el gestor con su escritorio): con
  `system::start` solo no había pantalla de entrada. Y con 2 GiB, como B1 y L1 (es WebKit).

En la pasada final (2026-11-21, `426cacc`, con `tanda5` entera), I1 pasó entera otra vez. No cuenta:
falta su tanda.

## H1 · Sonido en un PC: Intel HD Audio

D4 suena por `virtio-snd`, que solo existe en máquinas virtuales. Los PC tienen Intel HD Audio.

**Diseño** (fijado el 2026-11-14, antes de construirlo):
- **El driver `hda`**, en el anillo 3 como `virtio-snd`. Desde la especificación de Intel (High
  Definition Audio 1.0a), con código propio:
  - la controladora: CORB y RIRB, los descriptores de flujo y la lista de búferes;
  - los códecs: recorre sus nodos y busca un camino de un convertidor a la salida de línea, al
    altavoz o a los auriculares.
- **Debajo del servidor de D4**, en el sitio de `virtio-snd`: el mismo `/dev/snd/pcmC0D0p` y las
  mismas llamadas de ALSA.
- **QEMU**: `intel-hda` con `hda-output`, y la salida a un WAV. El códec Realtek del PC de Marcos no
  se prueba aquí, y se dice.

**Prueba** (`kernel/h1.sh`):

| # | Criterio |
|---|---|
| H1.1 | **Suena exacto.** Un WAV por `helix-play` en `intel-hda`: el WAV que graba QEMU tiene las mismas muestras |
| H1.2 | **Como Linux.** El `snd-hda-intel` de Ubuntu, en la misma máquina, con `aplay`: la misma grabación |
| H1.3 | **D4, igual.** D4 sigue pasando con `virtio-snd` |

**Diseño detallado** (2026-11-14, antes de construirlo):
- **Dónde va.** El driver es `kernel/helix-user/src/bin/hda.rs`. Lo que no toca el hardware va
  aparte, en `hda/codec.rs`: cómo se escribe cada verbo, el formato de un flujo, el grafo de un
  códec y la búsqueda del camino. Ese fichero se compila también en el anfitrión, con sus pruebas
  (`hda/tests.rs`, con `rustc --test`), sin QEMU. Todo sale de la especificación 1.0a de Intel: ni
  el `snd-hda-intel` de Linux ni sus tablas de códecs, ni el código de QEMU.
- **Con el núcleo, lo de D4, sin cambiar el protocolo** (`sound-protocol.rs`): las mismas páginas
  compartidas (la de control y 64 KiB de búfer), `READY`, las órdenes (`SET_PARAMS`, `PREPARE`,
  `START`, `STOP`) con su `DONE`, y `PLAYED`. El driver dice lo que puede su convertidor con los
  números de virtio, que son los que entiende el núcleo: S16_LE siempre, S32_LE si el convertidor
  sabe 32 bits; las frecuencias de la lista de HD Audio que el formato de flujo puede escribir (de
  8000 a 192000 Hz); y 2 canales. Así `sound.rs`, `/dev/snd/pcmC0D0p`, `helix-sound` y `helix-play`
  no cambian.
- **La controladora** (capítulos 3 y 4 de la especificación). Con el registro de la BAR 0 (16 KiB):
  - para todos los flujos (`RUN` a 0), el CORB y el RIRB, y la resetea (`CRST` a 0 y luego a 1).
    Pide sus páginas de DMA después de pararla, como los demás drivers. Espera 1 ms (la
    especificación pide 521 µs) y lee en `STATESTS` qué códecs hay;
  - el CORB y el RIRB, del tamaño más grande que acepte (256 entradas), en una página: los verbos
    van uno a uno, y la respuesta se espera mirando `RIRBWP`. Sin interrupciones (`INTCTL` a 0): se
    sondea, como en los demás drivers. Una respuesta no solicitada se salta;
  - el flujo de salida es el primer descriptor de salida, que van detrás de los de entrada
    (`GCAP`); si no hay, el primero bidireccional, con `DIR`. Su número de flujo es el 1;
  - si `GCAP` dice que no sabe direcciones de 64 bits, todas sus páginas tienen que estar por
    debajo de 4 GiB, o se para y lo dice.
- **Los códecs** (capítulo 7). De cada uno, el nodo raíz da sus grupos de funciones; se usa el de
  audio. Se pone en D0 y se leen sus nodos: qué es cada uno (`Audio Widget Capabilities`), de los
  pines sus capacidades y su configuración por defecto (`GET_CONFIG_DEFAULT`), las listas de
  conexiones (forma corta y larga, con rangos), las capacidades de los amplificadores (las del nodo
  si las tiene, si no las del grupo) y los formatos de los convertidores (igual).
- **El camino**:
  - los pines candidatos: que puedan sacar sonido, conectados a algo (no «sin conexión física»), y
    de salida de línea, altavoz o auriculares, en ese orden; dentro de cada clase, por asociación,
    secuencia y número de nodo, y los códecs por su dirección;
  - de cada pin, por orden, una búsqueda en anchura por sus conexiones, a través de mezcladores y
    selectores, hasta un convertidor de salida que no sea digital (HDMI, S/PDIF). Hasta 5 saltos.
    El primer camino que encuentra es el que usa;
  - en el camino: cada nodo que lo permite, a D0; los selectores, y los pines con más de una
    conexión, eligen la entrada del camino (`SET_CONNECTION_SELECT`); los amplificadores de salida,
    sin silenciar y a 0 dB (su `offset`); en un mezclador, la entrada del camino a 0 dB y las demás
    silenciadas; el pin, con la salida activa (`OUT`, y `H-Phn` si son auriculares y el pin lo
    sabe), y `EAPD` si lo tiene. El volumen no es del driver: lo pone R2/S2 en `helix-sound`.
- **El flujo**:
  - `SET_PARAMS` guarda los tamaños y el formato: `SDnFMT` y el del convertidor son los mismos 16
    bits (tipo PCM, base de 48 o 44,1 kHz, multiplicador, divisor, bits y canales menos uno);
  - `PREPARE`: para el flujo y lo resetea (`SRST`), pone a cero el búfer, y escribe la lista de
    búferes (BDL): una entrada por cada trozo de página del búfer, que nunca cruza una página. La
    especificación pide al menos dos; si el búfer cabe en una página, la primera se parte en dos
    por un múltiplo de 128 bytes. `CBL` es el tamaño del búfer y `LVI` la última entrada. Al
    convertidor, su formato y el flujo 1, canal 0;
  - `START` pone `RUN`; `STOP` lo quita y espera a leerlo a 0.
- **Qué ha sonado**. HD Audio no espera a que le den periodos, como virtio: su DMA da vueltas al
  búfer sin parar. Por eso:
  - el driver lee `SDnLPIB` cada vez que mira (cada 8 tics, unos 4 ms) y lleva la cuenta de bytes
    tocados desde el `PREPARE`, con las vueltas. Si entre dos miradas pasó tanto tiempo que pudo
    dar una vuelta entera, añade las que dice el reloj (1907 tics por segundo), redondeadas, solo
    si pasó más de medio búfer;
  - antes de decírselo al núcleo, pone a cero lo que el DMA ya tocó. Si el DMA pasa de lo escrito,
    toca silencio, nunca muestras viejas;
  - manda `PLAYED` cada vez que la cuenta cruza el final de un periodo.
- **En el núcleo**, cambios pequeños:
  - `sound.rs`: busca primero `virtio-sound`, y si no está, una controladora de clase 04, subclase
    03 (HD Audio, de quien sea), y arranca `hda`. `rogue` usa la misma. `INFO` dice el nombre del
    driver que hay (`virtio-snd` sigue diciendo lo mismo, y D4 compara esa línea con Linux);
  - lo tocado, que el núcleo recortaba a lo dado (`GIVEN`), se recorta al mayor de lo dado y lo
    escrito. Con virtio no cambia nada (el dispositivo nunca toca más de lo dado); con HD Audio, un
    DMA que alcanza lo escrito es un *xrun*, como lo trata ALSA;
  - `programs.rs` lleva `hda`.
- **Fuera de H1**: grabar, saber qué hay enchufado (las respuestas no solicitadas de los pines),
  HDMI y S/PDIF, más de dos canales, 20 y 24 bits, el búfer de posiciones por DMA (basta `LPIB`),
  las interrupciones, el ahorro de energía, y los ajustes propios de cada fabricante. Si hay
  `virtio-sound` y HD Audio a la vez, solo `virtio-sound`.
- **La prueba, en detalle** (`kernel/h1.sh`, `h1.py`, `h1-init.sh` y `tests_h1.rs`, como D4):
  - QEMU con `-device intel-hda -device hda-output,audiodev=snd0,mixer=off` y el WAV a 48000 Hz,
    estéreo y 16 bits. `mixer=off` porque con el mezclador de QEMU los amplificadores del códec
    pasan a ser un volumen de QEMU, y cuánto escala a 0 dB lo decide QEMU, no la especificación:
    sin él, las muestras salen como entran. Los verbos de los amplificadores se prueban en el
    anfitrión;
  - Hélix (el fichero de arranque `h1.boot`): un `hda` que toca el byte de después de sus
    registros, parado; el driver, en el anillo 3, listo; `linux-check sonido`, que en HD Audio
    tiene que escribir su señal, vaciarla con `DRAIN` y dar `EPIPE` tras quedarse sin nada; y
    `helix-sound` con un `helix-play` de `/tmp/h1.wav`, que hace `linux-check onda h1`: la señal
    `a` de D4 y medio segundo de silencio detrás, para que lo que QEMU tenga aún dentro al parar el
    flujo caiga en silencio y no en la señal;
  - Linux: el 6.8 de Ubuntu con `snd-hda-intel`, `snd-hda-codec-generic` y lo que necesitan (de
    `linux-modules-extra`, como D4), y `aplay -D hw:0,0` de `alsa-utils` con su `libasound` y su
    configuración (los paquetes de Ubuntu 24.04, con su SHA-256 fijado) y la glibc de N6, sobre el
    mismo `/tmp/h1.wav`;
  - `h1.py`, en cada WAV: la señal entera, muestra a muestra y seguida, y fuera de ella solo ceros.
    En el de Hélix, antes, la señal de `linux-check sonido`: sus muestras no cero, en orden, tienen
    que ser el principio de esa señal (nada ajeno, nada viejo); cuánta hay se dice, pero no cuenta
    para H1.1. Como las dos señales nunca tienen un cero, las muestras no cero en orden dicen todo
    lo que sonó.

**Construida en su rama, sin probar todavía en QEMU** (2026-11-14):
- El driver es `kernel/helix-user/src/bin/hda.rs`, y su parte sin hardware `hda/codec.rs`, con sus
  pruebas en `hda/tests.rs`. En el núcleo, `sound.rs` (la tarjeta: `virtio-sound` y si no, clase
  04/03; `rogue`; el nombre de `INFO`; lo tocado recortado al mayor de lo dado y lo escrito),
  `programs.rs` (`hda`), y la prueba de arranque `tests_h1.rs`. La prueba de fuera es
  `kernel/h1.sh`, `h1.py` y `h1-init.sh`, y `linux-check onda h1` hace el fichero.
- Compila todo lo que toca: `helix-user` (con `hda`), el núcleo con él dentro, y `linux-check` y
  `helix-sound` para musl. `cargo fmt --check` del núcleo, limpio.
- Probado en el anfitrión, sin QEMU:
  - las 15 pruebas de `hda/tests.rs`
    (`rustc --edition 2024 --test kernel/helix-user/src/bin/hda/tests.rs`): los verbos bit a bit,
    el formato de flujo en las dos direcciones (de 8000 a 192000 Hz, y lo que no se puede decir),
    lo que se ofrece al núcleo, las listas de conexiones (cortas, largas y con rangos), el camino
    en un códec como el de QEMU (con y sin amplificador), en uno con forma de Realtek de
    sobremesa (la salida de línea trasera por su mezclador, y sin ella los auriculares), en uno
    con solo auriculares conectados, en uno con un selector, solo HDMI, y varios códecs; la BDL
    (nunca cruza una página, siempre dos entradas); y la cuenta de lo que pasó el DMA, con vueltas
    perdidas y con el reloj un 10 % desviado. Pasaron las 15;
  - `h1.py` con WAV hechos a mano: acepta la señal entera rodeada de ceros, y la de
    `linux-check sonido` cortada o con su final más tarde; rechaza muestras viejas antes o después,
    un hueco, la señal corta, y en el de Linux algo más que la señal. Los 11 casos, como se
    esperaba;
  - `linux-check onda h1` en un contenedor: 168000 muestras, la señal `a` y 24000 de ceros;
  - `h1.sh` entero con un QEMU de mentira (que no arranca nada), en el contenedor de siempre: saca
    y comprueba los seis módulos de `linux-modules-extra`, hace el `initramfs`, y dentro (con
    `chroot`) `aplay --version` arranca con su `libasound` y la glibc, `aplay -L` lee su
    configuración, y sin tarjeta dice que no hay la 0. Los tres paquetes de ALSA se bajan del
    archivo de Ubuntu con su SHA-256.
- Falta todo lo que necesita arrancar: H1.1, H1.2, y H1.3 (`ONLY=D4`, sin cambiar). `run.sh` aún
  no tiene `ONLY=H1` (lo añade quien junta las ramas).
- Lo que puede fallar al arrancar, dicho antes:
  - no se ha visto ni un registro de una controladora de verdad: el orden del reinicio, los
    punteros del CORB y el RIRB, y el `SRST` del flujo salen de la especificación, con esperas que
    acaban aunque la controladora no conteste como dice;
  - QEMU sigue su reloj virtual y el núcleo sus tics: si el DMA de QEMU fuera más despacio que lo
    nominal mientras el driver no mira medio búfer, la corrección por el reloj contaría una vuelta
    de más;
  - en el PC de Marcos (Z390, Realtek ALC1220) no se ha probado nada. Sale por la salida de línea
    de atrás si la BIOS la marca así; los auriculares de delante no suenan mientras haya salida de
    línea (no se mira qué está enchufado). Linux, en los Intel desde Skylake, toca en el espacio
    de configuración PCI un bit de reloj alrededor del reinicio y la clase de tráfico (`TCSEL`), y
    el driver del anillo 3 no puede escribir ahí: si el códec no aparece, es lo primero que mirar.
    Algunos ALC1220 necesitan además ajustes propios del fabricante, que H1 deja fuera.

**Probada en QEMU** (`ONLY=H1 RUNS=0`, y `ONLY=D4` para H1.3; no es la tanda). Pasó entera en la
primera cadena del 2026-11-14 (`ab99d23`): H1.1 y H1.2, muestra a muestra, el WAV de Hélix y el de
Linux con `snd-hda-intel` y `aplay`; H1.3, D4 sigue pasando. Antes hubo que arreglar dos cosas del
driver:
- **El RIRB con `RINTCTL`** (`b0c205e`): el `intel-hda` de QEMU cuenta las respuestas hasta
  `RINTCNT` y para el CORB ahí; la cuenta vuelve a empezar solo cuando la marca de respuesta de
  `RIRBSTS` pasa de puesta a borrada, y solo se pone con `RINTCTL`. El driver no usa interrupciones y
  lo tenía apagado: leía el fabricante del códec y luego nada. Ahora `RINTCTL` va encendido e
  `INTCTL` a 0 (no llega ninguna interrupción).
- **Una vuelta del búfer contada de más** (`ab99d23`): faltaban 2048 muestras del fichero. La
  corrección por el reloj contaba una vuelta del búfer circular cuando el reloj iba medio búfer por
  delante de `LPIB`, y bajo emulación el reloj de QEMU y el del núcleo se separan eso. En menos del
  tiempo de un búfer entero el DMA no puede dar una vuelta sin verse: ahora cuenta solo desde ahí.

**Lo que no se sabe todavía: con el PC cargado, falla a veces.** De cuatro pasadas, en dos el WAV de
Hélix no tenía el fichero entero: en la cadena de regresión del 2026-11-21, con los siete agentes de
la quinta tanda compilando, y en la primera de la pasada final (`426cacc`, «whole and in order (from
frame 97516): no»). En la segunda (`addff10`), sin tocar nada, entero. No se ha buscado qué muestras
faltan ni por qué; lo primero que mirar es la misma cuenta de vueltas, con el reloj aún más separado.
S2.1, con `virtio-snd`, falló una vez igual.
