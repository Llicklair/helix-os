# Hélix como sistema: del arranque al escritorio

Un sistema operativo resuelve muchas más cosas que vigilar procesos. Este documento las
recorre todas y dice, para cada una:

- qué pide el whitepaper;
- qué hay hoy;
- cuál es el siguiente paso.

Va por delante del orden de fases: la puerta 1 no está cruzada, y Marcos decidió el
2026-11-01 avanzar a la vez en el sistema. Por eso el primer hito usa la vía de la fase 1:
**Hélix sobre un núcleo Linux**, hasta que exista el núcleo propio (fases 2 y 3).

## Lo que hay que resolver

| Pieza | Qué pide el whitepaper | Hoy | Siguiente paso |
|---|---|---|---|
| **Firmware y arranque** | Arranque verificado: cadena de confianza del firmware a cada componente, con firmas que el propio usuario puede comprobar | **Hitos K y L cumplidos**: Secure Boot con solo las claves de la persona; systemd-boot y una UKI por ranura, firmados; lo que no firmó, no arranca. Desde el L, también la ranura: cada bloque que se lee se comprueba contra la raíz de hashes que lleva la UKI (dm-verity). Desde el M, systemd-boot 259: una UKI que el firmware rechaza también cuenta como intento fallido | El arranque medido con el TPM |
| **Núcleo** | Microkernel en Rust, seguridad por capacidades (fases 2 y 3) | El sistema inmune corre sobre Linux y su motor ya es `no_std` | El hito A usa el núcleo de Ubuntu (con BTF y el LSM BPF activado por la línea de arranque). El núcleo propio llega en la fase 2, con la puerta 1 cruzada |
| **Arranque del espacio de usuario (init)** | «Nada oculto: ningún servicio arranca sin que algo lo pida», «mínimo por defecto» | — | systemd por ahora. helix es su propia unidad, con un subárbol de cgroups **delegado** (`Delegate=yes`), así que no choca con systemd (`docs/despliegue.md`) |
| **Sistema inmune desde el arranque** | La capa inmune es parte del sistema, no un añadido | **Hito A cumplido**: helix arranca con el sistema y bloquea en el kernel desde el primer momento | Aprender en la propia máquina en el primer arranque: un perfil traído de fuera congela el servicio al arrancar |
| **Instalador** | — | **Hito B cumplido**: `helix-install` desde Hélix Live, probado en una máquina virtual | Un asistente gráfico para elegir el disco; cifrado |
| **Discos y sistema de ficheros** | Sistema base **inmutable** de solo lectura | ext4. Desde el hito J, dos ranuras del sistema (A y B) y Datos aparte, con lo de la persona. **Desde el hito L, cada ranura es de solo lectura y verificada** (dm-verity); `/etc` y `/var` van en memoria y vuelven a la imagen en cada arranque | Una imagen más pequeña (EROFS) y Datos cifrado (LUKS2 atado al TPM) |
| **Actualizaciones** | Atómicas, con reversión automática si fallan | **Hito J cumplido**: `helix-update` escribe la versión nueva en la ranura que no está en uso, con 3 intentos, y si no arranca bien el equipo vuelve solo a la anterior, sin perder nada de la persona. Desde el hito K, firmadas por la persona (`SHA256SUMS` y la UKI). Desde el M, cada arranque cuenta, y una UKI rechazada también deja paso a la otra ranura | Volver a la versión anterior a mano, desde «Acerca de este equipo» |
| **Configuración** | El estado del sistema se describe de forma declarativa; todo cambio se puede deshacer | La composición declarativa del escritorio, con historial (`ui/`) | Una composición del sistema entero (servicios, políticas, capacidades) con el mismo historial |
| **Usuarios y permisos** | Sin root todopoderoso: cada proceso nace sin permisos y recibe las capacidades que su manifiesto declara y el usuario aprueba | Capacidades de las apps de la shell (prototipo) y la ley de helix (LSM BPF) | Manifiestos de capacidades para los servicios, aplicados por la ley en el kernel |
| **Primer arranque** | — | **Hito I cumplido**: un asistente pregunta el teclado, la zona horaria, el nombre y la contraseña, lo aplica en el equipo y explica lo que aprende el sistema inmune (hito C) | El idioma (el escritorio solo está en español) y el cifrado del disco |
| **Red** | Cero telemetría: nada sale sin una acción explícita | La shell lo impone por CSP; helix no tiene red (R9) | La imagen arranca sin red: ni hora por NTP ni actualizaciones automáticas sin pedirlo |
| **Gráficos y escritorio** | Entorno gráfico propio y ligero (perfil local) | La shell, en el navegador | Una sesión gráfica mínima que arranque directamente en la shell (un compositor Wayland en modo quiosco) |
| **Controladores** | Drivers como procesos aislados, reiniciables (núcleo propio) | Los de Linux | Hasta el núcleo propio, los de Linux, igual que el whitepaper propone para la compatibilidad |
| **Compatibilidad** | POSIX, binarios de Linux, OCI, WebAssembly | — | Llega con el núcleo propio; hoy todo es Linux |
| **Recuperación** | Todo es reversible | La ranura anterior (hito J): una versión que no arranca bien, o con un byte cambiado (hito L), deja paso sola a la que funcionaba. **Hito M cumplido**: también la que ya arrancó bien, y con las dos rotas arranca un rescate firmado, desde la memoria, que dice qué pasa en cada ranura y escribe una versión comprobada desde un disco de actualización, sin tocar Datos | Un rescate que se actualice con el sistema |
| **Auditoría** | Registro encadenado que no se puede borrar sin dejar rastro | `helix-audit` | Que el registro sobreviva a reinicios y que su cabeza quede anclada fuera del disco (TPM o papel) |

## Hito A · Hélix Live arranca y vigila desde el arranque (fijado el 2026-11-01, antes de construirlo)

Una imagen de disco UEFI (`os/`) con:

- Ubuntu 24.04 mínimo y su núcleo;
- helix, helix-sensor y helix-enforcer;
- un servicio vigilado, el mismo servicio web del laboratorio.

Al arrancar:

1. helix se configura en su subárbol de cgroups delegado y mete el servicio en `watched`.
2. Lanza `helix watch` con la ley y el bloqueo en el kernel.
3. Una autoprueba deja el resultado en la consola serie.

**Criterios**, en una máquina virtual con QEMU y OVMF, sin red:

| # | Criterio |
|---|---|
| A1 | La imagen arranca por UEFI hasta el espacio de usuario |
| A2 | helix arranca con el sistema, y el sensor y el enforcer quedan listos (`READY`), con un núcleo distinto del de WSL2: CO-RE de verdad |
| A3 | La autoprueba de arranque: dentro de `watched`, leer `/etc/shadow` se bloquea (`EPERM`) y queda en la auditoría; fuera, se lee |
| A4 | En la consola, `helix top` muestra el sistema inmune en marcha |

**Resultado**: cumplido, los cuatro criterios. Lo comprueba `bash os/os.sh`, y los brutos
están en [`evidence/hito-a/`](evidence/hito-a/).

| # | Resultado |
|---|---|
| A1 | ✓ Arranca por UEFI (OVMF) hasta el espacio de usuario en unos 70 s, con la máquina emulada por software (Docker en Windows 10 no tiene KVM) |
| A2 | ✓ helix arranca con el sistema sobre el núcleo **6.8.0-147-generic** de Ubuntu: «watching (sensor helix-sensor); 6 policy rules (5 blocked in the kernel)». Es la primera vez fuera del 6.18 de WSL2 |
| A3 | ✓ Dentro de `watched`, `/etc/shadow` **bloqueado**; fuera, se lee; queda en la auditoría; el sensor ve llamadas |
| A4 | ✓ La primera consola abre en `helix top` (captura en `tty1.png`) |

**Lo que destapó**:

1. **El enforcer no cargaba en Linux 6.8.**
   - El verificador rechazaba el bucle de las reglas como «infinite loop»: un contador de
     32 bits guardado en la pila pierde su cota en verificadores anteriores.
   - Arreglo: un contador de 64 bits y una copia de 32 bits como clave del mapa.
   - En WSL2 (6.18) no se veía, porque su verificador es más listo. Solo arrancar en otro
     núcleo lo podía encontrar.
2. **El actuador daba por hecho la jerarquía de cgroups del laboratorio**, y revertir una
   medida fuera de ella habría devuelto el proceso a una ruta que no existe. Arreglo: lee
   el montaje real de cgroup2 en `/proc/mounts`.
3. **Un falso positivo que los criterios no miden.** Unos 30 s después de arrancar, el
   motor llevó el servicio vigilado (python3) a aislar, con 7,1 bits/llamada.
   - El perfil que lleva la imagen se aprendió en el laboratorio, donde el servicio ya
     estaba en marcha al empezar el aprendizaje: su arranque (los `import` de Python)
     nunca fue parte de «lo propio».
   - Es la razón práctica del asistente de primer arranque: **cada máquina tiene que
     aprender lo suyo**, incluido cómo arrancan sus servicios. Es el siguiente paso, y sin
     él Hélix Live no es usable tal cual.

## Hito B · instalar desde el arranque (después del A)

`helix-install <disco>`, desde Hélix Live, hace esto:

1. Particiona en GPT: una ESP y la raíz.
2. Formatea y copia el sistema.
3. Instala systemd-boot con una entrada que apunta a la raíz por su PARTUUID.

**Criterio**: la máquina virtual arranca **solo** desde el disco instalado, y A2–A4 se
siguen cumpliendo.

**Resultado**: cumplido. Lo comprueba `INSTALL=1 bash os/os.sh`, y los brutos están en
[`evidence/hito-b/`](evidence/hito-b/).

1. Hélix Live arranca con un segundo disco vacío y la credencial `helix.install=/dev/vdb`,
   que le llega por SMBIOS.
2. `helix-install` particiona, formatea, copia el sistema y pone systemd-boot, y la
   máquina se apaga sola.
3. Arrancada **solo** desde el disco instalado, la autoprueba vuelve a pasar: bloqueado
   dentro, permitido fuera, en la auditoría. `helix top` está en la consola.

Fuera de la prueba automática, `helix-install /dev/<disco>` pide escribir `YES` y se niega
a tocar el disco del que ha arrancado. Lo que aún no hace:

- cifrado;
- raíz de solo lectura;
- ranuras A/B;
- elegir el disco desde un asistente.

## Hito C · aprender en la propia máquina (fijado el 2026-11-01, antes de construirlo)

El hito A destapó que un perfil traído de fuera congela el servicio al arrancar. En el
**primer arranque**, Hélix Live aprende lo propio de esa máquina:

1. Durante `LEARN_SECS` (120 s por omisión, en `/etc/helix/helix.conf`) captura con el
   sensor. La ley sigue bloqueando en el kernel todo ese tiempo: no necesita aprender.
2. El sensor se engancha **antes** de arrancar el servicio, para que su arranque forme
   parte de lo propio.
3. Aprende y empieza a vigilar. En cada arranque posterior vigila directamente con lo
   aprendido, y el servicio vuelve a arrancar después del sensor, igual que cuando aprendió.

Para la prueba, la imagen lleva un generador de tráfico normal hacia el servicio, que hace
de los usuarios.

| # | Criterio (máquina virtual, sin red) |
|---|---|
| C1 | Primer arranque: aprende y después vigila. La autoprueba de A3 pasa |
| C2 | 300 s de vigilancia con tráfico normal tras la autoprueba: 0 procesos legítimos en limitar o más |
| C3 | Segundo arranque del mismo disco: no vuelve a aprender, y C1 (autoprueba) y C2 se cumplen |

**Primera pasada (2026-11-01): no cumplido.** Los brutos están en
[`evidence/hito-c/primera-pasada/`](evidence/hito-c/primera-pasada/). La prueba automática
dijo `pass` en los dos arranques, y era falso:

1. **El servicio quedó aislado al arrancar, en los dos arranques.** python3 (el servicio
   vigilado) pasó de vigilar a limitar (2,3 bits/llamada) y a aislar (4,3) nada más
   empezar la vigilancia. Es el mismo falso positivo del hito A, el que este hito tenía que
   quitar.
2. **Causa: el arranque del servicio nunca se aprendió.**
   - `start.sh` esperaba 5 s fijos entre lanzar la captura y lanzar el servicio.
   - En la máquina emulada, cargar el enforcer y el sensor tardó más: la captura empieza
     con `A 316 python3`, un proceso **que ya estaba en marcha**, sin su `exec` ni sus
     `import`.
   - Por eso el paso 2 de arriba no se cumplía.
