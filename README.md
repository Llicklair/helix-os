# Hélix OS

**Un sistema operativo libre, unificado e inmune.** La visión completa está en el
[whitepaper](docs/whitepaper.pdf): microkernel en Rust con seguridad por capacidades,
cero telemetría y un sistema inmune en dos capas, una **innata** (reglas deterministas) y
otra **adaptativa** (una IA que aprende lo propio de cada máquina y *solo puede
endurecer, nunca conceder*).

Este repositorio empezó por donde dice la hoja de ruta: **fase 1, el sistema inmune
sobre Linux con eBPF**, antes de escribir un núcleo. Después llegó el núcleo propio, y el
motor (`no_std`) corre ya dentro de él.

> **Estado (2026-12-03)**: fase 1 construida y medida contra criterios fijados antes de
> medir ([`docs/fase1.md`](docs/fase1.md)). Resultados en
> [`docs/evidencia.md`](docs/evidencia.md):
> - Puerta 1a (ADFA-LD, ataques reales grabados): **no cruzada**. Detecta el 100 % de
>   los ataques, pero los falsos positivos quedan en el 1,05–1,19 % frente al ≤ 1 % pedido.
> - Puerta 1a′ (PLAID, datos nuevos): **no cruzada**, por el lado contrario. Hay pocos
>   falsos positivos (0,35 %), pero solo el 21,5 % de las trazas de ataque llega a limitar;
>   AUC 0,926.
> - Puerta 1b (laboratorio eBPF en vivo): **cruzada en el segundo intento**. Detecta los 5
>   ataques reales con 0 falsos positivos en 300 s de tráfico legítimo no visto.
> - Puerta 1b′ (laboratorio ampliado): **cruzada**. Con nginx, un trabajador y una copia de
>   seguridad periódica además del servicio, hay **0** falsos positivos en **60 minutos**
>   de tráfico no visto (37 405 peticiones). Detecta 5/5 ataques y contiene 6/6.
> - Mejora 1 (la ley bloquea en el kernel con LSM-BPF): **cumplida**. La contención sube
>   de 4 a **6 de 6** ataques; el traversal y la persistencia se paran antes de la
>   llamada, y el bloqueo no sale de los cgroups vigilados.
> - Mejora 2 (sensor CO-RE propio en vez de bpftrace): **cumplida**. No pierde ninguna
>   llamada hasta 3 M/s (bpftrace pierde el 65 % a 1 M/s) y el laboratorio sale igual
>   de bien. Al cambiar de sensor salieron tres fallos de seguridad del anterior, ya
>   cerrados: un nombre de fichero podía fabricar líneas del bus, un byte que no es
>   UTF-8 dejaba ciego al vigilante, y las rutas que aún no estaban en memoria llegaban
>   vacías.
> - Mejora 4 (el motor, más rápido sin cambiar ni un resultado): **cumplida**. Pasa de
>   0,93 a **3,0 M llamadas/s** en un hilo, con resultados idénticos byte a byte.
>
> - **Hélix Live** (`os/`, `docs/sistema.md`): una imagen UEFI sobre el núcleo Linux 6.8
>   de Ubuntu, el andamio de la fase 1. Arranca vigilando y aprende lo propio de cada
>   máquina en su primer arranque. Abre directamente el escritorio de Hélix y se
>   **instala desde el arranque** en otro disco. La primera vez, un asistente pregunta el teclado,
>   la zona horaria, tu nombre y la contraseña, lo aplica en el equipo y explica lo que el sistema
>   inmune está aprendiendo. **Se actualiza sin miedo**: la versión nueva va a la otra de sus dos
>   ranuras y, si no arranca bien, el equipo vuelve solo a la anterior, sin perder nada tuyo.
>   **Arranca verificado con tus claves**: Secure Boot solo con las tuyas, ninguna de Microsoft;
>   el firmware no arranca lo que no firmaste, y una actualización sin tu firma no se escribe.
>   **El sistema es de solo lectura y está firmado bloque a bloque**: un byte cambiado en el disco
>   no se usa, y una versión nueva tocada deja paso sola a la anterior. Lo que cambia el sistema
>   vuelve a la imagen en cada arranque; lo tuyo se queda.
>   **Si ninguna versión arranca, arranca el rescate**: dice qué le pasa a cada una y escribe una
>   versión firmada desde un disco de actualización, sin tocar lo tuyo.
>   Probado en una máquina virtual (hitos A-D y G-M).
> - **El núcleo de Hélix** (`kernel/`, `docs/nucleo.md`): un núcleo propio en Rust, con su
>   propio cargador UEFI y **ningún paquete de fuera**. Es híbrido: los drivers, los ficheros y
>   el servidor de pantalla van fuera, como procesos, y la personalidad Linux, dentro (decidido el
>   2026-11-04). Hitos N1 a N11 cumplidos:
>   - memoria, interrupciones y planificación con desalojo;
>   - tareas aisladas en el anillo 3, con llamadas al sistema;
>   - mensajes con capacidades, y la ley y el sistema inmune dentro del núcleo;
>   - **la personalidad Linux**: el BusyBox de Ubuntu, sin tocar, da en el núcleo de Hélix
>     la misma salida, byte a byte, que en Linux 6.8;
>   - **el disco y los ficheros, fuera del núcleo**: el driver virtio y el servidor de
>     ficheros son tareas del anillo 3. El disco usa un formato propio, helixfs, que guarda el
>     SHA-256 de cada fichero, y BusyBox lee de él lo mismo que Linux;
>   - **programas de Linux dinámicos, desde el disco**: el cargador y la glibc de Ubuntu, sin
>     tocar, cargan las coreutils de Ubuntu, que dan lo mismo que en Linux. El núcleo guarda
>     las páginas de los ficheros y las comparte entre programas: arrancar uno cuesta lo
>     mismo que en Linux;
>   - **procesos de Linux**: el `sh` de BusyBox lanza programas del disco (`fork`, `execve`,
>     `wait`), los une con tuberías y les manda señales, y da lo mismo que en Linux;
>   - **hilos y sockets locales de Linux**: el `sort` de Ubuntu ordena con varios hilos de la
>     glibc, y los procesos se hablan por sockets `AF_UNIX`, pasándose descriptores. Da lo mismo
>     que en Linux.
>   - **lo que Wine pide a Linux**: ficheros escribibles en una capa del servidor de ficheros,
>     encima del disco, con enlaces simbólicos, carpeta de trabajo, sockets con nombre y
>     `MAP_SHARED`; la pila alternativa de las señales, el registro GS de cada hilo y
>     `posix_spawn`. Y W^X también aquí: una página nunca es escribible y ejecutable a la vez, y
>     solo un programa con permiso puede alternarla. Da lo mismo que en Linux;
>   - **programas de Windows, sin tocar**: un programa de Rust para Windows y busybox-w32, sobre
>     el Wine de Ubuntu y la personalidad Linux, dan en el núcleo de Hélix la misma salida, byte
>     a byte, que en Windows 10. Wine corre en el anillo 3, y la ley alcanza a lo que abre;
>   - **el sistema sellado**, la primera idea de macOS: el núcleo lleva el sello de su disco (la
>     raíz del árbol de Merkle de helixfs), el servidor de ficheros comprueba cada fichero al
>     leerlo (un byte cambiado da un error, no un dato), el sistema es de solo lectura salvo sus
>     sitios de datos, y solo corren los programas del disco sellado;
>   - **instantáneas del disco y servicios bajo demanda**, las ideas segunda y tercera de macOS:
>     helixfs guarda hasta 32 estados del disco y vuelve a cualquiera escribiendo un bloque, y
>     `helix-launch` arranca cada servicio con la primera conexión a su socket (con el contrato de
>     la activación por socket de systemd) y vuelve a arrancar los que caen, sin tormentas;
>   - **perfiles de lo que cada programa puede hacer**, el *sandbox* de macOS: el disco sellado dice
>     qué puede leer, escribir, ejecutar y a qué puede conectar un programa, y lo demás se le niega.
>     Lo heredan sus hijos, no hay forma de quitarlo, y el servidor de ficheros lo aplica sobre la
>     ruta que alcanza, con los enlaces seguidos;
>   - **abrir un fichero, unas diez veces más barato**: el servidor de ficheros guarda en una caché
>     los bloques del disco que lee y las rutas que resuelve. Abrir, leer un byte y cerrar baja de
>     4,5 millones de ciclos a unos 410 000, sin ir al disco (Linux, en la misma máquina, unos
>     110 000). Y las pilas del núcleo se dan a cero, como en Linux.
>
>   Hasta N11, en 16 095 líneas. Su objetivo es **la unificación**: los programas y los drivers de
>   Linux y de Windows sobre un solo núcleo y un solo modelo de seguridad, con lo mejor de macOS
>   dentro (hitos N4 a N18). De macOS se toman sus ideas, no sus programas: sin un Mac no se
>   pueden hacer ni comparar (decidido el 2026-11-02).
>
>   Después de N11 (del 2026-11-04 al 2026-11-28):
>   - **la red, fuera del núcleo** (N15, **cumplido** el 2026-11-10): un driver y una pila propios,
>     como procesos del anillo 3, y los programas de Linux hablan por ella;
>   - **la pantalla, el teclado, el ratón y un servidor de Wayland propio** (N12): construido, pero
>     sus dos tandas medidas no cumplieron, y los criterios no se mueven;
>   - **el escritorio de Hélix sobre su propio núcleo** (N13): construido. En la pasada final del
>     2026-11-21, sus fotos salieron iguales byte a byte que las de Linux. Le falta su tanda;
>   - **un sistema de verdad** ([`docs/ampliacion.md`](docs/ampliacion.md)), en cuatro tandas:
>     drivers de NVMe, SATA, e1000, USB (teclado, ratón y memorias FAT32 y exFAT), PS/2,
>     `virtio-snd` e Intel HD Audio; un gestor de servicios, una API local y un servidor MCP con
>     los que un agente de IA ve el sistema y propone, pero solo una persona aprueba; usuarios sin
>     root, pseudoterminales, apagado por ACPI, un `/home` que se guarda y un instalador. El sistema
>     arranca en la pantalla de entrada, con ventanas, terminal, archivos, ajustes, red y sonido.
>     Corren programas de X11, de GNOME y de Windows con ventana, y un navegador propio sobre WebKit
>     por HTTPS. Instala paquetes de Ubuntu tras comprobar la firma del archivo y con la aprobación
>     de la persona.
>
>   Ninguna de esas piezas está **cumplida** todavía. Todas pasaron sus pruebas en la pasada final
>   (2026-11-21 y 22), pero cada una espera su tanda medida con el PC libre. En el arranque completo
>   pasó todo salvo una medida de rendimiento (M11.1), que con el PC cargado también falla en el
>   `main` de antes. Siguen abiertas las varias CPUs (mejora 13, rama `m13`) y el núcleo en un PC de
>   verdad (mejora 14, rama `m14`). Lo de `main` se ha probado en máquinas virtuales (QEMU sin KVM).
>   Todo `kernel/` suma hoy unas 84 000 líneas de Rust.
>
> - Puerta 1a″ (LID-DS 2021, con un modelo por programa, como trabaja en vivo):
>   **cumplida** en los tres escenarios. En la mitad de prueba: como mucho un 0,45 % de
>   falsas alarmas que frenan, y el 100 % de los ataques detectados.
>
> **La puerta 1, por cómo trabaja helix, queda cruzada**: offline con 1a″ y en vivo con
> 1b y 1b′. Con un único modelo general (ADFA-LD y PLAID, que no dicen qué programa hizo
> cada llamada) no se cruzó, y eso sigue dicho arriba.

