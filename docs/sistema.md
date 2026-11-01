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
| **Firmware y arranque** | Arranque verificado: cadena de confianza del firmware a cada componente, con firmas que el propio usuario puede comprobar | Arranque UEFI con systemd-boot (hito A), sin firmas todavía | Secure Boot con claves del propio usuario (`sbctl`) y arranque medido con el TPM |
| **Núcleo** | Microkernel en Rust, seguridad por capacidades (fases 2 y 3) | El sistema inmune corre sobre Linux y su motor ya es `no_std` | El hito A usa el núcleo de Ubuntu (con BTF y el LSM BPF activado por la línea de arranque). El núcleo propio llega en la fase 2, con la puerta 1 cruzada |
| **Arranque del espacio de usuario (init)** | «Nada oculto: ningún servicio arranca sin que algo lo pida», «mínimo por defecto» | — | systemd por ahora. helix es su propia unidad, con un subárbol de cgroups **delegado** (`Delegate=yes`), así que no choca con systemd (`docs/despliegue.md`) |
| **Sistema inmune desde el arranque** | La capa inmune es parte del sistema, no un añadido | **Hito A cumplido**: helix arranca con el sistema y bloquea en el kernel desde el primer momento | Aprender en la propia máquina en el primer arranque: un perfil traído de fuera congela el servicio al arrancar |
| **Instalador** | — | **Hito B cumplido**: `helix-install` desde Hélix Live, probado en una máquina virtual | Un asistente gráfico para elegir el disco; cifrado |
| **Discos y sistema de ficheros** | Sistema base **inmutable** de solo lectura | — | Primero ext4, para el hito B. Después, la raíz en una imagen de solo lectura (EROFS o squashfs) con `/var` y `/home` aparte, y cifrado LUKS2 atado al TPM |
| **Actualizaciones** | Atómicas, con reversión automática si fallan | — | Dos ranuras A/B de la imagen base: la nueva se escribe en la que no está en uso y, si no arranca, se vuelve a la anterior |
| **Configuración** | El estado del sistema se describe de forma declarativa; todo cambio se puede deshacer | La composición declarativa del escritorio, con historial (`ui/`) | Una composición del sistema entero (servicios, políticas, capacidades) con el mismo historial |
| **Usuarios y permisos** | Sin root todopoderoso: cada proceso nace sin permisos y recibe las capacidades que su manifiesto declara y el usuario aprueba | Capacidades de las apps de la shell (prototipo) y la ley de helix (LSM BPF) | Manifiestos de capacidades para los servicios, aplicados por la ley en el kernel |
| **Primer arranque** | — | — | Asistente: idioma y teclado, usuario, cifrado y aprendizaje inicial del sistema inmune («lo propio» de esa máquina) |
| **Red** | Cero telemetría: nada sale sin una acción explícita | La shell lo impone por CSP; helix no tiene red (R9) | La imagen arranca sin red: ni hora por NTP ni actualizaciones automáticas sin pedirlo |
| **Gráficos y escritorio** | Entorno gráfico propio y ligero (perfil local) | La shell, en el navegador | Una sesión gráfica mínima que arranque directamente en la shell (un compositor Wayland en modo quiosco) |
| **Controladores** | Drivers como procesos aislados, reiniciables (núcleo propio) | Los de Linux | Hasta el núcleo propio, los de Linux, igual que el whitepaper propone para la compatibilidad |
| **Compatibilidad** | POSIX, binarios de Linux, OCI, WebAssembly | — | Llega con el núcleo propio; hoy todo es Linux |
| **Recuperación** | Todo es reversible | — | Entrada de arranque de rescate y la ranura anterior de A/B |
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
- `helix-desktop.service` abre en tty1 una sesión de logind para el usuario `helix`, sin
  contraseña ni gestor de sesiones. En ella corre cage, un compositor Wayland de quiosco, y
  dentro una sola ventana a pantalla completa con WebKitGTK (`desktop/kiosk.py`). Todo se
  dibuja en la CPU (simpledrm sobre el framebuffer del firmware), así que no hace falta GPU.
- La ventana se niega a navegar fuera de 127.0.0.1:8090 y a abrir ventanas nuevas. La
  propia página prohíbe por CSP cualquier petición fuera.
- `helix top` pasa a la segunda consola (Ctrl+Alt+F2).
- En la imagen de prueba, `helix-desktopcheck.service` comprueba D2 y D3 desde dentro y
  `boot-test.sh` hace la captura de D1. Para D3, la página intenta una vez llegar a una
  dirección de documentación (198.51.100.7, RFC 5737): primero con `fetch` y después
  navegando. Además se miran los sockets abiertos de la sesión.
- `os/kiosk-try.sh` prueba la sesión sin máquina virtual: cage en una salida sin pantalla,
  dentro de un contenedor.