3. **La comprobación no lo vio.**
   - `quietcheck` solo contaba las escaladas posteriores a la autoprueba, y el servicio ya
     estaba congelado antes.
   - Con el servicio congelado, los 300 s fueron tranquilos por fuerza: el contador del
     vigilante se quedó en 336 llamadas en todo el arranque.
   - C2 dice «0 procesos legítimos en limitar o más», y python3 estuvo en aislar todo ese
     tiempo: **C2 no se cumplió en ninguno de los dos arranques**, ni por tanto C3.

**Arreglos** (sin tocar los criterios):

- `helix capture --ready FILE` crea el fichero cuando el sensor ya está enganchado, y
  `start.sh` espera a que exista para lanzar el servicio.
- `quietcheck` cuenta todo proceso legítimo que haya llegado a limitar o más **desde el
  arranque**. Excluye solo el atacante de la autoprueba, cuyo pid deja ella misma.
- `quietcheck` exige además que el vigilante vea al menos 1000 llamadas en la ventana:
  un servicio congelado también está «en calma».

**Segunda pasada (2026-11-01, con los arreglos y el escritorio del hito D): cumplido**, los
tres criterios. Lo comprueba `bash os/os.sh`, y los brutos están en
[`evidence/hito-c/`](evidence/hito-c/).

| # | Arranque 1 (aprende) | Arranque 2 (mismo disco) |
|---|---|---|
| C1 | ✓ Aprende 692 trazas, 3 linajes y 3 programas, y después vigila. La autoprueba pasa | ✓ No vuelve a aprender. La autoprueba pasa |
| C2 | ✓ 0 procesos legítimos en limitar o más desde el arranque; 161 516 llamadas en los 300 s | ✓ 0; 143 648 llamadas |
| C3 | — | ✓ |

- El vigilante ve **4156 llamadas al hacer la autoprueba**, frente a las 336 de la primera
  pasada en todo el arranque: el servicio arranca y trabaja.
- Lo aprendido incluye el linaje que faltaba, el del servicio al arrancar (3 linajes en
  vez de 2).
- Por debajo del umbral de C2 queda una cosa: en el arranque 2, el servicio (python3) llega
  a **vigilar** al arrancar. No lo frena, pero tampoco está del todo dentro de lo propio:
  un solo arranque aprendido es poca muestra de cómo arranca.

## Hito D · arrancar en el escritorio de Hélix (después del C)

El arranque gráfico abre directamente la shell de `ui/` en una sesión de quiosco, sin
gestor de sesiones, conectada al sistema inmune de esa máquina.

| # | Criterio |
|---|---|
| D1 | La máquina arranca en el escritorio de Hélix, y una captura de pantalla lo muestra |
| D2 | El escritorio muestra en directo el sistema inmune de esa máquina |
| D3 | La sesión no sale de la máquina: la shell solo habla con 127.0.0.1 |

La velocidad en la máquina emulada no dice nada de la de un equipo real.

**Cómo está hecho**:

- `helix-shell.service` sirve `ui/` en 127.0.0.1:8090 con un usuario propio
  (`DynamicUser`). Solo lee lo que escribe `helix watch` (su estado en `/run/helix` y la
  auditoría) y guarda la composición que cambies en `/var/lib/helix-ui`. El kernel le
  prohíbe cualquier dirección que no sea loopback (`IPAddressDeny=any`), no solo la
  dirección en la que escucha.
- `helix-desktop.service` arranca en tty1, como el usuario `helix` y sin contraseña ni
  gestor de sesiones, cage, un compositor Wayland de quiosco. Dentro corre una sola ventana
  a pantalla completa con WebKitGTK (`desktop/kiosk.py`). La pantalla y el teclado se los
  da **seatd**, un gestor de asiento mínimo que corre como root. Todo se dibuja en la CPU
  (simpledrm sobre el framebuffer del firmware), así que no hace falta GPU.
- El primer intento usó una sesión de logind, y cage no arrancaba: en systemd 255, logind
  solo deja activar una sesión a un usuario que no es root si polkit lo autoriza (acción
  `org.freedesktop.login1.chvt`; solo se libra quien tiene `CAP_SYS_ADMIN`, según
  `src/login/logind-polkit.c`), y la imagen no lleva polkit. seatd es la pieza más pequeña
  que resuelve lo mismo.
- Mientras el primer arranque aprende, el escritorio lo dice: cuánto lleva y qué viene
  después. Al terminar, avisa de lo aprendido, y Seguridad lo muestra («Lo propio de este
  equipo»). `start.sh` lo anuncia en `/run/helix/learning.json`.
- La ventana se niega a navegar fuera de 127.0.0.1:8090 y a abrir ventanas nuevas. La
  propia página prohíbe por CSP cualquier petición fuera.
- `helix top` pasa a la segunda consola (Ctrl+Alt+F2).
- En la imagen de prueba, `helix-desktopcheck.service` comprueba D2 y D3 desde dentro y
  `boot-test.sh` hace la captura de D1. Para D3, la página intenta una vez llegar a una
  dirección de documentación (198.51.100.7, RFC 5737): primero con `fetch` y después
  navegando. Además se miran los sockets abiertos de la sesión.
- `os/kiosk-try.sh` prueba la sesión sin máquina virtual: cage en una salida sin pantalla,
  dentro de un contenedor.

**Resultado (2026-11-01): cumplido**, los tres criterios y en los dos arranques. Lo
comprueba `bash os/os.sh`, y las capturas están en [`evidence/hito-d/`](evidence/hito-d/).

| # | Resultado |
|---|---|
| D1 | ✓ La máquina arranca en el escritorio, con Seguridad abierta (`boot1/tty1.png`, `boot2/tty1.png`). `helix top` está en tty2 (`tty2.png`) |
| D2 | ✓ Muestra el sistema inmune de esa máquina y se actualiza: «Todo en calma · He revisado 18 mil llamadas y he bloqueado 1 intento», el bloqueo de su propia autoprueba |
| D3 | ✓ La petición de la página a 198.51.100.7 la rechaza su CSP, la navegación la rechaza la sesión, y la sesión no tiene sockets fuera de la máquina |

Para llegar aquí hizo falta cambiar logind por seatd (arriba). D3 se mide en una máquina
sin red: la prueba demuestra que las dos barreras actúan, no que no haya otra salida.

## Hito E · instalar programas de Linux, Windows y macOS (fijado el 2026-11-01, antes de probarlo)

**Apartado el mismo día, antes de medirlo.** Marcos decidió empezar el núcleo propio
(`docs/nucleo.md`). Medido aquí, el hito E diría qué pueden hacer Wine y Darling sobre
Linux, no Hélix. Su pregunta pasa a las personalidades del núcleo (hitos N4, N6 y N7).

Antes de apartarlo se probó en un contenedor si era viable. Esa prueba no es una medición
del hito:

- `rg.exe` (Windows) con Wine 9.0 dio la misma salida que el nativo.
- El instalador de 7-Zip salió con error al primer intento.
- Darling (paquetes para Ubuntu 24.04) no pudo montar su sistema de ficheros dentro de
  Docker (`Cannot mount overlay`).

Marcos pidió comprobar si se pueden instalar y usar programas de los tres sistemas. La
pregunta es dónde está hoy el límite de la compatibilidad, así que **un criterio que no se
cumpla es un resultado**, no algo que maquillar.

En la máquina virtual, con el sistema inmune vigilando y **sin red**: lo que hay que
instalar va dentro de la imagen de prueba, y se instala y se ejecuta en el arranque.

| # | Criterio |
|---|---|
| E1 | **Linux, paquetes de Ubuntu**: `apt` instala `jq` y `sqlite3` desde sus `.deb`, y los dos dan el resultado esperado en una operación comprobable |
| E2 | **Linux, programa de su autor**: ripgrep 14.1.1 (binario estático de su web de versiones) encuentra lo esperado en un texto conocido |
| E3 | **Windows, un instalador**: con Wine, el instalador oficial de 7-Zip 24.09 (x64) se instala en silencio, y su `7z.exe` comprime y descomprime un fichero que sale idéntico (mismo SHA-256) |
| E4 | **Windows, un programa de consola**: ripgrep 14.1.1 para Windows (`rg.exe`) da la misma salida que el nativo de E2 |
| E5 | **macOS**: ripgrep 14.1.1 para macOS (x86_64) se ejecuta y da la misma salida, con la capa de compatibilidad que exista para Ubuntu 24.04 |
| E6 | Instalar y ejecutar todo eso no toca lo vigilado: 0 procesos legítimos en limitar o más, y la autoprueba de A3 pasa |

Los programas de prueba son de código abierto, de sus páginas oficiales, y se comprueba
su SHA-256 antes de meterlos en la imagen. Las apps gráficas no entran todavía: el
escritorio es una sola ventana (la shell) y no tiene dónde abrir otras.

## Hito F · el núcleo funciona bien (fijado el 2026-11-01, antes de probarlo)

**Apartado el mismo día, antes de medirlo**, por la misma razón: el núcleo que importa es
el de Hélix. Sus pruebas de salud son parte de cada hito del núcleo (N1.5 en
`docs/nucleo.md`).

Hélix Live usa el núcleo 6.8 de Ubuntu con el LSM BPF activado, programas BPF propios y
cgroups congelados y matados por helix. Para dar por bueno el núcleo con todo eso puesto:

| # | Criterio |
|---|---|
| F1 | `stress-ng --verify` en CPU, memoria, sistema de ficheros, procesos, comunicación entre procesos y planificador: ningún fallo ni error de verificación |
| F2 | En todo el arranque, el registro del núcleo no tiene ningún `Oops`, `BUG:`, `WARNING:`, `Call Trace`, `soft lockup`, `hung task` ni `panic` |
| F3 | El núcleo no queda marcado (`/proc/sys/kernel/tainted` = 0) |
| F4 | Lo que usa helix funciona con un proceso de prueba: un cgroup se congela (su `cgroup.events` dice `frozen 1` y el proceso no avanza), se descongela y avanza, y `cgroup.kill` lo mata |
| F5 | helix sigue vigilando durante la carga: su estado no deja de renovarse más de 10 s seguidos |

## Hito G · lo que un usuario espera de un sistema operativo (fijado el 2026-11-01, antes de construirlo)

Funciones de verdad, no de maqueta, en el escritorio de Hélix Live:

| # | Criterio |
|---|---|
| G1 | **Apagar y reiniciar** desde el escritorio, y la máquina lo hace. La shell solo puede pedir esas dos cosas; las ejecuta una unidad de root |
| G2 | **Acerca de este equipo**: sistema, núcleo, procesador, memoria, disco y tiempo encendido, leídos de la máquina y iguales a lo que dice `/proc` |
| G3 | **Monitor**: los procesos reales, con su CPU y memoria, marcando los que vigila Hélix (el servicio sale como vigilado) |
| G4 | **Archivos y notas en el disco**: lo que se guarda desde el escritorio queda en la máquina, no en el navegador, y sigue ahí tras reiniciar |
| G5 | **Apps de diario**: calculadora y calendario que funcionan |

La prueba automática de G1 a G4 usa la misma interfaz que la shell (su servidor en
127.0.0.1); la de G5, capturas.

**Cómo está hecho**:

- **G1, apagar y reiniciar.**
  - El menú de inicio tiene «Reiniciar» y «Apagar», con confirmación, y el buscador
    entiende «apaga» y «reinicia».
  - La shell no puede apagar nada: solo deja la petición en `/run/helix-ui/power`, su
    carpeta de ejecución.
  - `helix-power.path`, una unidad de root, la lee y solo acepta exactamente `poweroff` o
    `reboot`. Rechaza un enlace simbólico en su lugar e ignora todo lo demás.
  - Fuera de un equipo Hélix (`ui/serve.py` sin `--power-dir`), el servidor contesta que
    ahí no hay nada que apagar.
- **G2 y G3.** El servidor de la shell lee `/proc`, `/etc/os-release` y `statvfs`:
  `/system` da Ajustes › Acerca de, y `/processes` da el Monitor. El uso de CPU se mide
  entre dos lecturas. Un proceso sale como vigilado, limitado o aislado según su cgroup
  bajo `helix.service`.
- **G4.**
  - Archivos, Notas, la nota rápida y las notas del Calendario se guardan en
    `/var/lib/helix-ui/vfs.local.json`, a través de `/vfs`.
  - Si no hay servidor que los guarde, se quedan en el navegador, y Archivos dice dónde
    están.
  - Hoy, si dos escritorios abiertos a la vez guardan, gana el último.