## Qué hay

| Pieza | Qué hace |
|---|---|
| [`crates/helix-immune`](crates/helix-immune) | El motor inmune (`no_std`). Aprende lo propio de cada programa como un modelo de lenguaje de n-gramas de llamadas al sistema (Witten-Bell) y mide en bits cuánto se aparta cada proceso. Responde por grados: registrar → vigilar → limitar → aislar, con evidencia sostenida. Además tiene memoria inmunológica (reconoce al instante una amenaza ya confirmada), tolerancia (una persona confirma que algo era legítimo y pasa a ser propio) y una explicación legible de cada decisión. |
| [`crates/helix-policy`](crates/helix-policy) | La ley (`no_std`): reglas legibles como `no process can read /etc/shadow`, deterministas y nunca aprendidas. |
| [`crates/helix-audit`](crates/helix-audit) | Registro de auditoría encadenado con SHA-256 (`no_std`): editar, borrar o reordenar una entrada rompe la cadena. |
| [`crates/helix`](crates/helix) | El binario. Lectura del sensor, actuadores con cgroup v2 (limitar CPU, congelar en cuarentena guardando pruebas), `capture`/`learn`/`watch`, órdenes de personas (`revert`, `tolerate`, `confirm`) y la evaluación. |
| [`sensor/`](sensor) | El sensor eBPF (C + libbpf, CO-RE, GPL-2.0): cada llamada al sistema, bifurcación, exec, salida, apertura y conexión de los cgroups vigilados, en un único búfer en anillo para todas las CPU. Cuenta lo que no cabe y no deja que un nombre de fichero fabrique líneas. El script de bpftrace original sigue disponible con `--sensor bpftrace`, para comparar. |
| [`enforcer/`](enforcer) | El brazo de la ley en el kernel (C + libbpf, GPL-2.0): programas LSM-BPF que bloquean con `-EPERM` las aperturas y conexiones prohibidas *antes* de que surtan efecto, solo en los cgroups vigilados. |
| [`lab/`](lab) | Laboratorio en Docker: un servicio web vulnerable, tráfico legítimo y cinco ataques reales (traversal, shell inversa, minero, persistencia por SSH y reconocimiento). |

