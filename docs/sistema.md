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
| **Firmware y arranque** | Arranque verificado: cadena de confianza del firmware a cada componente, con firmas que el propio usuario puede comprobar | Nada | Hélix Live arranca por UEFI con systemd-boot (hito A). Después, Secure Boot con claves del propio usuario (`sbctl`) y arranque medido con el TPM |
| **Núcleo** | Microkernel en Rust, seguridad por capacidades (fases 2 y 3) | El sistema inmune corre sobre Linux y su motor ya es `no_std` | El hito A usa el núcleo de Ubuntu (con BTF y el LSM BPF activado por la línea de arranque). El núcleo propio llega en la fase 2, con la puerta 1 cruzada |
| **Arranque del espacio de usuario (init)** | «Nada oculto: ningún servicio arranca sin que algo lo pida», «mínimo por defecto» | — | systemd por ahora. helix es su propia unidad, con un subárbol de cgroups **delegado** (`Delegate=yes`), así que no choca con systemd (`docs/despliegue.md`) |
| **Sistema inmune desde el arranque** | La capa inmune es parte del sistema, no un añadido | Solo en el contenedor del laboratorio | Hito A: helix arranca con el sistema y vigila desde el primer momento, con sensor y bloqueo en el kernel |
| **Instalador** | — | Nada | Hito B: `helix-install` desde el sistema en vivo (particiones GPT, ESP, raíz y cargador) a otro disco, y arrancar desde él |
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

## Hito B · instalar desde el arranque (después del A)

`helix-install <disco>`, desde Hélix Live, hace esto:

1. Particiona en GPT: una ESP y la raíz.
2. Formatea y copia el sistema.
3. Instala systemd-boot con una entrada que apunta a la raíz por su PARTUUID.

**Criterio**: la máquina virtual arranca **solo** desde el disco instalado, y A2–A4 se
siguen cumpliendo.