- **G5.** La calculadora tiene su propio analizador de expresiones, porque la CSP prohíbe
  `eval`, y debe prohibirlo. El calendario guarda una nota por día en
  `Documentos/Calendario/`.
- **La prueba.**
  - `helix-usercheck.service` pregunta al servidor lo mismo que el escritorio y lo compara
    con la máquina. En el primer arranque guarda un fichero, y en el segundo lo busca.
  - Un tercer arranque recibe la credencial `helix.powertest`: `helix-powercheck.service`
    pide apagar, como el menú, y `boot-test.sh` exige que la máquina se apague sola.
  - Las capturas de G5 son de la sesión de quiosco de verdad (cage + WebKitGTK) en un
    contenedor: [`evidence/hito-g/`](evidence/hito-g/).

**Resultado (2026-11-02): cumplido**, los cinco criterios. Lo comprueba `bash os/os.sh`
(tres arranques del mismo disco), y los brutos están en [`evidence/hito-g/`](evidence/hito-g/).

| # | Resultado |
|---|---|
| G1 | ✓ En el arranque 3, `helix-powercheck` pide apagar a la shell, `helix-power` lo hace («the desktop asked to poweroff») y la máquina se apaga sola en 65 s. **Reiniciar** usa la misma unidad y el mismo camino, pero en la máquina virtual solo se probó apagar |
| G2 | ✓ En los dos arranques, lo que dice Acerca de (núcleo 6.8.0-147, 2 procesadores, 1960 MiB, disco, tiempo encendido) coincide con `/proc` |
| G3 | ✓ Monitor lista 119 de 119 procesos (y 117 de 117 en el arranque 2), y el servicio sale vigilado |
| G4 | ✓ El fichero guardado por la interfaz del escritorio en el arranque 1 sigue ahí, igual, en el arranque 2 |
| G5 | ✓ Calculadora y calendario, en las capturas de la sesión de quiosco. Las cuentas se comprueban aparte: precedencia, negativos, coma decimal, y error ante una expresión incompleta o una división entre cero |

C y D se siguen cumpliendo en los arranques 1 y 2 con todo esto puesto.

## Hito H · más de lo que un usuario espera de un sistema operativo (fijado el 2026-11-02, antes de construirlo)

El escritorio (`ui/`) es código de Hélix. Hoy corre sobre Hélix Live, y con N9 pasará al
núcleo propio. Lo que se añade aquí va con él.

Lo que hay hoy, y le falta:
- las notificaciones se pierden al recargar;
- la Papelera siempre restaura en Documentos, no donde estaba cada cosa;
- la Terminal dice «no conectada todavía»;
- del teclado solo se usan Ctrl+K y Escape.

**Criterios**:

| # | Criterio |
|---|---|
| H1 | **Bloqueo con contraseña, de verdad.** Se elige en Ajustes. El servidor de la shell guarda solo su derivada (scrypt con sal), nunca la contraseña, y el navegador no guarda nada. El escritorio se bloquea desde el menú, con Super+L y tras 5 minutos sin usarse. **Mientras está bloqueado, el servidor rechaza todo lo demás**: archivos, procesos, estado del sistema, apagar. No basta con taparlo en pantalla. Tras 5 contraseñas mal, cada intento espera el doble que el anterior |
| H2 | **Terminal conectada, con capacidades explícitas.** Órdenes propias sobre los archivos del escritorio: `ls`, `cd`, `pwd`, `cat`, `mkdir`, `touch`, `mv`, `cp`, `rm` (a la Papelera), `find` y `grep`. Y sobre el sistema: `uname`, `uptime`, `ps` y `free`, leídos de la máquina como en Acerca de y Monitor. `help` las lista. No ejecuta programas de la máquina: el servidor no tiene forma de hacerlo, y sigue sin tenerla |
| H3 | **Archivos completos.** Renombrar, mover y copiar ficheros y carpetas. La Papelera restaura cada cosa donde estaba, y si ahí ya hay algo con ese nombre, no lo pisa. Buscar por nombre y por contenido |
| H4 | **Reloj: alarmas y temporizadores.** Avisan aunque el Reloj esté cerrado. Se guardan en la máquina y siguen tras recargar o reiniciar |
| H5 | **Notificaciones que se quedan.** El centro guarda su historial en la máquina: sigue tras recargar, se puede marcar como leído o borrar, y hay modo «No molestar» |
| H6 | **Todo con el teclado.** Alt+Tab cambia de ventana, Super abre el inicio, Super+L bloquea y Ctrl+Alt+T abre la Terminal. Todo el escritorio se puede recorrer con Tab, con el foco siempre visible |

**Cómo se comprueba**:

- **H1 a H6, en el navegador.** Una prueba automática con Edge sin pantalla (Playwright)
  contra `ui/serve.py`, con su propio estado. Escribe, pulsa teclas y recarga como lo haría
  una persona, y comprueba lo que queda en la máquina.
- **H1, también en la máquina.** `helix-usercheck.service` comprueba, en Hélix Live, que
  con el escritorio bloqueado el servidor rechaza archivos, procesos y apagar, y que tras
  desbloquear los vuelve a dar.
- **Lo de antes sigue.** `bash os/os.sh` tiene que seguir cumpliendo C, D y G en sus tres
  arranques.

**Cómo está hecho**:

- **H1, el bloqueo** (`ui/serve.py`, `ui/session.js`).
  - El servidor de la shell guarda `lock.local.json`: una sal aleatoria y la derivación
    scrypt (n = 2¹⁴, r = 8, p = 1) de la contraseña.
  - Mientras está bloqueado, a todo responde 423 salvo a la propia cerradura: ni los
    ficheros, ni los procesos, ni el estado, ni la composición, ni apagar. La página no
    carga nada mientras tanto.
  - Se bloquea:
    - desde el menú de inicio o con Super+L;
    - solo, tras 5 minutos sin uso. La página avisa de que se está usando como mucho cada
      20 s, y la consulta periódica del estado no cuenta como uso.
  - Del quinto fallo seguido en adelante, cada intento espera el doble que el anterior, y
    los que llegan antes de tiempo ni se miran.
  - Sin contraseña no hay bloqueo de mentira: la pantalla de bloqueo de antes, que se
    quitaba tocándola, ha desaparecido.
- **H2, la Terminal** (`ui/terminal.js`). Sus órdenes trabajan sobre los mismos archivos
  que Archivos y leen `/system` y `/processes`, como Acerca de y Monitor. `serve.py` no
  tiene forma de ejecutar nada: la prueba busca `subprocess`, `os.system`, `exec` y
  similares, y no los encuentra.
  - *Nota (2026-11-14)*: T1 (`docs/ampliacion.md`) lo cambia a propósito. Con `--terminal`,
    `serve.py` ejecuta un programa, el intérprete de la persona, como ella (`ui/serve_pty.py`).
    Sin `--terminal`, como aquí, sigue sin ejecutar nada. La prueba de H2 mira ahora eso: las
    llamadas del código, leídas con `ast` (en `serve_pty.py`, solo `os.forkpty` y el `execve`
    del intérprete), y que `POST /pty` dé 404.
- **H3, los archivos** (`ui/vfs.js`). Renombrar, mover y copiar, sin pisar nunca lo que hay
  y sin meter una carpeta dentro de sí misma. La Papelera guarda de dónde vino cada cosa.
  Al restaurar, rehace las carpetas que falten y, si el nombre está ocupado, usa «nombre
  (2)». Archivos busca por nombre y, si se pide, también por contenido.
- **H4, el Reloj** (`ui/clock.js`). Alarmas diarias y temporizadores en `/clock`. Los vigila
  la shell, no la app, así que avisan con el Reloj cerrado. Un temporizador que terminó con
  el escritorio apagado avisa al volver, y dice cuándo terminó.
- **H5, las notificaciones**, en `/notifications`, con leídas, borradas y «No molestar».
  Se escriben al momento: con una espera de 300 ms, una notificación que llegaba justo
  antes de apagar se perdía (lo encontró la prueba).
- **H6, el teclado**: Alt+Tab, Super, Super+L, Ctrl+Alt+T y Ctrl+K. Cada control tiene un
  foco visible: un contorno o un anillo.
- **Lo que destapó la prueba**:
  - El fondo de aurora sobresale un 20 % por cada lado. `overflow: hidden` lo tapaba, pero
    el navegador podía desplazar el escritorio al enfocar algo, y la barra de arriba se
    salía de la pantalla. Ahora es `overflow: clip`.
  - Archivos no desplazaba su lista cuando no cabía.
  - Un campo de hora no enseñaba el foco.
  - La página no se enteraba de que el servidor la había bloqueado por falta de uso.

**Resultado (2026-11-02): cumplido**, los seis criterios. Los brutos están en
[`evidence/hito-h/`](evidence/hito-h/): la salida de la prueba del escritorio, sus capturas y
lo que dijo la máquina.

| # | Resultado |
|---|---|
| H1 | ✓ **En el navegador**: el disco guarda una sal y una derivación scrypt, no la contraseña. Con Super+L, el servidor rechaza con 423 los ficheros, los procesos, el estado del sistema, el inmune, la composición, escribir ficheros y apagar. Tras 5 contraseñas mal, «Espera 1 s antes de volver a probar», y en ese segundo ni la buena entra (429). Pasada la espera, abre. Sin usarlo (6 s en la prueba, 5 min de verdad), se bloquea solo, y el servidor rechaza los ficheros. **En Hélix Live**, en los arranques 1 y 2: bloqueado, el servidor rechaza ficheros, procesos, sistema y apagar (y la máquina no se apaga); una contraseña mala, 403; la buena abre; y se vuelve a quitar |
| H2 | ✓ `mkdir`, `touch`, `mv`, `cp` y `rm` dejan en la máquina lo que dicen. `find`, `grep` y `cat` leen los archivos. `uname`, `free` y `ps` dicen lo mismo que `/system` y `/processes`: fuera de un equipo Hélix, que no hay equipo. `bash` no existe como orden, y `serve.py` no tiene forma de ejecutar programas |
| H3 | ✓ Bienvenida.txt se renombra a Hola.txt, se copia a Descargas y va a la Papelera; Ideas.txt se mueve a una carpeta nueva, que también va a la Papelera. Con otro Hola.txt ya en Documentos, el restaurado vuelve como «Hola (2).txt», y la carpeta vuelve con su fichero dentro. «sistema inmune» no está en ningún nombre (0), pero sí en 4 contenidos |
| H4 | ✓ Una alarma a la hora en punto y un temporizador de 6 s avisan con el Reloj cerrado. Un temporizador de 25 s avisa después de reiniciar el servidor de la shell y recargar la página. En la máquina queda la alarma, y ningún temporizador pendiente |
| H5 | ✓ Las 3 notificaciones siguen tras recargar: leídas, sin contador, y con «No molestar» puesto. Borrada una, la máquina guarda 2 |
| H6 | ✓ Ctrl+Alt+T abre la Terminal, Alt+Tab va y vuelve entre dos ventanas y Super abre el menú de inicio. Con Tab se llega a 25 controles, y los 25 enseñan el foco |

En Hélix Live, `bash os/os.sh` sigue cumpliendo C, D y G en sus tres arranques, y el
tercero lo apaga el escritorio.

**Lectura honesta**:

- **La prueba del escritorio falló 2 veces de 15**, en sitios distintos y sin repetirse:
  - una vez, Ajustes no enseñó «Cambiar» tras poner la contraseña;
  - otra, el aviso del temporizador de 6 s no apareció en 15 s.

  No he encontrado la causa. Desde entonces, la prueba guarda una captura de la pantalla
  si algo falla (`failure.png`).
- **El bloqueo es el del escritorio.** La consola de texto (tty2) tiene su propio inicio de
  sesión, el de Linux, que H1 no toca.
- **Las pruebas de H2 a H6 son del navegador**, contra el mismo servidor y el mismo código
  que usa Hélix Live. En la máquina solo se probó H1.
- **La hora de las alarmas es la del navegador.** En la máquina virtual de Hélix Live, la
  zona horaria es UTC.

## Hito I · el primer arranque (fijado el 2026-11-04, antes de construirlo)

Hoy, la primera vez que arranca, Hélix Live va directo al escritorio. Aprende durante dos minutos
lo propio del equipo (hito C), con el teclado que trae `cage` (inglés de EE. UU.) y la hora en UTC;
no sabe cómo se llama quien lo usa, y la contraseña se pone después, en Ajustes (H1). El hito I
recibe a la persona: un asistente que, la primera vez, pregunta lo que hace falta y lo aplica de
verdad en el equipo.