La regla de oro está en los tipos: el motor solo emite `Escalation`, cuyo único
constructor exige subir de nivel, y relajar una medida exige una `HumanAuthorization`
que solo crea el canal de órdenes de personas. Las diez reglas de diseño (R1–R10) están
en [`ARCHITECTURE.md`](ARCHITECTURE.md).

## Probarlo

Requisitos: Rust estable. Para el laboratorio, además Docker con un kernel Linux con
BTF (el de WSL2 6.x sirve).

```bash
bash check.sh                              # formato, lint, pruebas, no_std, reglas; 0 = verde

# Puerta 1a: ADFA-LD
bash lab/adfa.sh                           # descarga el conjunto de datos a lab/data/
cargo run --release -p helix -- eval adfa lab/data/adfa/ADFA-LD --half test

# Puerta 1b: el sistema inmune en vivo, con eBPF, contra ataques reales (~14 min)
bash lab/lab.sh mi-pasada                  # resultados en lab/out/mi-pasada/gate.md
ENFORCE=0 bash lab/lab.sh sin-bloqueo      # la misma pasada sin LSM-BPF (la ley solo reacciona)

# Mejora 2: el sensor, con verdad conocida y a carga alta
LAB_SCRIPT=sensor-selftest.sh bash lab/lab.sh autoprueba
LAB_SCRIPT=sensor-bench.sh bash lab/lab.sh banco         # ~10 min
```