**Diseño**:
- **El asistente es del escritorio** (`ui/`). Mientras el servidor de la shell no tenga hecho el
  primer arranque (en su carpeta de estado), la página lo enseña por encima de todo, como la
  pantalla de bloqueo. Tiene cuatro pasos:
  1. **El teclado**: la distribución, de una lista fija (español, inglés de EE. UU. y del Reino
     Unido, francés, alemán, italiano y portugués), con un campo para probarla.
  2. **La zona horaria**, de una lista fija de zonas de Europa, de América y UTC.
  3. **Tu nombre y la contraseña del escritorio.** El nombre lo enseñan el menú de inicio y la
     pantalla de bloqueo. La contraseña es la del bloqueo de H1: el servidor guarda solo su
     derivación scrypt. Se puede dejar sin poner.
  4. **El sistema inmune, aprendiendo**: lo que hace mientras el asistente se rellena, cuánto le
     falta y, cuando acaba, lo que aprendió (de `learn.txt`), en palabras.

  El asistente se puede saltar. Todo se cambia después en Ajustes: una página nueva, «Teclado y
  hora», y el nombre en «Personalización».
- **Lo que necesita root lo hace una unidad de root**, como apagar (G1):
  - el servidor de la shell deja la petición (teclado y zona) en `/run/helix-ui/setup`;
  - `helix-setup.path` lanza `helix-setup.service`, que solo acepta una distribución y una zona de
    sus listas;
  - escribe la distribución en `/etc/helix/keyboard.conf` (la lee `helix-desktop.service`, como
    `XKB_DEFAULT_LAYOUT`) y la zona en `/etc/localtime` (con `tzdata` en la imagen);
  - y vuelve a arrancar la sesión del escritorio, para que los tome.
- **La prueba** va en la imagen de prueba (`bash os/os.sh`):
  - una comprobación dentro de la máquina (`helix-setupcheck`) rellena el asistente como lo hace
    la página, con las mismas peticiones al servidor, y comprueba lo que queda en el equipo;
  - la sesión de la imagen de prueba (`kiosk.py`) dice además lo que enseña la página: el
    asistente, la zona del reloj y el nombre;
  - `boot-test.sh` manda por el monitor de QEMU una tecla a la nota rápida, y la nota que guarda el
    equipo tiene el carácter de la distribución elegida;
  - en el navegador (`ui/test/desktop_test.py`), el asistente se recorre con el ratón y el teclado,
    como una persona.

En una máquina virtual, sin red:

| # | Criterio |
|---|---|
| I1 | **Solo la primera vez.** En el primer arranque, el escritorio abre el asistente por encima de todo. En el segundo, del mismo disco, va directo al escritorio |
| I2 | **El teclado, de verdad.** Con «español» elegido, la sesión vuelve a arrancar con esa distribución. La tecla que en inglés es `;`, mandada por el monitor de QEMU a la nota rápida, deja «ñ» en la nota que guarda el equipo |
| I3 | **La hora del sitio.** Con «Europe/Madrid» elegida, `/etc/localtime` es esa zona y el escritorio la usa: la zona de su reloj es esa, y su hora es la del equipo en esa zona, no en UTC |
| I4 | **Tu nombre y tu contraseña.** El nombre sale en el menú de inicio y en la pantalla de bloqueo. Con contraseña, el escritorio se bloquea con ella: el servidor rechaza lo demás con 423, y ella lo abre. El equipo guarda su derivación, nunca la contraseña |
| I5 | **El sistema inmune, explicado.** Mientras aprende, el asistente dice cuánto le falta. Cuando acaba, dice lo que aprendió, con los mismos números que `learn.txt` |
| I6 | **Solo lo de la lista.** La unidad de root rechaza, sin aplicar nada, una distribución o una zona que no están en su lista, y una petición que es un enlace. La shell no gana ningún otro poder |
| I7 | **En el navegador, como una persona.** `ui/test/desktop_test.py` recorre el asistente con el ratón y el teclado, lo salta en otra pasada, y cambia después el teclado, la zona y el nombre en Ajustes |
| I8 | **Lo demás, igual.** C, D, G y H se siguen cumpliendo en los arranques de `bash os/os.sh` |

**Lo que el hito I no cubre, y se dice**:
- **Otros idiomas**: el escritorio solo está en español, y el asistente no ofrece lo que no hay.
- **Cifrar el disco**: es otro hito, con el instalador.
- **El teclado de la consola de texto** (tty2), que tiene el suyo.
- **Más de una persona**: el escritorio tiene un solo usuario.

**Resultado (2026-11-04): cumplido**, los ocho criterios, en la primera pasada. Lo comprueba
`bash os/os.sh`, y los brutos están en [`evidence/hito-i/`](evidence/hito-i/): `machine.txt` (lo que
dijeron la máquina y sus comprobaciones), el puerto serie de cada arranque y
`desktop-test.txt` (el navegador).

| # | Resultado |
|---|---|
| I1 | ✓ En el arranque 1, la página enseñó el asistente desde el principio (11 informes de la sesión). En el arranque 2, del mismo disco, no salió: fue directo al escritorio |
| I2 | ✓ Con «español» elegido, la unidad de root escribió `XKB_DEFAULT_LAYOUT=es` y la sesión volvió a arrancar con ella (lo dice el entorno de `cage`). La tecla `;` (`sendkey semicolon`, por el monitor de QEMU) dejó «ñ» en la nota rápida del equipo. En el arranque 2, la «ñ» sigue en la nota, y la distribución, en la sesión |
| I3 | ✓ Con «Europe/Madrid» elegida, `/etc/localtime` es esa zona. La página dice esa zona, y su reloj marcaba las 14:17, como el equipo en Madrid (en UTC eran las 13:17). En el arranque 2 sigue igual |
| I4 | ✓ «Ana» en el menú de inicio y en la pantalla de bloqueo. Bloqueado, el servidor respondió 423 a lo demás; una contraseña mala, 403; la buena lo abrió. El equipo guarda una derivación scrypt y no la contraseña |
| I5 | ✓ Mientras aprendía, el asistente decía «Estoy aprendiendo cómo es este equipo. Me quedan 0:37…». Al acabar, «He aprendido 659 trazas de 3 programas (python3, sh, wc)»; `learn.txt` dice «learned 659 traces (352 set aside for calibration), 3 lineages, 3 programs» |
| I6 | ✓ La unidad de root rechazó, sin aplicar nada, la distribución «xx», la zona `../../etc/passwd`, una petición con una línea `shell=/bin/sh` junto a un teclado válido, y una petición que era un enlace (a `/etc/shadow`). El teclado y la zona quedaron como estaban |
| I7 | ✓ En Edge, el asistente se recorrió con el teclado (Tab hasta «Español», Intro) y con el ratón: zona, nombre y contraseña, y «Empezar». En el siguiente arranque del servidor, el escritorio pidió la contraseña con «Ana» en la pantalla de bloqueo, y no volvió el asistente. En otra pasada se saltó (sin nombre ni contraseña), y en Ajustes se cambiaron el teclado (alemán), la zona (Bogotá) y el nombre (Luis) |
| I8 | ✓ En los tres arranques, A3, C2, D2, D3, G2, G3 y G4 pasan, H1 en la máquina, y el tercero lo apaga el escritorio (G1). En el navegador, H1 a H6 pasan con el código del hito I |

**Lo que cambió del diseño fijado, antes de esta pasada**:
- **`GET /lock` dice también el nombre.** Con el servidor bloqueado, la página no puede leer la
  composición, y la pantalla de bloqueo del arranque no tenía nombre. Ahora el bloqueo da solo
  eso, el nombre, como hace cualquier pantalla de bloqueo.
- **La sesión de la imagen de prueba dice también si la página está en la pantalla de bloqueo**,
  y con qué nombre, para I4.

**Lectura honesta**:
- **I2 prueba una tecla**, la que distingue el español del inglés en esa posición, no la
  distribución entera.
- **El primer informe del aprendizaje llegó con 0:37 por delante.** La sesión del escritorio tarda
  en arrancar en la máquina emulada, y los dos primeros minutos de aprendizaje pasan casi antes de
  que la página exista.
- **En el navegador no se aplica nada**: no hay root. El asistente lo dice («En este navegador no
  se aplica; en un equipo Hélix, sí»), y aplicarlo se prueba en la máquina.
- **La foto del arranque 1 salió a medio cargar.** Se tomó cuando la página se recargaba después
  de desbloquearla. La del arranque 2 enseña el escritorio, con la «ñ» en la nota.
- **La prueba del navegador falló 3 veces en partes de H** mientras se hacía este hito (dos en
  H4, el aviso del temporizador de 6 s que no llegó; una en H1, esperando la pantalla de bloqueo),
  y pasó las 6 siguientes. Ya fallaba así en H (2 de 15), y sigo sin saber por qué.
- **Lo que necesita root pasa por un fichero y una unidad**, como apagar (G1). La shell no puede
  pedir nada fuera de las dos listas.

## Hito J · actualizar sin miedo: dos ranuras y vuelta atrás sola (fijado el 2026-11-04, antes de construirlo)

El whitepaper pide actualizaciones atómicas, con reversión automática si fallan. Hoy Hélix Live
tiene un solo sistema en el disco, y en él vive también lo de la persona. El hito J le da dos
ranuras: la versión nueva se escribe en la que no está en uso, y si no arranca bien, el equipo
vuelve solo a la que funcionaba, sin perder nada de la persona.

**Diseño**:
- **El disco**: la partición EFI, **Hélix A**, **Hélix B** (las dos ranuras, del mismo tamaño) y
  **Datos**.
  - En Datos vive lo de la persona y la máquina: lo aprendido y la auditoría (`/var/lib/helix`), el
    escritorio y sus ficheros, con la contraseña (`/var/lib/private`, la carpeta de estado de la
    shell), y el teclado y la zona del hito I. Cada ranura lo monta igual (`/etc/fstab`), y una
    unidad pone el teclado y la zona en la ranura que arranca.
  - Cada ranura tiene en la partición EFI su núcleo y su `initrd` (`/A`, `/B`) y su entrada, con la
    versión de Hélix (`/etc/helix/version`). systemd-boot arranca la versión más nueva que no
    esté marcada mala.
- **Actualizar** (`helix-update`, de root): una actualización es un disco con la versión, la
  imagen de la ranura, el núcleo, el `initrd` y el SHA-256 de cada pieza.
  - `helix-update` la comprueba, escribe la imagen en la ranura que no está en uso y su núcleo en
    la partición EFI, y le pone una entrada con **3 intentos** (el recuento de systemd-boot). No toca
    la ranura en uso ni su entrada.
  - Rechaza, sin escribir nada, una pieza cuyo SHA-256 no cuadra y una versión que no es más nueva.
- **Arrancar bien**: `helix-health` comprueba que Hélix vigila, que el servidor de la shell
  contesta y que el escritorio cargó.
  - Si es así, se llega a `boot-complete.target`, y systemd marca buena la entrada (le quita el
    contador).
  - Si no, el equipo se reinicia solo. Con los 3 intentos gastados, la entrada queda mala, y
    systemd-boot arranca la anterior.
  - La versión que arranca después dice qué pasó, en el puerto serie y en «Acerca de este equipo».
- **La prueba**, `os/update-test.sh`, con `bash os/os.sh`:
  - la imagen trae las versiones 2 y 3 de prueba: la 2, la misma con su número; la 3, con
    `helix` roto, para que arranque pero Hélix no vigile;
  - se arranca la 1, se actualiza a la 2 (por una credencial, como la instalación del hito B), se
    arranca la 2 dos veces, y se actualiza a la 3, que tiene que fallar sola.

En una máquina virtual, sin red:

| # | Criterio |
|---|---|
| J1 | **El disco.** La imagen tiene la partición EFI, Hélix A, Hélix B y Datos, y arranca de A, con la versión 1. Lo aprendido, el escritorio y sus ficheros, la contraseña, el teclado y la zona están en Datos |
| J2 | **Actualizar.** `helix-update` comprueba la versión 2 y la escribe en B, con 3 intentos, sin tocar A ni su entrada. El arranque siguiente es de B, con la versión 2 |
| J3 | **Nada se pierde.** En la versión 2, Hélix no vuelve a aprender, y siguen los ficheros del escritorio, la contraseña, el teclado y la zona |
| J4 | **La buena se queda.** La versión 2 arranca bien, su entrada queda marcada buena (sin contador), y el arranque siguiente vuelve a ser de ella |
| J5 | **Vuelta atrás sola.** La versión 3 arranca pero Hélix no vigila. El equipo se reinicia solo, la intenta 3 veces y vuelve solo a la versión 2, que arranca bien, con lo de la persona, y dice que la 3 no arrancó: en el puerto serie y en «Acerca de este equipo» |
| J6 | **Solo lo comprobado.** Una actualización con una pieza cambiada (su SHA-256 no cuadra) y otra de una versión que no es más nueva se rechazan, sin escribir nada |
| J7 | **Lo demás, igual.** A, C, D, G, H e I se siguen cumpliendo en `bash os/os.sh`, y la instalación del hito B deja el mismo disco, con dos ranuras y Datos, que arranca y pasa las mismas comprobaciones |

**Lo que el hito J no cubre, y se dice**:
- **Quién hizo la actualización.** El SHA-256 dice que la actualización es la que dice ser, no
  quién la hizo: eso es firmarla, con el arranque verificado (Secure Boot con las claves del propio
  usuario).
- **Un fallo antes de que arranque el sistema**, en el núcleo o el `initrd`. La entrada lleva
  `panic=10` y se reinicia, pero la prueba no lo provoca.
- **Bajar las actualizaciones**: no hay red (R9). Llegan en un disco.
- **El sistema de solo lectura**: las ranuras siguen siendo ext4 escribibles. Lo que no es de la
  persona se pierde al cambiar de ranura, como debe.

**Resultado (2026-11-04): cumplido**, los siete criterios, en la tercera pasada. Las dos primeras
fallaron, y se cuenta abajo. Lo comprueba `INSTALL=1 bash os/os.sh`. Los brutos están en
[`evidence/hito-j/`](evidence/hito-j/):
- `machine.txt`: lo que dijeron la máquina y sus comprobaciones;
- el puerto serie de cada arranque, en `boot1` a `boot3` (el primer arranque) y en `update/` (las
  cuatro fases);
- lo que se leyó del disco desde fuera, en `update/disk-*.json`;
- lo que cada arranque escribió en Datos, en `update/facts.jsonl`;
- la instalación, en `install/`, y el navegador, en `desktop-test.txt`;
- las pasadas que fallaron, en `pasada-0/` y `pasada-1/`.

Contar los intentos y marcar buena una entrada lo hace systemd (systemd-boot y systemd-bless-boot),
la base Linux de Hélix Live. Lo de Hélix es decidir qué es arrancar bien (`helix-health`),
escribir y comprobar la versión nueva (`helix-update`) y contar qué pasó.

| # | Resultado |
|---|---|
| J1 | ✓ Las particiones son `helix-esp`, `helix-a`, `helix-b` y `helix-data`, con A y B de 2560 MiB. El disco arrancó de A con la versión 1 (entrada `helix-a.conf`). `/var/lib/helix`, `/var/lib/private` y `/home` vienen de Datos (`/dev/vda4[/helix]`…), y Datos guarda el teclado (`XKB_DEFAULT_LAYOUT=es`), la zona (`Europe/Madrid`), lo aprendido, el fichero de G4 y la contraseña del escritorio |
| J2 | ✓ `helix-update` dijo «version 2 checked; writing it into slot B» y «version 2 written into slot B, its entry with 3 tries (helix-b+3.conf); slot A and its entry untouched». El arranque siguiente fue de B, con la versión 2, contando en `helix-b+2-1.conf` (el primer intento). Leídos desde fuera, la entrada, el núcleo y el `initrd` de A no cambiaron, y A sigue con la versión 1, sin errores (`e2fsck` 0) |
| J3 | ✓ En la versión 2, Hélix no volvió a aprender: lo aprendido tiene el mismo SHA-256. Siguen el fichero de G4, el teclado `es` y la zona `Europe/Madrid`. La contraseña puesta justo antes de actualizar sigue (el mismo fichero) y abrió el escritorio (200) |
| J4 | ✓ `helix-health` dijo «PASS: version 2 came up well», y la entrada quedó `helix-b.conf`, sin contador. El arranque siguiente fue otra vez de ella, sin contar, y pasó las comprobaciones de los otros hitos (SELFTEST, QUIET, DESKTOP, USER y SETUP-CHECK) |
| J5 | ✓ `helix-update` escribió la 3 en A, con `helix-a+3.conf`. En la misma máquina hubo cinco arranques: primero la 2. Luego la 3, tres veces; `helix-health` dijo cada vez «FAIL: version 3: helix does not run (it failed, 3 restarts)», y el equipo se reinició solo. Al final, otra vez la 2, que dijo «version 3 did not come up well in 3 tries: back on version 2 (slot B) by itself». La entrada de A quedó `helix-a+0-3.conf`, marcada mala. «Acerca de este equipo» lee «La versión 3 no arrancó bien en 3 intentos: el equipo volvió solo a la 2. No se ha perdido nada tuyo.», y lo de la persona sigue como en J3. Todo, en 9 min 27 s, en QEMU sin KVM |
| J6 | ✓ La actualización con una pieza cambiada (versión 3, con `vmlinuz` cambiado después de sumarlo) dijo «refused: vmlinuz does not match its SHA-256: nothing written». La de la versión 1 dijo «refused: version 1 is not newer than 2, which runs: nothing written». La partición EFI y la ranura A tienen el mismo SHA-256 antes y después |
| J7 | ✓ En el primer arranque (hito I), los arranques 1 y 2 pasan SELFTEST, QUIET, DESKTOP, USER y SETUP-CHECK, y el 3 lo apaga el escritorio (G1). Los de la versión 2 pasan lo mismo. En el navegador pasan H1 a H6, I7 y J5 (8 de 8). La instalación se hizo desde el disco de prueba, con la versión 2 en B. El disco instalado tiene las mismas cuatro particiones, la versión 2 en A, B vacía y solo la entrada de A. En su Datos no queda nada de la sesión live: ni `updatecheck.jsonl`, ni `update.json`, ni la auditoría. Arrancó solo y pasó las mismas comprobaciones |

**Lo que cambió del diseño fijado**:
- **La partición EFI se monta por su nombre** (`PARTLABEL=helix-esp`) en `/etc/fstab`, a
  demanda. En la primera pasada no la montaba nadie, y `helix-update` no tenía dónde escribir la
  entrada. Iba a hacerlo `systemd-gpt-auto-generator`.
- **`helix-update` busca la otra ranura en el disco del propio sistema.** En la prueba de la
  instalación hay dos discos de Hélix, con ranuras que se llaman igual.
- **Si `helix-update` falla a medias, quita la entrada de esa ranura y lo dice.** En la primera
  pasada se paró sin decir nada después de «writing it into slot B».
- **`helix-health` también cuenta los reinicios de helix.** `helix.service` se reinicia si falla.
  Si se ha reiniciado 3 veces, el arranque no fue bien, aunque en ese instante esté en marcha.
- **La prueba reinicia ella misma** después de guardar lo que dijo `helix-update`, en vez de
  usar `helix-update --reboot`.
- **El juez lee Datos de una copia, con su diario rehecho** (`e2fsck`). QEMU se para con Datos
  montado, y lo último escrito puede estar solo en el diario.
- **La instalación también se mira desde fuera** (J7): las particiones, las ranuras, las entradas
  y lo que queda en Datos, antes de arrancarla.

**Lectura honesta**:
- **Tres pasadas.**
  - **La 0**, antes de montar la partición EFI por su nombre, falló en todas las fases de
    actualización. `/efi` estaba vacío: `helix-update` escribió B y se paró sin decir nada al ir
    a escribir la entrada. Además, la contraseña de la prueba se quedó puesta. Escribir una ranura
    en QEMU sin KVM tarda más de los 5 minutos del bloqueo por inactividad (H1), y quitarla con el
    escritorio bloqueado dio 423. Así, el arranque siguiente falló H1.
  - **La 1** dio 4 de 6: J2 y J5 fallaron porque a la prueba le faltaba lo que dijo `helix-update`.
    `--reboot` reiniciaba el equipo antes de que la prueba lo guardara. El puerto serie ya decía
    que la versión 2 estaba escrita en B y que la 3 había vuelto sola a la 2.
  - **La 2** las pasó todas.
- **No sé por qué `gpt-auto` no montó la partición EFI.** Creía que la ranura B vacía estropeaba
  su lectura del disco. Pero en la máquina, con un `/etc/fstab` vacío y B vacía, el generador sí
  añade `/efi` («Adding /efi: … fstype=vfat»). Qué cambia en el arranque no lo he averiguado. El
  arreglo no depende de saberlo.
- **Las versiones 2 y 3 son la misma imagen con otro número.** La 3, además, tiene `helix`
  cambiado por un fichero de texto. La prueba demuestra el mecanismo, no una versión nueva de
  verdad.
- **`helix-health` mira el arranque, no lo de después.** Una versión que arranca bien y falla al
  cabo de una hora se queda. Para volver a la anterior a mano no hay todavía una entrada de
  rescate.
- **La foto de «Acerca de este equipo» es del navegador**, con la respuesta de `/system` que dio la
  máquina al volver a la 2 (`J5-about.png`). En la máquina se comprueba esa respuesta, no la
  pantalla.
- **El disco se lee desde fuera sin dispositivos de bucle**, que no hay en el Docker de este
  equipo: con `sgdisk`, `mtools` y `debugfs`.
- **La prueba del navegador falló una vez en H4** mientras se hacía este hito: el aviso del
  temporizador de 6 s no llegó. Pasó las dos siguientes. Es el mismo fallo de H e I, y sigo sin
  saber por qué.

## Hito K · arranque verificado con las claves de la persona (fijado el 2026-11-05, antes de construirlo)

Hoy el firmware arranca lo que haya en la partición EFI. Con el disco en la mano se puede cambiar
el núcleo o la línea de arranque. `helix-update` comprueba que cada pieza es la que dice
`SHA256SUMS`, pero no quién escribió `SHA256SUMS` (lo dice el hito J). El hito K encadena el
arranque con claves de la persona: el firmware solo arranca lo que firmó su clave, y una
actualización solo se escribe si la firmó quien tiene la clave de actualizaciones.

Secure Boot es del firmware UEFI; systemd-boot, la UKI (`systemd-stub`, `ukify`) y el lockdown,
de la base Linux de Hélix Live. Lo de Hélix es qué se firma, con qué claves, y comprobarlo.

Una sonda, antes de fijar esto ([`evidence/hito-k/sonda/`](evidence/hito-k/sonda/)): con solo
las claves de la persona en OVMF, un systemd-boot y una UKI firmados con ellas, el núcleo de
Ubuntu dice «Secure boot enabled», se pone en lockdown, y helix vigila y bloquea en el kernel.

**Diseño**:
- **Las claves son de la persona**: PK, KEK y db de Secure Boot, y una de actualizaciones.
  - Las hace `os/keys.sh` (openssl) una vez, en la máquina que construye Hélix Live.
  - Las privadas viven fuera del repositorio y de la imagen; en la prueba, en el volumen de
    construcción.
  - En la imagen va solo lo público: el certificado de db y la clave pública de actualizaciones.
- **Lo que arranca es una imagen firmada por ranura (UKI)**: el núcleo, el `initrd` y la línea de
  arranque en un solo fichero, firmado con db.
  - systemd-boot, firmado igual, las encuentra en `/EFI/Linux` (`helix-a.efi`, `helix-b+3.efi`:
    el recuento de intentos del hito J sigue en el nombre).
  - Se acaban las entradas de texto de `loader/entries`, que cualquiera podía cambiar.
- **La misma UKI sirve en cualquier disco**: no lleva `root=`.
  - Un guion del `initrd` (dentro de la UKI, firmado con ella) busca la raíz: la ranura de la
    entrada que arrancó (`helix-a` o `helix-b`, de `LoaderEntrySelected`), en el disco de la
    partición EFI de la que arrancó el firmware (`LoaderDevicePartUUID`).
  - Así, ni una actualización ni una instalación firman nada en la máquina.
- **Actualizaciones firmadas**: la actualización trae la UKI de su versión, en vez del núcleo y
  el `initrd` sueltos, y `SHA256SUMS.sig`, la firma de `SHA256SUMS` con la clave de
  actualizaciones.
  - `helix-update` comprueba antes que nada esa firma, con la clave pública de la ranura en uso,
    y que la UKI la firmó db (`sbverify`).
  - Después, como en J, cada pieza con su SHA-256.