En una máquina Linux, fuera del laboratorio, con `helix-sensor` en el `PATH` (se compila
en `sensor/` con `make`, contra el BTF del kernel):

```bash
helix capture --out normal.log --seconds 600       # actividad normal
helix learn --events normal.log --out state.json   # aprende y calibra
helix policy check policy.hx                       # qué bloquea el kernel y qué es reactivo
helix watch --state state.json --policy policy.hx --control /run/helix \
            --enforce /usr/local/bin/helix-enforcer
helix revert <pid> --why "falso positivo: copia de seguridad nocturna"
```

## Límites, dichos de frente

- **El kernel bloquea solo lo que puede expresar.** Rutas exactas, directorios `/**` y
  puertos se bloquean antes de la llamada. Los comodines a mitad de ruta y `exec` siguen
  siendo reactivos: se detectan cuando la llamada ya se hizo. Con `O_CREAT`, el fichero
  se crea vacío antes del bloqueo (falta el gancho `inode_create`), y `mkdir` y `rename`
  no están cubiertos.
- **Las acciones de vida muy corta escapan a la medida.** Si el proceso ya terminó cuando
  llega la decisión, solo queda la auditoría.
- **El motor va en un solo hilo**: puntúa unos 3 M llamadas/s (i7-8700, binario de
  Linux), tras la mejora 4. Por encima de eso, el sensor no pierde nada, pero la cola
  hacia el motor crece sin límite, y con ella el retraso y la memoria.