- **El firmware de la prueba** (OVMF con Secure Boot) tiene solo las claves de la persona, sin
  las de Microsoft (`virt-fw-vars`).

En una máquina virtual, sin red:

| # | Criterio |
|---|---|
| K1 | **Solo sus claves.** El firmware de la prueba tiene en PK, KEK y db solo las claves de la persona, con Secure Boot activado. Hélix Live arranca así: el núcleo dice que Secure Boot está activo y se pone en lockdown, y helix vigila y bloquea en el kernel (A) |
| K2 | **Lo que no firmó, no arranca.** Con Secure Boot no llega a correr el núcleo de ninguna de estas tres: una UKI con un byte cambiado, una firmada con otra clave, y el núcleo de Ubuntu suelto con una entrada de texto (firmado por Canonical, no por la persona) |
| K3 | **La misma imagen en cualquier disco.** Ninguna UKI lleva `root=`. El disco instalado (hito B) arranca su propia ranura aunque el disco live siga conectado, y el live, la suya |
| K4 | **Actualizaciones firmadas.** `helix-update` rechaza, sin escribir nada, cuatro actualizaciones: una sin firma, una firmada con otra clave, una con `SHA256SUMS` cambiado después de firmarlo, y una bien firmada cuya UKI no firmó db |
| K5 | **El hito J, con Secure Boot.** J1 a J6 se cumplen con Secure Boot activado: la versión 2, firmada, se escribe en B y arranca; la 3, firmada pero con helix roto, vuelve sola a la 2 |
| K6 | **Las privadas no salen.** Ninguna clave privada está en la imagen, en las actualizaciones ni en el repositorio. Se buscan byte a byte en el disco entero, en cada actualización y en el repositorio, y no aparecen |
| K7 | **Lo demás, igual.** A, C, D, G, H, I y J se siguen cumpliendo con Secure Boot en `bash os/os.sh`. La instalación del hito B arranca con Secure Boot sin firmar nada en la máquina, y pasa las mismas comprobaciones |

**Lo que el hito K no cubre, y se dice**:
- **Poner las claves en un PC de verdad**, en el modo Setup de su firmware. No se prueba. Además,
  sin las claves de Microsoft, en un PC de verdad puede no cargar la ROM de algunas tarjetas
  gráficas.
- **La raíz no está verificada.** La cadena llega al núcleo y al `initrd`; con el disco en la mano
  se puede cambiar un fichero de una ranura. Verificarla es la raíz de solo lectura (dm-verity),
  otro hito.
- **El núcleo de Ubuntu sigue confiando en los certificados de Canonical** para sus módulos (lo
  dice la sonda).
- **El arranque medido con el TPM**, y **revocar o cambiar las claves**.
- **Dónde guarda la persona sus privadas**: en la prueba, en el volumen de construcción, sin
  cifrar.

**Resultado (2026-11-05): cumplido**, los siete criterios. Lo comprueba `INSTALL=1 bash os/os.sh`.
En su primera pasada, K2 y K3 fallaron por dos errores de la prueba, y se cuenta abajo. K3 se
volvió a juzgar sobre los mismos arranques, y K2 se repitió bien hecho. Los brutos están en
[`evidence/hito-k/`](evidence/hito-k/):
- `machine.txt`: la primera pasada;
- `machine-2.txt`: el segundo juicio;
- el puerto serie de cada arranque, en `boot1` a `boot3`, `update/`, `install/` y `secure/`;
- lo que falló, en `pasada-1/`;
- las dos sondas, en `sonda/`.

| # | Resultado |
|---|---|
| K1 | ✓ El firmware tiene en PK, KEK y db un certificado cada uno, los tres de la persona («Helix: the person's platform key»…), y ninguno de Microsoft. En los 9 arranques del disco live, el firmware dice Secure Boot activo, y el núcleo dice «Secure boot enabled» y queda en lockdown `integrity`. Con eso, helix vigila y bloquea `/etc/shadow` en el kernel (A3) en los arranques 1 y 2 y en el de la versión 2 |
| K2 | ✓ Tres imágenes, sin ni una línea de su núcleo. Una UKI con un byte cambiado: «Error loading \EFI\Linux\helix-a.efi: Access denied». Una firmada solo con la clave de otro: lo mismo. El núcleo de Ubuntu con una entrada de texto: «Error loading \ubuntu\vmlinuz: Access denied» |
| K3 | ✓ Ninguna de las 11 UKIs lleva `root=` (las del disco live, la del instalado y las de cada actualización), y todas tienen la misma línea de arranque. El disco instalado, con el live conectado, arrancó su propia A («helix-a on vda (/dev/vda2…)») y montó su propio Datos. El live, con el instalado conectado, arrancó su propia B y su Datos. Lo comprueban el PARTUUID de cada partición y el registro de ese arranque |
| K4 | ✓ La que no tiene firma: «SHA256SUMS has no signature». La firmada con otra clave y la que tiene `SHA256SUMS` cambiado: «SHA256SUMS is not signed with this machine's update key». La bien firmada con la UKI de otro: «helix.efi is not signed with this machine's Secure Boot key (db)». Todas acaban en «nothing written», y la partición EFI y la ranura A tienen el mismo SHA-256 antes y después |
| K5 | ✓ J1 a J6, 6 de 6, con Secure Boot. «version 2 checked (signed, its UKI too)», escrita como `helix-b+3.efi`, y la misma UKI encontró B sola («helix-b on vda (/dev/vda3…)»). La 3, firmada y con helix roto, falló tres veces, y el equipo volvió solo a la 2, que lo dijo. La entrada quedó `helix-a+0-3.efi` |
| K6 | ✓ Se buscaron byte a byte las 6 claves privadas (cuatro trozos de cada una: dos líneas del PEM y dos del DER), y no aparecen en ninguno de estos sitios: los 10 discos (el live, el instalado y las 8 actualizaciones); el `initrd` de las UKIs abierto fichero a fichero (527 ficheros, 77 MiB); los ficheros del repositorio; y sus 2204 objetos de git (todas las versiones de todo, en todas las ramas) |
| K7 | ✓ Con Secure Boot, los arranques 1 y 2 del primer arranque (hito I) pasan SELFTEST, QUIET, DESKTOP, USER y SETUP-CHECK, y el 3 lo apaga el escritorio (G1). La versión 2 pasa lo mismo, y J, 6 de 6 (K5). La instalación copió el systemd-boot y la UKI firmados sin firmar nada en la máquina (J7: la misma forma de disco). Arrancó con Secure Boot y pasó las mismas comprobaciones |

**Lo que cambió del diseño fijado**:
- **Datos y la partición EFI se montan desde el disco del que arrancó la ranura.** `/etc/fstab` los
  montaba por su nombre (`PARTLABEL=helix-data`), y todos los discos de Hélix los llaman igual.
  Con dos discos, el sistema podía montar el Datos del otro. Ahora lo hace un generador de systemd
  (`helix-disk`), por PARTUUID, en el disco de la raíz. `gpt-auto` queda apagado
  (`systemd.gpt_auto=0`).
- **El `initrd` lleva `tail` y `tr`** (un `hook` de initramfs-tools) para el guion que busca la
  raíz. El de Ubuntu no tiene busybox, solo las herramientas de klibc.
- **systemd-boot-update está enmascarado.** Pondría en la partición EFI un systemd-boot sin
  firmar.
- **La actualización «bad» cambia `root.img`, no el núcleo.** El núcleo ya va dentro de la UKI
  firmada, y la firma de db se comprueba antes que los SHA-256 (es el orden fijado).

**Lectura honesta**:
- **Dos errores de la prueba en la primera pasada.**
  - **K2**: la imagen «firmada con la clave de otro» llevaba dos firmas, la de la persona y la de
    otro. Quité la primera con `sbattach --remove … --output`, pero `sbattach` no acepta
    `--output` con `--remove`. La copia de respaldo guardó la firma buena, `sbsign` añadió la otra
    encima, y el firmware la arrancó, como debe: le basta una firma que esté en db. Ahora la prueba
    usa la UKI que la construcción firma solo con la clave de otro, y se para si esa verifica con
    db.
  - **K3**: el juez buscaba las líneas que empiezan por «HELIX-ROOT:». El `initrd` la escribe
    detrás de sus propios mensajes («Begin: Running /scripts/local-top ... HELIX-ROOT: …»), y el
    juez dijo que el `initrd` no había dicho nada. Lo que se había comprobado de cada arranque ya
    cuadraba. Se volvió a juzgar sobre los mismos arranques, sin repetirlos.
  - `install-result.txt` dice `fail` por ese K3. Los dos arranques de la instalación pasaron.
- **K6 casi pasa sin mirar el `initrd`.** En la primera pasada dijo «1 initrds decompressed ([0]
  MiB)»: no lo había abierto. El de Ubuntu no es un bloque comprimido, sino un cpio con los
  módulos comprimidos uno a uno en zstd y, detrás, el resto en gzip. Ahora el juez lo abre como el
  núcleo, y si no puede, K6 falla.
- **Cambié `secure-test.sh` mientras se ejecutaba**, y bash, que lee el guion según avanza, repitió
  un trozo. Esos veredictos de más no cuentan. K2 se repitió entero después.
- **Una UKI sin firmar en la ranura nueva no vuelve sola a la anterior.** La segunda sonda probó
  una A buena con una B de tres intentos y un byte cambiado. systemd-boot intenta B dos veces, la
  rechaza («Access denied»), y el firmware se para en «No bootable option». No se ejecuta nada sin
  firmar, como pide K2, pero la vuelta atrás del hito J solo cubre lo que falla con el núcleo ya en
  marcha. Una actualización no llega ahí, porque `helix-update` comprueba la firma de la UKI antes
  de escribirla. Un disco tocado a mano, sí.
- **La raíz no está verificada**, como se dijo al fijarlo. La firma llega al núcleo, al `initrd` y
  a la línea de arranque. Una ranura con un fichero cambiado arranca igual.
- **Las claves de la prueba son de la máquina que construye**, en el volumen de Docker, sin
  cifrar. En un PC de verdad habría que ponerlas en el firmware (modo Setup), y eso no se ha
  probado.
- **La prueba del navegador no se repitió**: el hito K no toca `ui/`.

## Hito L · la raíz verificada: el sistema, de solo lectura y firmado bloque a bloque (fijado el 2026-11-05, antes de construirlo)

El hito K encadena la firma del firmware al núcleo, al `initrd` y a la línea de arranque, pero
no a la ranura: con el disco en la mano se puede cambiar un fichero del sistema (lo dice K). El
hito L la encadena también. Cada bloque de la ranura que se lee se comprueba contra un árbol de
hashes cuya raíz va en la UKI firmada, y el sistema no puede escribir en su propia ranura.

dm-verity, overlayfs, `dmsetup` y `veritysetup` son de la base Linux de Hélix Live. Lo de Hélix
es qué se verifica, dónde vive lo que cambia, y comprobarlo.

**Diseño**:
- **Cada ranura lleva su sistema de ficheros y, detrás, su árbol de hashes** (dm-verity: SHA-256
  de cada bloque de 4 KiB, con sal).
  - La raíz del árbol va en la línea de arranque de la UKI de esa versión (`helix.verity=`),
    firmada con ella: la misma UKI sigue sirviendo en cualquier disco (K3), porque la raíz es del
    contenido, no del disco.
  - El sistema de ficheros sigue siendo ext4, ahora de solo lectura, y algo más pequeño que la
    ranura, para que quepa el árbol.
- **El `initrd` monta la ranura a través de dm-verity** (`helix-root`, el guion del hito K).
  - Un bloque que no cuadra no se entrega nunca: el núcleo reinicia (`restart_on_corruption`), y
    en una versión con intentos, ese intento cuenta (hito J).
  - Sin `helix.verity` en la línea de arranque, no hay raíz.
- **La raíz se monta de solo lectura, y lo que el sistema escribe va a la memoria o a Datos.**
  - `/etc` y `/var` se escriben en memoria por encima de la ranura (overlayfs sobre tmpfs, desde el
    `initrd`), y vuelven a ser los de la imagen en cada arranque. `/tmp` va en memoria.
  - Lo que tiene que durar ya vive en Datos (hito J): `/var/lib/helix`, `/var/lib/private`,
    `/home` y lo que eligió el asistente. Se añade `/srv`, los datos del servicio protegido.
  - La identidad de la máquina (`machine-id`) sale del PARTUUID de Datos: la misma en cada
    arranque y en las dos ranuras, y otra en un disco instalado.
- **`helix-update` escribe la imagen tal cual.** Ya no repara ni renombra el sistema de ficheros
  después de escribirlo (`e2fsck`, `e2label`): cambiaría lo firmado.
- **`helix-install` copia la ranura en uso byte a byte**, no fichero a fichero: la del disco
  instalado es la misma que la UKI nombra.

**Cómo se comprueba**:
- `helix-updatecheck` dice, en cada arranque:
  - qué hay debajo de `/`;
  - la tabla de dm-verity;
  - si root puede escribir en `/usr`;
  - la identidad de la máquina;
  - si sigue ahí lo que el arranque anterior escribió en `/etc` y `/var`.
- `os/verity-test.sh` cambia bytes de una ranura desde fuera y arranca.
- `update-judge.py verity` lo juzga todo, también la verificación de cada ranura desde fuera
  (`veritysetup verify`).

En una máquina virtual, con Secure Boot y sin red:

| # | Criterio |
|---|---|
| L1 | **La raíz es la firmada.** En cada arranque del disco live y del instalado, `/` es un dispositivo dm-verity sobre la ranura de la entrada que arrancó, con la raíz de hashes de su UKI, y está montada de solo lectura: root no puede escribir en `/usr`. Desde fuera, cada ranura escrita verifica entera contra la raíz de hashes de su UKI: la de la construcción, las que escribió `helix-update` y la que copió `helix-install` |
| L2 | **Un byte cambiado no se usa.** Con un byte cambiado en la ranura, dentro del programa helix, y, en otra prueba, uno en el árbol de hashes, el núcleo dice que el bloque no cuadra y reinicia. helix no llega a correr en ese arranque |
| L3 | **Y deja paso a la otra ranura.** La versión 2, escrita en B por `helix-update`, con un byte cambiado en B antes de arrancarla: tres intentos, que para dm-verity. Después, el equipo vuelve solo a la versión 1 en A, que dice que la actualización no arrancó bien, y no se pierde nada de la persona |
| L4 | **Lo del sistema vuelve a la imagen; lo de la persona se queda.** Lo que root escribe en `/etc` y en `/var` en un arranque ya no está en el siguiente. La identidad de la máquina es la misma en todos los arranques del disco live, en sus dos ranuras, y otra en el instalado. Lo de Datos se queda (J3) |
| L5 | **Lo demás, igual.** A, C, D, G, H, I, J y K se siguen cumpliendo con la raíz verificada en `INSTALL=1 bash os/os.sh`, y la instalación del hito B arranca y pasa las mismas comprobaciones |

**Lo que el hito L no cubre, y se dice**:
- **Se verifica lo que se lee, cuando se lee.** No se lee la ranura entera en cada arranque: un
  bloque cambiado que nadie lee no se descubre.
- **Una ranura sin intentos (la que ya arrancó bien) con un byte cambiado reinicia una y otra
  vez.** No hay a qué volver: la vuelta atrás del hito J solo mira las versiones con intentos.
  Hace falta una entrada de rescate (otro hito).
- **Datos no está verificado ni cifrado.** Es lo que cambia, y de la persona. Lo aprendido
  (hito C) vive ahí: con el disco en la mano se puede cambiar.
- **Una UKI sin firmar en la ranura nueva sigue sin volver sola** (hallazgo del hito K).

**Resultado (2026-11-05): cumplido**, los cinco criterios, en la segunda pasada de
`INSTALL=1 bash os/os.sh` (1 h 15 min). La primera se paró en el segundo arranque por un error
mío, y se cuenta abajo. Los brutos están en [`evidence/hito-l/`](evidence/hito-l/):
- `machine.txt`: la segunda pasada, entera;
- el puerto serie de cada arranque, en `boot1` a `boot3`, `update/`, `install/` y `secure/`;
- `verity/`:
  - los arranques con bytes cambiados (`l2-data`, `l2-tree`, `l3-update`, `l3-back`);
  - qué byte se cambió en cada uno (`l2-data.json`, `l2-tree.json`, `l3-changed.json`);
  - lo que dijo cada arranque de su raíz (`verified-boots.json`);
  - la verificación de cada ranura desde fuera (`slots-from-outside.json`);
- la primera pasada, en `pasada-1/`.

| # | Resultado |
|---|---|
| L1 | ✓ Hay 10 arranques con registro: 9 del disco live, en sus dos ranuras, y 1 del instalado. En todos, `/` es `/dev/mapper/helix-root`: dm-verity sobre la partición de la ranura de la entrada, con la raíz de hashes, la sal y los 647 168 bloques de la línea de arranque de su UKI. Está montada `ro`, y su estado es «V» (ningún bloque malo). Cuando root intenta escribir en `/usr`: «Read-only file system». Desde fuera, `veritysetup verify` pasa en las cuatro ranuras con entrada: la de la construcción (versión 1), las dos que escribió `helix-update` (la 2 en B y la 3 en A) y la que copió `helix-install` (la 2) |
| L2 | ✓ **Un byte del primer bloque de `/usr/bin/helix`** (el bloque 22 347 de A): «device-mapper: verity: 253:2: data block 22347 is corrupted» y «Restarting system with command 'dm-verity device corrupted'», a los 56 s, antes de que arrancara helix. **Un byte del árbol** (su primer bloque, el 647 168): «metadata block 647168 is corrupted», a los 18 s, en el `initrd`, la primera vez que se lee la ranura. En ninguno de los dos casos corre helix ni ningún chequeo |
| L3 | ✓ `helix-update` escribió la versión 2 en B (`helix-b+3.efi`), y la máquina se apagó. Con un byte cambiado en el mismo bloque de helix, pero en B, arrancaron cuatro núcleos en una máquina. dm-verity paró los tres intentos de B en el bloque 22 347. El cuarto fue la versión 1 en A, que dijo «version 2 did not come up well in 3 tries: back on version 1 (slot A) by itself», y la entrada quedó `helix-b+0-3.efi`. Lo de la persona sigue igual: lo aprendido, el fichero de G4, el teclado `es`, la zona `Europe/Madrid` y la contraseña, que abre el escritorio |
| L4 | ✓ En cada arranque, root escribió una marca en `/etc` y otra en `/var`, y ninguna seguía en el arranque siguiente. `/etc` y `/var` son `overlay` en todos. La identidad de la máquina es la misma en los 9 arranques del disco live, en sus dos ranuras (`c76e0792…`), y otra en el instalado (`228bbd28…`): cada una es el PARTUUID de su Datos. J3, que mira lo de Datos, pasa |
| L5 | ✓ Los arranques 1 a 3 (A, C, D, G, H, I) pasan: el 1 aprende y el 2 no vuelve a aprender. J pasa 6 de 6 y K, 6 de 6; el `initrd`, que ahora tiene 541 ficheros, se abrió entero en K6. La instalación pasa J7 y arranca con las mismas comprobaciones, y cada disco arranca su propia ranura con el otro conectado (K3) |

**Lo que cambió del diseño fijado**:
- **La partición que hay debajo de dm-verity sale de sysfs** (`/sys/block/dm-*/slaves`), no de
  `lsblk`. Lo cuenta la lectura honesta.
- **Si Datos no está en el disco de la raíz, su montaje falla**, y con él los montajes de dentro.
  No estaba en el diseño: lo pidió la primera pasada.
- **systemd-fsck-root está enmascarado.** Además, `/etc/.updated` y `/var/.updated` van en la
  imagen, para que systemd no rehaga sus cachés (hwdb, ldconfig) en cada arranque.
- **El sistema de ficheros de las dos ranuras se llama igual, `helix-system`.** Qué ranura es lo
  dice la partición (GPT).

**Lectura honesta**:
- **La primera pasada se paró en el segundo arranque, por un error mío.**
  - `lsblk -d` no da la partición que hay debajo de un dispositivo de device-mapper: con `-d` no
    lee sus esclavos. El generador `helix-disk` no encontró el disco, y no montó ni Datos ni la
    partición EFI.
  - Lo grave: los montajes de dentro de Datos salieron igual. systemd crea el origen de un montaje
    `bind` que no existe, y con `/var` en memoria, lo creó en memoria. El primer arranque lo pasó
    todo con lo de la persona en memoria. El segundo volvió a aprender, y la prueba lo pilló.
  - Ahora la partición sale de sysfs, y si falta Datos, el arranque falla a la vista.
- **Arranca algo más lento.** helix empieza a vigilar (SELFTEST) a los 206 s en el primer
  arranque, frente a 198 s en el hito K, y a los 76 s en el segundo, frente a 67 s. Es un solo
  arranque de cada, en una máquina emulada sin KVM, con el SHA-256 de dm-verity en software
  («sha256-generic»): no es una medida.
- **Al apagar, systemd no puede desmontar el `/var` en memoria** («Failed unmounting var.mount»)
  ni cerrar dm-verity. Pasa en todos los apagados, y no se pierde nada: Datos se desmonta antes,
  bien.
- **Una ranura sin intentos con un byte cambiado reinicia una y otra vez**, como se dijo al
  fijarlo. L2 la para en el primer reinicio.
- **Se verifica lo que se lee.** L2 cambia un bloque que se lee en cada arranque. Uno que nadie lee
  no se descubre hasta que alguien lo lea.
- **La prueba del navegador no se repitió**: el hito L no toca `ui/`.

## Hito M · el rescate: una ranura rota no deja el equipo atascado (fijado el 2026-11-05, antes de construirlo)

Los hitos J, K y L dejaron tres huecos, dichos en su día:
- **Una ranura que ya arrancó bien no cuenta sus intentos** (L). Si deja de arrancar, por
  ejemplo con un byte cambiado, el equipo la intenta una y otra vez.
- **Una UKI que el firmware rechaza no deja paso a la otra ranura** (K). systemd-boot le devuelve
  el error al firmware, y el firmware se para.
- **Con las dos ranuras rotas no hay a qué volver**, ni con qué arreglarlo sin reinstalar y
  perder Datos.

El hito M los cierra: cada arranque cuenta, también el de una UKI rechazada. Y si ninguna
ranura tiene intentos, arranca una entrada de rescate: dice qué pasa y puede escribir una versión
desde un disco de actualización.

systemd-boot (con su `reboot-on-error`), el núcleo y el `initrd` son de la base Linux de Hélix
Live. Lo de Hélix es cuándo cuenta un arranque, qué hace el rescate y comprobarlo.

**Diseño**:
- **Cada arranque cuenta.**
  - Al arrancar bien (`helix-health`, hito J), la entrada de la ranura recupera sus 3 intentos
    (`helix-b+3.efi`), en vez de quedarse sin contador. Lo hace `helix-boot-good`, en lugar de
    `systemd-bless-boot`.
  - Una ranura que ya arrancó bien y deja de arrancar gasta sus 3 intentos como una versión
    nueva, y el equipo vuelve a la otra.
  - Datos guarda qué versión arrancó bien en cada ranura, para decir «ya no arranca» y no «no
    arrancó».
- **Una UKI rechazada también cuenta.**
  - systemd-boot pasa a ser el de Ubuntu 26.04 (systemd 259): solo su programa EFI, firmado
    con db, como en K.
  - Desde la 258, con `reboot-on-error auto`, si el firmware rechaza la UKI de una entrada con
    intentos, systemd-boot reinicia en vez de devolverle el error al firmware. El intento cuenta.
- **La entrada de rescate** (`helix-rescue.efi`): una UKI firmada con db, con el mismo núcleo y
  el mismo `initrd` que la versión del disco, y `helix.rescue` en su línea de arranque.
  - systemd-boot la pone detrás de toda ranura con intentos y delante de las que no tienen. Así
    arranca sola cuando ninguna ranura tiene intentos, y también se puede elegir en el menú de
    systemd-boot.
  - Corre desde la memoria, en el `initrd`, y no monta ninguna ranura ni Datos.
  - De cada ranura dice, en la pantalla y en el puerto serie:
    - qué versión tiene;
    - cuántos intentos le quedan;
    - si su UKI la firmó db;
    - si sus bloques cuadran con la raíz de hashes de esa UKI, y cuál no.
  - Busca discos de actualización y comprueba cada uno como `helix-update`: la firma de
    `SHA256SUMS`, la UKI firmada con db y el SHA-256 de cada pieza. La versión no puede ser más
    vieja que la más nueva del disco.
  - Con una tecla, escribe una actualización comprobada en una ranura que no cuadra, con 3
    intentos, y reinicia. Si las dos cuadran, la escribe en la de versión más vieja. Con otra
    tecla, apaga. Si no se pulsa nada, espera y no reinicia.
  - Lo que escribió queda en la partición EFI, para que la versión que arranque lo diga.
- `helix-install` copia también la entrada de rescate.

**Cómo se comprueba**: `os/rescue-test.sh`, en `bash os/os.sh`, sobre copias del disco del primer
arranque. La versión 2 se escribe en B y arranca bien. Después:
- M1: se cambia un byte en B, dentro de helix;
- M2: en otra copia de ese disco, se cambia un byte en la UKI de B;
- M3 y M4: después de M1, se cambia también un byte en A. La máquina arranca con dos discos de
  actualización conectados: uno sin firma y la versión 2.

`update-judge.py rescue` lo juzga.

En una máquina virtual, con Secure Boot y sin red:

| # | Criterio |
|---|---|
| M1 | **Lo que ya arrancó bien también cuenta.** Al arrancar bien, la entrada de la versión 2 en B vuelve a tener 3 intentos (`helix-b+3.efi`). Con un byte cambiado en B, dentro de helix, dm-verity para tres intentos. Después, el equipo vuelve solo a la versión 1 en A, que dice que la 2 arrancó bien antes y ahora no. No hay un cuarto intento de B |
| M2 | **Una UKI rechazada también deja paso.** Con un byte cambiado en la UKI de B (la versión 2, que arrancó bien), el firmware la rechaza tres veces, y systemd-boot reinicia cada vez en vez de pararse. Después arranca la versión 1 en A, que lo dice. El núcleo de B no llega a correr |
| M3 | **Con las dos ranuras rotas, arranca el rescate, solo.** Con un byte cambiado también en A, después de los tres intentos de A arranca la entrada de rescate, sin montar ninguna ranura ni Datos. De cada ranura dice, en la pantalla y en el puerto serie: su versión, que no le quedan intentos, que su UKI la firmó db, y qué bloque no cuadra (el que se cambió). Después espera 3 minutos sin reiniciar |
| M4 | **El rescate arregla desde un disco de actualización.** Rechaza el disco sin firma, y dice por qué. Ofrece la versión 2 y, con la tecla, la comprueba entera, la escribe en una ranura que no cuadra, con 3 intentos, y reinicia. La versión 2 arranca bien desde esa ranura y dice que la escribió el rescate. Lo de la persona sigue igual (J3) |
| M5 | **Lo demás, igual.** A, C, D, G, H, I, J, K y L se siguen cumpliendo en `INSTALL=1 bash os/os.sh`, con systemd-boot 259 y la entrada de rescate en el disco. Cambia, y se fija aquí, lo que J4 llamaba marcar buena: la entrada recupera sus 3 intentos en vez de quedarse sin contador. Por eso el juez mira cada entrada por su ranura y su contenido, no por su nombre exacto (J1, J2, J4, J7 y K2). La instalación lleva la entrada de rescate, arranca y pasa las mismas comprobaciones |

**Lo que el hito M no cubre, y se dice**:
- **Una entrada sin intentos que el firmware rechaza** (una puesta a mano sin contador, o la del
  rescate): con `auto`, systemd-boot no reinicia, y el firmware se para, como en K. Así no hay
  bucle, pero tampoco arranque.
- **Volver a la versión anterior a mano**, que echaba en falta el J. Desde el menú de
  systemd-boot se puede arrancar la otra ranura una vez, pero el rescate no la deja fijada.
- **El rescate no se actualiza**: es el de la versión con la que se construyó o se instaló el
  disco.
- **La partición EFI se escribe en cada arranque**: systemd-boot y `helix-boot-good` renombran
  la entrada. Un corte de luz justo entonces podría estropear la partición EFI, y eso no se
  prueba.
- **Fuera de QEMU, el rescate no se ha probado**: solo con su teclado PS/2 y su pantalla.
- **La pantalla del rescate está en español**, como el escritorio. El puerto serie, en inglés.

**Resultado (2026-11-06): cumplido**, los cinco criterios, en la sexta pasada de
`INSTALL=1 bash os/os.sh` (2 h 2 min). Las cinco primeras fallaron, y se cuenta abajo. Antes y
entre ellas hubo seis sondas. Los brutos están en [`evidence/hito-m/`](evidence/hito-m/):
- `machine.txt`: la sexta pasada, entera;
- el puerto serie de cada arranque, en `boot1` a `boot3`, `update/`, `install/`, `secure/` y
  `verity/`;
- `rescue/`:
  - los arranques del hito (`m-update`, `m-good`, `m1`, `m2` y `m3`, que es M3 y M4 en una sola
    máquina), con la pantalla del rescate (`m3/rescue.png`);
  - qué byte se cambió en cada caso (`m1-changed.json`, `m2-changed.json`, `m3-changed-a.json`,
    `m3-changed-b.json`);
  - el disco leído desde fuera después de cada uno (`*-disk.json`) y lo que escribió cada arranque
    en Datos (`*-facts.jsonl`);
  - la espera de M3 (`m3-wait.json`) y las ranuras verificadas desde fuera después de M4
    (`m3-slots.json`);
- las pasadas que fallaron, en `pasada-1/` a `pasada-5/`;
- las sondas, en `sonda/` y `sondas/`;
- el primer arranque de la imagen del hito L como vara de medir de I5, en `vara-l/`.

| # | Resultado |
|---|---|
| M1 | ✓ La versión 2 arrancó bien en B, y `helix-boot-good` dijo «its entry has its 3 tries again (helix-b+2-1.efi -> helix-b+3.efi)». Con un byte cambiado en B, dentro de helix (el bloque 34 125), dm-verity paró tres arranques en ese bloque. El cuarto núcleo de la máquina fue la versión 1 en A, que dijo «version 2 in slot B came up well before, but did not in 3 tries now: back on version 1 (slot A) by itself». La entrada de B quedó `helix-b+0-3.efi`, sin un cuarto intento |
| M2 | ✓ Con el byte 20 000 000 de `helix-b+3.efi` cambiado, el firmware la rechazó tres veces: «Error loading EFI binary \EFI\Linux\helix-b+2-1.efi: Access denied», y después `+1-2` y `+0-3`. Las tres veces, systemd-boot dijo «Failed to start boot entry. Rebooting in 5s.». El único núcleo que arrancó en esa máquina fue el de la versión 1 en A, que dijo lo mismo que en M1 |
| M3 | ✓ Con el bloque 34 125 cambiado también en A, dm-verity paró seis arranques (los de B y los de A), y el séptimo núcleo fue el del rescate, que dijo «no slot has tries left: the rescue booted by itself». De cada ranura dijo su versión, «0 of 3 tries left», «its UKI is signed with db» y «data block 34125 does not match its root hash». En la pantalla: «Ranura A: versión 1; le quedan 0 de 3 intentos; su UKI la firmó tu clave; el bloque 34125 no cuadra con su firma.», y lo mismo de B con la versión 2. Solo tenía montadas la partición EFI y los dos discos de actualización. Esperó 3 minutos: los mismos 7 núcleos, QEMU en marcha, un solo «waiting», y el SHA-256 de Datos igual al principio y al final |
| M4 | ✓ Rechazó `/dev/vdb` («SHA256SUMS has no signature») y ofreció la versión 2 de `/dev/vdc`. Con `e` e Intro, la comprobó entera («version 2 checked (signed, its UKI too, every piece)»), la escribió en A con `helix-a+3.efi` (de las dos ranuras que no cuadran, la de versión más vieja) y reinició. El núcleo siguiente fue la versión 2 en A, que dijo «the rescue wrote it from /dev/vdc» y arrancó bien. Desde fuera, A verifica entera. Lo de la persona sigue igual: lo aprendido, el fichero de G4, el teclado `es`, la zona `Europe/Madrid` y la contraseña, que abre el escritorio (200) |
| M5 | ✓ Los arranques 1 a 3 (A, C, D, G, H e I) pasan, con I5 a 14 s del final del aprendizaje. J pasa 6 de 6, K 6 de 6 y L 5 de 5. La instalación lleva `helix-a+3.efi`, `helix-rescue.efi` y `reboot-on-error auto`, y arranca y pasa las mismas comprobaciones (J7, K3) |

**Lo que cambió del diseño fijado**:
- **El rescate reinicia y apaga con el `sysrq` del núcleo.** El `reboot` de klibc sale con 0 sin
  reiniciar (pasada 1 y sonda 2).
- **`helix-boot-good` entra en `/efi` por el automontaje**, sin `RequiresMountsFor`, y vuelve a
  ejecutar `helix-update-report` cuando el arranque fue bien.
- **La prueba de K2 quita también la entrada de rescate** de la partición EFI. systemd-boot pone una
  entrada de texto (sin clave de orden) detrás de la UKI del rescate, y con ella el núcleo de Ubuntu
  ni se intentaba.
- **El juez de K2 acepta el mensaje de systemd-boot 259** («Error loading EFI binary …»).
- **En K3, el arranque del disco live espera a BOOT-GOOD y USER**: el registro de
  `helix-updatecheck` llega ahora después de `helix-boot-good`.
- **En la prueba del hito, la contraseña se queda en m-good** (la credencial `helix.keep-password`),
  para que M4 la encuentre después del rescate.

**Lectura honesta**:
- **Seis pasadas y seis sondas.**
  - **La sonda 1**, antes de la pasada 1: el rescate arranca solo, comprueba una ranura entera,
    rechaza un disco sin firma y apaga con una tecla.
  - **La pasada 1** dio M1, M2 y M3. Fallaron M4 y M5, por errores míos:
    - J3: `helix-update-report` se ordenaba tras `systemd-bless-boot`, ahora enmascarado. Informaba
      antes de saber si el arranque iba bien, y la prueba no abría el escritorio con la contraseña.
    - K2: el mensaje nuevo de systemd-boot, y el núcleo de Ubuntu que ni se intentaba.
    - K3: la prueba cortaba el arranque antes de que `helix-updatecheck` escribiera su registro.
    - M4: el rescate escribió la versión 2 en A, que verifica entera desde fuera, pero no reinició y
      se quedó esperando otra vez.
  - **Las sondas 2 a 6** buscaron por qué `helix-boot-good` no corría después del rescate. Creí que
    era un ciclo de orden, y no lo era. La sonda 5, con el registro de depuración de systemd, lo
    enseñó: la partición EFI se desmonta sola tras 2 minutos sin uso, y esa parada cancelaba el
    trabajo de `helix-boot-good` cuando el arranque iba lento. La sonda 6 lo pasó entero.
  - **Las pasadas 2, 3 y 4** se pararon en el primer arranque, en I5 (hito I).
    - El escritorio se cargó cuando el aprendizaje, de 120 s, ya había acabado, y el asistente no
      llegó a decir cuánto le faltaba.
    - El margen de I5 venía bajando: 42 s en K, 31 s en L y 27 s en la pasada 1.
    - Esas horas el equipo estaba más cargado: un vídeo en marcha, la CPU al 20-48 %.
    - **La vara de medir**: la imagen del propio hito L, arrancada esa misma noche, pasó I5 con «Me
      quedan 0:00». Hasta el autotest de helix, M y L iban igual (231 s y 233 s). Que I5 pase o no
      depende entonces de cuándo cae el informe de la página, que llega cada 15 s.
    - Lo que añade el M: el `initrd` lleva las herramientas del rescate y es algo más grande.
    - La pasada 4 se lanzó por un error mío: PowerShell no ejecuta ficheros `.ps1` en este equipo,
      y la espera a que el equipo estuviera tranquilo no esperó.
  - **La pasada 5** lo dio todo menos M4, y M4 solo por la contraseña. Al volver a ejecutar
    `helix-update-report`, m-good ya cuenta la actualización como llegada, y la prueba quitó ahí la
    contraseña, antes de M3.
  - **La pasada 6**, con el equipo tranquilo (la CPU al 12 %), las pasó todas.
- **Que un arranque bueno vuelva a contar sus intentos escribe la partición EFI en cada arranque.**
- **El rescate tarda poco con una ranura rota y bastante con una entera**: la lee entera a través
  de dm-verity (en la sonda 1, 2,5 GB en menos de un minuto en QEMU).
- **Las teclas del rescate las manda el monitor de QEMU**: no se ha probado con una persona ni
  fuera de QEMU.
- **Perdí las fotos de los primeros arranques de las pasadas 2 y 3** al pasar a LF los ficheros de
  texto de las pruebas. Sus puertos serie están.
- **La prueba del navegador no se repitió**: el hito M no toca `ui/`. «Acerca de este equipo» enseña
  el texto del estado nuevo, `rescued`, como cualquier otro.