- **Cada llamada vigilada pasa por un programa BPF**. Un proceso que no hace otra cosa
  que llamadas al sistema va al 77 % de su velocidad (con bpftrace, al 81 %). Un servicio
  normal no lo nota.
- **ADFA-LD es de 2013 y su mitad de prueba ya está gastada**: no se puede reajustar nada
  mirándola.
- **El laboratorio es sintético**: un servicio, tráfico generado y ataques con guion.
- **Nada está auditado por terceros.** Las pruebas son las de este repositorio.

## Licencia

Hélix es software libre. Como propone el whitepaper, el sistema lleva copyleft, para que las
mejoras vuelvan a la comunidad, y las bibliotecas, una licencia permisiva, para que cualquiera
pueda usarlas:

| Qué | Licencia |
|---|---|
| Todo lo que no se nombra abajo: el núcleo (`kernel/`), `crates/helix`, Hélix Live (`os/`), el escritorio (`ui/`), el laboratorio y la documentación | [GPL-3.0-or-later](LICENSE) |
| Las bibliotecas [`helix-immune`](crates/helix-immune), [`helix-policy`](crates/helix-policy) y [`helix-audit`](crates/helix-audit) | [MIT](LICENSES/MIT.txt) o [Apache-2.0](LICENSES/Apache-2.0.txt), a elegir |
| El sensor ([`sensor/`](sensor)) y el enforcer ([`enforcer/`](enforcer)) | [GPL-2.0-only](LICENSES/GPL-2.0-only.txt): el kernel de Linux solo carga programas LSM-BPF con una licencia compatible con la GPL. `helix` los ejecuta como programas aparte |
| [`kernel/linuxkpi`](kernel/linuxkpi) | [GPL-2.0-only](LICENSES/GPL-2.0-only.txt): corre en el mismo espacio que un driver de Linux (hito N16). Del resto del sistema solo toma el protocolo con el que hablan sus tareas (`kernel/net-protocol.rs`), por decisión de su autor |

Los programas de Ubuntu que corren sobre Hélix (BusyBox, la glibc, Wine, WebKit...) no están en
este repositorio: los guiones los descargan con su SHA-256 fijado, y cada uno conserva su
licencia.

## Mapa

- [`docs/whitepaper.pdf`](docs/whitepaper.pdf): la visión.
- [`docs/fase1.md`](docs/fase1.md): qué es la fase 1 y su puerta, fijada antes de medir.
- [`docs/evidencia.md`](docs/evidencia.md): lo medido, incluido lo que no salió.
- [`docs/despliegue.md`](docs/despliegue.md): por qué helix aún no sirve fuera del laboratorio (systemd) y cómo llevarlo a una máquina real.
- [`docs/sistema.md`](docs/sistema.md): todo lo que un sistema operativo tiene que resolver (arranque, instalador, discos, actualizaciones…) y los hitos de Hélix Live.
- [`docs/nucleo.md`](docs/nucleo.md): el núcleo propio, la unificación y sus hitos, cada uno con sus criterios fijados antes de construirlo.
- [`docs/ampliacion.md`](docs/ampliacion.md): drivers, servicios, la API, el MCP y las tandas que hacen de Hélix un sistema de verdad, cada pieza con su prueba fijada antes.
- [`docs/helixfs.md`](docs/helixfs.md): el formato de disco de Hélix.
- [`ARCHITECTURE.md`](ARCHITECTURE.md): reglas R1–R11 y decisiones.
- [`AGENTS.md`](AGENTS.md): comandos y trampas, para quien (o lo que) trabaje aquí.
