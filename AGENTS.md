# Hélix OS · contexto para agentes

Formato [AGENTS.md](https://agents.md). La visión está en `docs/whitepaper.pdf`; la fase
en curso y su puerta, en `docs/fase1.md`; la ley de diseño (R1–R10), en
`ARCHITECTURE.md`; las mediciones, en `docs/evidencia.md`.

**El código va en inglés** (identificadores, comentarios, mensajes). La documentación en
prosa va en español.

## Comandos

```bash
bash check.sh                                   # todos los controles; 0 = verde
cargo test --workspace                          # solo las pruebas
cargo build --release -p helix                  # binario del host (evaluación, replays)
cargo build --release -p helix --target x86_64-unknown-linux-musl   # binario de Linux, desde cualquier host

bash lab/adfa.sh                                # descarga ADFA-LD a lab/data/ (no versionado)
helix eval adfa lab/data/adfa/ADFA-LD --half test --calibrate dev   # puerta 1a
bash lab/plaid.sh                               # descarga y exporta PLAID (DongTing, Zenodo) a lab/data/plaid/
helix eval plaid-select lab/data/plaid          # puerta 1a′: elige la ventana mirando solo desarrollo
helix eval plaid lab/data/plaid --half test --window 50   # puerta 1a′ (su mitad de prueba ya está gastada)
bash lab/lidds.sh                               # puerta 1a″: exporta lab/data/lid-ds-2021/<escenario>/ (bajado a mano) a lab/data/lidds/
helix eval lidds-select lab/data/lidds          # puerta 1a″: elige la ventana mirando solo desarrollo
helix eval lidds lab/data/lidds --half test --window <la elegida>   # puerta 1a″: una sola vez
bash lab/lab.sh <nombre>                        # puerta 1b: laboratorio eBPF en Docker (~14 min)
LEARN_SECS=60 QUIET_SECS=45 ATTACK_SECS=15 bash lab/lab.sh humo    # pasada corta
ENFORCE=0 bash lab/lab.sh reactivo              # sin bloqueo en el kernel (la ley solo reacciona)
helix policy check lab/policy.hx                # qué reglas bloquea el kernel y cuáles son reactivas

SENSOR=bpftrace bash lab/lab.sh viejo           # el laboratorio con el sensor antiguo (solo para comparar)
LAB_SCRIPT=sensor-selftest.sh bash lab/lab.sh autoprueba             # mejora 2, C1-C2: verdad conocida y líneas falsificadas
LAB_SCRIPT=sensor-selftest.sh SENSOR=bpftrace bash lab/lab.sh ref   # la misma autoprueba con bpftrace
LAB_SCRIPT=sensor-bench.sh bash lab/lab.sh banco                     # mejora 2, C3-C5: capacidad de los dos sensores (~10 min)
# mejora 4: velocidad del motor repitiendo capturas del laboratorio (necesita lab/out/gate-1b-core y gate-1b-lsm)
docker run --rm -v "$(pwd -W)/lab:/lab" \
  -v "$(pwd -W)/target/x86_64-unknown-linux-musl/release/helix:/usr/local/bin/helix:ro" \
  helix-lab-base bash /lab/engine-bench.sh motor

bash os/os.sh                                   # Hélix Live (docs/sistema.md): imagen UEFI + dos arranques en QEMU (hitos A, C y D)
BOOT_ONLY=1 bash os/os.sh                       # repite la prueba de arranque con la última imagen
INSTALL=1 bash os/os.sh                         # además, instala en un segundo disco y arranca desde él (hito B)
# la sesión de escritorio (cage + WebKitGTK) sin máquina virtual, en una salida sin pantalla:
MSYS_NO_PATHCONV=1 docker run --rm -v "$(pwd -W):/src:ro" -v "$(pwd -W)/os/out:/out" ubuntu:24.04 bash /src/os/kiosk-try.sh

python ui/test/desktop_test.py [OUT]           # el escritorio usado como una persona, en Edge sin pantalla (hito H)
bash kernel/run.sh                              # el núcleo de Hélix (docs/nucleo.md): 3 arranques en QEMU, hitos N1 a N11, y Linux en la misma máquina
RUNS=1 bash kernel/run.sh                       # un solo arranque
ONLY=N10 RUNS=1 bash kernel/run.sh              # desarrollo: un arranque que solo prueba N10 (nunca cuenta como pasada)
ONLY=N11 RUNS=1 bash kernel/run.sh              # lo mismo con N11, y los arranques T1 y T2 de kernel/n11.sh
BOOT_TIMEOUT=900 ONLY=M9 RUNS=1 bash kernel/run.sh   # lo mismo con la mejora 9 (o M10, M11, M12), y cada arranque cortado a los 900 s (3600 por defecto)
TRACE=1 ONLY=N10 RUNS=1 bash kernel/run.sh      # lo mismo, y el núcleo escribe por el puerto serie cada llamada que le falla a Wine
ONLY=N12 RUNS=0 bash kernel/run.sh              # solo el arranque de N12 (kernel/n12.sh): Hélix y luego Linux, con la misma entrada
ONLY=N13 RUNS=0 N13_HELIX_ONLY=1 bash kernel/run.sh   # solo el arranque del escritorio (kernel/n13.sh), y sin el de Linux
ONLY=N15 RUNS=0 bash kernel/run.sh              # solo el arranque de la red (kernel/n15.sh): Hélix y luego Linux, con la misma red y los mismos programas
bash kernel/linux-yardstick.sh                  # el Linux de la vara de medir (Ubuntu 6.8.0-155) en el volumen helix-os-work, donde os/os.sh nunca corrió (el Mac)
# N14 (docs/nucleo.md), Hélix sin Linux debajo: la imagen que arranca una persona es out/helix.img (IMAGE=1)
IMAGE=1 ONLY=N14 RUNS=0 bash kernel/run.sh      # kernel/n14.sh: tres arranques de la imagen; el primero aprende y lo guarda, los otros dos vigilan con ello (N14.4, N14.5) y apagan (N14.8)
ONLY=N141 RUNS=0 bash kernel/run.sh             # kernel/n141.py (N14.1): la imagen leída desde el anfitrión, sin arrancarla: sin núcleo Linux, sin cuenta con contraseña, sin fichero de prueba. Dos veces seguidas: la segunda dice si salió igual byte a byte
NIC=rtl8139 ONLY=N15 RUNS=0 bash kernel/run.sh  # N16, D4: la prueba de la red con la RTL8139 de QEMU, cuyo driver es el 8139cp.ko de Ubuntu con linuxkpi
ONLY=N16 RUNS=0 bash kernel/run.sh              # kernel/n16.sh (N16): el 8139cp.ko de Ubuntu, sin tocar, con linuxkpi y la RTL8139 de QEMU (descarga linux-modules, 39 MB, con su SHA-256)
(cd kernel && cargo test -q -p linuxkpi)         # N16: el cargador de módulos y los formatos de printk; LINUXKPI_KO=ruta/8139cp.ko lo prueba también con el de verdad
ONLY=N17 RUNS=0 bash kernel/run.sh              # kernel/n17.sh (N17): el netkvm.sys de virtio-win, sin tocar, con ndiskpi y la virtio-net de QEMU (baja el MSI de virtio-win, 4,9 MB, con su SHA-256)
NIC=netkvm ONLY=N15 RUNS=0 bash kernel/run.sh   # N17, W4: la prueba de la red con la virtio-net de Hélix llevada por NetKVM
(cd kernel && cargo test -q -p ndiskpi)          # N17: el cargador de PE, _vsnprintf y las estructuras de NDIS 6 contra los tamaños que escribe NetKVM; NDISKPI_SYS=ruta/netkvm.sys lo prueba también con el de verdad
ONLY=N18 RUNS=0 bash kernel/run.sh              # kernel/n18.sh (N18): la RTL8139 con 8139cp.ko y la virtio-net con NetKVM a la vez, wget y curl.exe por ellas, y el arranque con 8139cp.ko cambiado (baja el zip de curl.se con su SHA-256)
docker run --rm -v "$(pwd)/kernel/out:/o" -v "$(pwd)/kernel:/k:ro" -v "$(pwd)/lab/wine:/l:ro" helix-wine-ref bash /l/n18.sh   # N18: qué abre Wine al correr curl.exe (kernel/n18-files.txt), con inotify
bash kernel/n19-host.sh                         # N19: tres versiones (la 3 con la pantalla rota), el disco instalado con la 1, y los arranques: actualizar a la 2, las negativas, la 3 a A y la vuelta atrás sola (N19_REUSE=1 no vuelve a construir)
(cd kernel && cargo test -q -p helix-install)   # I1 y N19: también el estado de las ranuras (slots-protocol.rs) y helix-update (update.rs)
bash kernel/lint.sh                             # el lazo rápido: cada crate del núcleo compilado y pasado por clippy para su target, nativo, en segundos (no arranca nada)
(cd kernel && cargo test -q -p helix-sign)      # N20: RSA, DER, PEM, la db de EFI y el núcleo firmado, contra lo que firmó openssl
HELIX_KEYS=~/.helix-keys bash kernel/run.sh     # N20: con las claves de la persona (os/keys.sh, fuera del repositorio): las públicas en el disco sellado, y el cargador y el núcleo firmados (kernel/sign.sh)
bash kernel/n20-host.sh                         # N20: claves de prueba (os/keys.sh en ~/.helix-n20-keys, de nadie), las versiones 1 y 2 firmadas en out/n20, y los arranques con Secure Boot: el firmware, las cuatro actualizaciones rechazadas, la 2 a B, un byte de /usr/bin/sort, los tres núcleos de B rechazados y N20.6 (N20_REUSE=1 no vuelve a construir)
bash kernel/n21-host.sh                         # N21: con las versiones y las claves de N20: la 2 arranca bien, deja de hacerlo (un byte de helix-display en B) y vuelve sola a la 1; el núcleo de B rechazado; y con A rota también, el rescate escribe la 2 desde un disco firmado
bash kernel/ndiskpi/layout.sh                    # N17: rehace ndiskpi/src/layout.rs (ndis6.h sobre las cabeceras de NT de mingw-w64, con clang); python3 kernel/ndiskpi/layout.py fetch rehace ndis6.h desde la documentación de Microsoft
ONLY=N147 RUNS=0 bash kernel/run.sh             # kernel/n147.sh (N14.7): «Instalar Hélix» desde la sesión de la persona, y el disco instalado arrancando solo (hace la imagen él mismo)
# la cuarta tanda (docs/ampliacion.md), cada pieza con su arranque: B1, L1, U2, R2, S2, C1, I1, H1 y F1 (con T1.3)
ONLY=B1 RUNS=0 bash kernel/run.sh               # el arranque del sistema: la pantalla de entrada, y la consola detrás (Ctrl+Alt+F2)
ONLY=F1 RUNS=0 bash kernel/run.sh               # F1.2, F1.3 y T1.3: dos arranques del sistema, ana entra y ui/test/session_check.py habla como ella con su serve.py (llave en /tmp/run-<uid>/key.json)
ONLY=H1 RUNS=0 bash kernel/run.sh               # Intel HD Audio, en Hélix y en Linux (snd-hda-intel), y los WAV comparados
python ui/test/greeter_test.py; python ui/test/settings_test.py; python ui/test/files_test.py   # la entrada, los ajustes y los ficheros, en Edge
python ui/test/terminal_test.py; python ui/test/install_test.py --browser                       # la terminal (serve.py en un contenedor) y el instalador
bash kernel/c1-host.sh                          # C1 en un contenedor: helix-display con wev, weston y una ventana de GTK 3
bash kernel/o1-host.sh                          # O1 en un contenedor: la calculadora y el editor de GNOME, el bus y el portapapeles
ONLY=O1 RUNS=0 bash kernel/run.sh               # O1: los dos programas de GNOME en Hélix y en Linux, y las fotos comparadas
bash kernel/x1-host.sh                          # X1 en un contenedor: helix-display, gestor de ventanas de Xwayland, con xterm, xeyes y xev
ONLY=X1 RUNS=0 bash kernel/run.sh               # X1: programas de X11, un Xwayland cada uno, en Hélix y en Linux (X1_HELIX_ONLY=1: sin Linux)
bash kernel/z1-host.sh                          # Z1.1: la CPU del escritorio parado, a velocidad nativa (variantes: before, calm, still...)
ONLY=Z1 RUNS=0 bash kernel/run.sh               # Z1.3 (wakes, Hélix y Linux) y Z1.2 (L1; Z1_L1=0 lo deja fuera)
bash kernel/w2-host.sh                          # W2 en un contenedor: el Wine de Ubuntu sobre helix-display, el Bloc de notas y windows-check window
ONLY=W2 RUNS=0 bash kernel/run.sh               # W2: programas de Windows con ventana, en Hélix y en Linux (kernel/w2.sh)
bash kernel/j1-host.sh                          # J1 en un contenedor: helix-web sobre helix-display contra los servidores HTTPS de j1.py
ONLY=J1 RUNS=0 bash kernel/run.sh               # J1: el navegador en Hélix y en Linux, con HTTPS de fuera y la captura del cable
rustc --edition 2024 --test kernel/helix-user/src/bin/hda/tests.rs --out-dir target/hda-tests && target/hda-tests/tests -q   # H1, lo que no toca hardware
rustc --edition 2024 --test kernel/accounts-test.rs --out-dir target/accounts-tests && target/accounts-tests/accounts-test -q   # U2, mezclar las cuentas
ONLY=D8 RUNS=0 bash kernel/run.sh               # D8, memorias USB (FAT32 y exFAT), en Hélix y en Linux, con QMP de persona
MSYS_NO_PATHCONV=1 docker run --rm -v "$(pwd -W)/kernel/out:/out" -v "$(pwd -W)/kernel:/k:ro" helix-os-builder bash /k/d8-images.sh   # D8, las dos memorias
rustc --edition 2024 --test kernel/helix-user/src/bin/fat/tests.rs -o target/fat-tests && target/fat-tests   # D8, el servidor fat sobre ellas
bash kernel/e2-images.sh                        # E2: las memorias ext2, ext3 y ext4 (e2fsprogs; en el Mac, brew install e2fsprogs), en kernel/out/e2
target/fat-tests e2_                            # E2: solo las pruebas de ext, tras compilar las de D8
docker run --rm --platform linux/amd64 -v "$(pwd)/kernel/out:/out" -v "$(pwd)/kernel:/k:ro" helix-os-builder bash /k/e3-images.sh   # E3: las memorias NTFS (libntfs-3g desde Python, sin FUSE), en kernel/out/e3
target/fat-tests e3_                            # E3: solo las pruebas de NTFS
rustc --edition 2024 --test kernel/inotify-test.rs -o target/inotify-test && target/inotify-test   # I2, la lógica de inotify
(cd kernel && cargo test -q -p helix-install)   # I1: GPT, CRC32, FAT32, el volumen de datos, PBKDF2
(cd kernel && cargo test -q -p helix-get)       # A3: versiones y dependencias de Debian, índices, ar, tar, gzip, zstd y xz
ONLY=A3 RUNS=0 bash kernel/run.sh               # A3: helix-get instala, con el espejo de prueba (kernel/a3-archive.sh) y QMP de persona
ONLY=M14 RUNS=0 bash kernel/run.sh              # mejora 14 en QEMU (kernel/m14.sh): los discos internos solo leídos, el arranque desde el pendrive y el del PC
bash kernel/real.sh stick                       # mejora 14: escribe el pendrive del PC (solo en un disco USB, con confirmación y permiso de administrador)
bash kernel/real.sh judge                       # mejora 14: de vuelta en Windows, juzga lo que el PC guardó en el pendrive
bash kernel/m13.sh                              # mejora 13 mientras se hace: el núcleo nuevo, con el disco y la partición de arranque de un kernel/run.sh anterior, un arranque con -smp 4 y otro con -smp 1 (nunca cuenta como pasada)
ONLY=M13 SMP=4 bash kernel/m13.sh               # mejora 13: el disco, N8 cuatro veces y S2 a S4 (para buscar carreras entre CPUs; nunca cuenta como pasada)
bash kernel/m13-linux.sh                        # mejora 13, S6: lo de S2 en el Linux de Ubuntu, con -smp 4, con el disco de un kernel/run.sh anterior (nunca cuenta como pasada)
MSYS_NO_PATHCONV=1 docker run --rm -v "$(pwd -W):/src:ro" ubuntu:24.04 bash /src/kernel/n13-debs.sh > kernel/n13-debs.txt   # rehace la lista de paquetes de N13
MSYS_NO_PATHCONV=1 python kernel/helixfs.py disk.img --tree out/   # la imagen helixfs (docs/helixfs.md) y su árbol; con --file DESTINO=ORIGEN, programas (N6)

# helix-sensor (sensor/) y helix-enforcer (enforcer/), C + libbpf, se compilan en Linux
# contra el BTF del kernel (lab/lab.sh ya lo hace):
docker run --rm -v "$(pwd -W):/src" -w /src helix-lab-base \
  sh -c 'make -C sensor OUT=/src/target/sensor && make -C enforcer OUT=/src/target/enforcer'
# autoprueba del enforcer solo (bloquea dentro del cgroup vigilado, no fuera):
docker run --rm --privileged --cgroupns=private -v "$(pwd -W)/lab:/lab" \
  -v "$(pwd -W)/target/enforcer/helix-enforcer:/usr/local/bin/helix-enforcer:ro" \
  helix-lab-base bash /lab/enforcer-selftest.sh
```

## Cosas que no son obvias

- **En un Mac con Apple Silicon** (el ordenador de desarrollo desde el 2026-12-03; antes, un PC con
  Windows 10 y Git Bash):
  - Los guiones del anfitrión que usan Docker (`kernel/run.sh`, `kernel/*-host.sh`, `os/os.sh`)
    piden imágenes amd64 (`DOCKER_DEFAULT_PLATFORM=linux/amd64`), que corren con Rosetta: instalan
    paquetes de x86 y ejecutan programas de x86.
  - Donde los comandos de arriba dicen `$(pwd -W)`, en el Mac es `$(pwd)`, y `MSYS_NO_PATHCONV`
    sobra.
  - `windows-check` (N10) se compila para `x86_64-pc-windows-gnu`: en el Mac hace falta ese target
    (`rustup target add x86_64-pc-windows-gnu`) y su enlazador, `brew install mingw-w64`. En Windows
    los traía el propio Rust.
  - Lo que se compila en el anfitrión y se prueba en él tiene que compilar también en ARM: el código
    de x86 va tras `#[cfg(target_arch = "x86_64")]` (como `sha_ni` en `helix-user/src/sha256.rs`).
  - Una medida con tiempos (ciclos, segundos) hecha en el Mac no se compara con las del PC en el que
    se fijó su criterio.
  - Desde aquí `archive.ubuntu.com` va muy lento o no contesta: `MIRROR=http://es.archive.ubuntu.com/ubuntu`
    antes de `kernel/run.sh` (los mismos ficheros, y el SHA-256 se comprueba igual). Lo que una
    actualización sacó del archivo se baja de Launchpad (`fetch_deb`).
  - Una tanda larga corre con el Mac despierto (`caffeinate -i -s -w <pid de la tanda>`): el
    2026-12-10 el Mac se durmió 16 minutos a mitad del segundo arranque de N14, la máquina emulada
    se paró con él, y las esperas de `n14.py` (con el reloj del anfitrión) se acabaron: «Archivos
    opens» falló sin que fuera de Hélix. `pmset -g log` dice cuándo durmió.
  - El Linux de la vara de medir sale del volumen `helix-os-work` (`/work/root/boot` y
    `/work/root/lib/modules`), que llena `os/os.sh`. En el Mac `os/os.sh` no se ha corrido: hasta el
    2026-12-10 el volumen estaba vacío y ningún arranque comparaba con Linux (`linux-bench/boot.sh`
    decía «not measured» y N4–N10, N12, N13 y N15 no tenían con qué comparar).
    `bash kernel/linux-yardstick.sh` pone ahí el núcleo 6.8.0-155 de Ubuntu y sus módulos, de los dos
    paquetes de N16 (`kernel/out/n16`, con su SHA-256), y nada más: `os/build.sh`, sin `apt-get` en
    `/work/root`, sigue haciendo su base desde cero. Las medidas contra ese Linux no se comparan
    con las del PC, cuyo volumen tenía el 6.8 de Ubuntu de entonces.
  - `strace` no sirve en el Mac para un programa de x86 bajo Rosetta: cada llamada sale como
    `syscall_0x…`. Para saber qué ficheros abre algo, inotify desde dentro del contenedor
    (`lab/wine/opened.py`), que ve el núcleo de la máquina de Docker.
  - El laboratorio eBPF (`lab/lab.sh`) no se ha probado en el Mac. El kernel de Docker es ARM, y
    las llamadas al sistema de un programa x86 que corre con Rosetta le llegan ya traducidas a las
    de ARM.
- El núcleo de Hélix (`kernel/`):
  - Es un espacio de trabajo aparte: nada de ahí compila para el host. Se compila desde
    `kernel/` (su `.cargo/config.toml` pone el modelo de código del núcleo).
  - Los programas de usuario (`helix-user`) van a la mitad baja, así que se compilan con
    `RUSTFLAGS="-C relocation-model=static"` y `--target-dir target/user`, para que no
    hereden el modelo de código del núcleo. El núcleo los lleva dentro vía
    `HELIX_USER_DIR`; el cargador lleva el núcleo vía `HELIX_KERNEL_ELF`.
  - Ningún paquete de fuera del repositorio (N1.6; `check.sh` lo comprueba en
    `kernel/Cargo.lock`).
  - `hlt`, `cli`, `sti` e `int3` nunca llevan `options(nomem)`, y lo que cambia una
    interrupción es atómico. Si no, el compilador saca lecturas de los bucles de espera.
  - Un hilo del núcleo que espera llama a `sched::sleep`, nunca a `hlt` en bucle: con
    `hlt` se queda su turno entero sin hacer nada.
  - W^X está activo: con CR0.WP, el núcleo no puede escribir su propio `.text` ni su
    `.rodata`. Lo que se cambia en marcha va en un `Global`, un atómico o `.data`.
  - Las llamadas al sistema vuelven con `sysretq` solo si el marco es de una llamada y la
    dirección es canónica; todo lo demás, con `iretq` (`trap_common`).
  - El núcleo usa el mismo `helix-immune` y el mismo `helix-policy` que el host, con
    `default-features = false`: sin `serde` ni `libm`, con el `log2` propio de
    `helix-immune/src/math.rs`. En el host esas funciones siguen encendidas por defecto, y
    cualquier cambio en el motor tiene que dejar idénticos byte a byte los JSON de
    `eval adfa/plaid/lidds --half dev` (N3.5).
  - El target del núcleo no tiene SSE, así que el núcleo compila `helix-immune` con la
    característica `fixed`: puntúa en aritmética entera (mejora 5). El host nunca la usa y
    sigue con `f64`. Un cambio en la puntuación tiene que tocar los dos caminos. Además,
    `lab/fixed-eval.sh` (por defecto y con `FEATURES=fixed`) y `lab/fixed-compare.py`
    tienen que dar lo mismo que antes.
  - Un programa que espera un mensaje repite su `receive` al despertar (su `rip`
    retrocede 2 bytes); esa repetición no cuenta como llamada nueva, ni para el contador
    ni para el sistema inmune.
  - Docker Desktop en Windows puede servir viejo o a medias un binario montado
    directamente desde `target/<triple>/release`, que cargo deja como enlace duro. Hay que
    copiarlo antes a otra carpeta (`kernel/run.sh` lo copia a `kernel/out/`).
  - Los registros de coma flotante y SSE son de la tarea, nunca del núcleo, que se compila
    sin SSE. Desde la mejora 13, `sched::switch_once` se los guarda cada vez que la tarea deja
    una CPU y se los repone cada vez que la toma (no al primer uso: con varias CPUs, los de una
    tarea podían seguir en la FPU de otra). CR0.TS no se pone nunca. Una tarea nueva empieza con
    ellos como al arrancar, nunca con los de otra (LazyFP). Se guardan con XSAVEOPT si la CPU lo
    tiene, y `arch::save_registers` marca en la cabecera las partes que quedan como al arrancar:
    XRSTOR las deja así sin leerlas (en QEMU, XSAVE y XRSTOR cuestan unos 15 000 ciclos por cambio
    de hilo, docs/nucleo.md, mejora 13). La recuperación pide siempre todas las partes: una que no
    pidiera conservaría la del hilo anterior. El ensamblador acepta instrucciones SSE y AVX en
    `asm!` aunque el target no las tenga (`helix-user/src/bin/fpu.rs`, `fpu-wide.rs`).
  - En la máquina emulada, cada llamada y cada retorno del camino de una interrupción o
    de una llamada al sistema cuestan una búsqueda en la caché de traducción de QEMU. Por
    eso los ayudantes pequeños de ese camino llevan `#[inline(always)]`, y el camino va
    junto en `.text.hot` (`linker.ld`). Si algo de ahí cambia, compara N2.6 y N3.6 antes y
    después: en N4, dejar `count_syscall` fuera de línea subió la llamada vacía de ~580 a
    ~1060 ciclos. Las llamadas frías van `#[inline(never)]`, para que `dispatch` no crezca.
    `trap_common` va alineado a 256 bytes: si cruza una página, cada interrupción y cada
    llamada cuesta más (N5: ~590 → ~730 ciclos). Lo mismo con los datos: los estáticos que
    toca toda llamada van en `.data.hot` (`#[unsafe(link_section = ".data.hot")]`), juntos en
    una página; repartidos en tres, `getppid` costó un 30 % más. Para ver dónde cae cada cosa:
    `llvm-nm -C -S -n` sobre `target/x86_64-unknown-none/release/helix-kernel` en el
    contenedor `helix-lab-base`, y compara con el núcleo anterior arrancado en la misma
    máquina el mismo día.
  - Desde N8, el orden del camino caliente es fijo, por nombre de sección (`linker.ld`,
    `SORT(.text.hot.*)`): `.text.hot.0` la entrada (`trap_common`, los stubs,
    `syscall_entry`, `trap_entry`), `.text.hot.1` `linux::dispatch` y `.text.hot.2`
    `syscall::dispatch`. Una llamada de Linux cabe así en la primera página. `trap_entry`
    manda las de Linux directas a `linux::dispatch`. Ese `dispatch` lleva solo lo más común;
    lo demás va en `linux::other`, fuera de línea. Con las llamadas de N8 dentro, `getppid`
    pasó de ~735 a 816 ciclos; sacarlas sin fijar el orden, a 989; con las dos cosas, 648.
  - Antes de meter algo en el anillo 0, mira la línea de `docs/nucleo.md` («Qué entra en el
    anillo 0»): drivers, formatos de disco, lógica de ficheros, pilas de red, servidor de pantalla y código
    de fuera van siempre en el anillo 3.
  - La personalidad Linux (N4) está en `helix-kernel/src/linux.rs`. Los programas de Linux
    llegan como ficheros de la partición de arranque (`\HELIX\PROGRAMS`, `files.rs`), no
    dentro del núcleo. Sus páginas de solo lectura son las del fichero, prestadas
    (`memory::BORROWED`): nunca se liberan con la tarea, y un `mprotect` a escribible hace
    una copia.
  - Un motor inmune que vigila congela a cualquier tarea que se sale de lo que aprendió,
    también a las de prueba, y `sched::wait` a una tarea congelada no vuelve nunca: el
    arranque se queda hasta el `timeout` de QEMU. Las pruebas que no son del sistema inmune
    corren con su motor parado (`immune::stop`), o terminan antes la tarea (`sched::end`).
  - Los casos de N4 (`kernel/linux-cases.rs`) los incluyen a la vez el núcleo y
    `linux-bench`: están fijados por los criterios y no se tocan. BusyBox se baja del
    paquete de Ubuntu con sus dos SHA-256 fijados en `kernel/run.sh` (caché en
    `kernel/out/busybox/`). Los casos de N5 (`kernel/disk-cases.rs`), N6
    (`kernel/dynamic-cases.rs`), N7 (`kernel/sh-cases.rs`), N8 (`kernel/thread-cases.rs`), N9
    (`kernel/file-cases.rs`) y la mejora 7 (`kernel/keep-cases.rs`), igual.
  - El disco (N5) no tiene código en el anillo 0. `storage.rs` arranca dos tareas,
    `virtio-blk` (el driver) y `fs` (el servidor de ficheros), y pasa mensajes. Lo que se
    dicen va en `kernel/fs-protocol.rs` (núcleo y `fs`) y `kernel/block-protocol.rs`
    (`fs`, el driver y el núcleo), incluidos a la vez por los dos lados. Un cambio de
    protocolo toca los dos.
  - Una llamada de ficheros de una tarea de Linux sobre `/disk` manda la petición a `fs` y
    deja a la tarea esperando (`sched::wait_for_answer`). Al despertar repite la misma
    llamada, y `linux::ask` encuentra la respuesta en su ranura. Todo lo que hay antes de
    `ask` en esa llamada se ejecuta dos veces: tiene que dar lo mismo (y la ley solo se mira
    la primera, `p.waiting`).
  - Un marco puede tener varios dueños (`memory::SHARED`, `hold`, `let_go`): páginas
    cedidas por mensaje (`share`) y las de DMA, que también sujeta el dispositivo. El
    último que lo suelta lo libera. `memory::release` es la forma de quitar una página de
    una tarea: no liberes a mano un marco que puede estar compartido.
  - Las páginas de DMA de un driver que termina no se liberan con él: el dispositivo podía
    seguir escribiendo en ellas. Se sueltan cuando el siguiente dueño del dispositivo pide
    las suyas (`pci::dma`), y por eso el driver resetea el dispositivo antes de pedirlas.
  - La BAR de virtio-blk que usa el driver está por encima de 4 GiB (OVMF la pone en
    `0xc000000000`): fuera del mapa directo de la memoria física. Se mapea en el espacio del
    driver (`pci::map_bar`), sin caché, nunca a través de `memory::virt`.
  - Desde N6, el disco es la raíz de las tareas de Linux (`linux::on_disk`), y el árbol de
    N5 está en `/disk` dentro de la imagen. Antes de que arranque el disco (N1 a N4), todo
    da `ENOENT`, como en N4: no cambies eso, o los casos de N4 dejan de dar lo mismo.
  - Un marco que no está en `memory::HOLDERS` tiene un solo dueño: las entradas existen
    solo mientras lo sujetan dos o más. Una página `SHARED` sin entrada se suelta como una
    propia.
  - Las páginas que `fs` llena (`READ_INTO`) se le prestan en su área de préstamo
    (`loan_at`), sujetas (`hold`), y vuelven en `storage::answer`. Si la tarea para la que
    eran termina antes, siguen vivas hasta la respuesta.
  - El `mmap` de un fichero (`linux::map_file`) puede necesitar varias peticiones: la
    tarea repite la llamada y sigue donde iba (`p.filling`). Lo que hay antes en `mmap` no
    se puede repetir: por eso `mmap` mira `p.filling` lo primero.
  - Mejora 6: el núcleo guarda las páginas de los ficheros que `fs` llena
    (`storage::pages`, `fill`, `take_page`), por inodo y página, y nunca las suelta: el disco
    es de solo lectura (los ficheros de la capa escribible de N9 no se guardan). Un `mmap` de solo lectura mapea esas mismas páginas con
    `SHARED | BORROWED`, y por eso `mprotect` a escribible hace antes una copia. Las páginas
    que caen enteras después del final del fichero no se guardan: son páginas nuevas a cero.
    Las pruebas de salud (N6.5) miden con lo guardado ya lleno.
  - `task::spawn_from_disk` y `load_from_disk` usan dos ventanas fijas del núcleo para ver
    los ficheros que cargan: un solo hilo del núcleo a la vez (`task::LOADING`).
  - N7: un descriptor de Linux es un `linux::Open` compartido (`Rc`) por `dup` y `fork`, y
    se cierra al soltarlo el último (`Drop`): un fichero del disco devuelve su handle a `fs`
    sin esperar (`storage::close_handle`). Todos los handles de `fs` son del núcleo
    (`storage::HOLDER`), no de la tarea que abrió. Al terminar un proceso, sus descriptores
    se cierran en el acto (`processes::ended`), no al recogerlo: si no, el otro extremo de
    una tubería no lo ve nunca.
  - Una llamada que espera y se repite (`restarting`) no recibe señales a la mitad: las toma
    al terminar (`signals::done`), o la corta una señal solo si es de las que esperan una
    tubería, un hijo o un rato (`signals::block`). El planificador entrega una señal al dar
    la CPU a una tarea solo si no está a mitad de una llamada (`sched::switch`).
  - Una señal que mata, mandada a otra tarea, la termina en el acto (`sched::signal_end`),
    salvo si el sistema inmune la congeló. Así lo hace Linux con una CPU: el destinatario se
    queda con la CPU y termina antes de que vuelva el `kill` (en 7 de 10 arranques de Linux).
    El `sh` de BusyBox lo nota: a un hijo que ya terminó al volver su `kill` lo recoge sin
    decir nada, y a uno que termina después lo anuncia con «Terminated» (caso 5 de N7). No
    lo cambies sin repetir ese caso 200 veces. Las esperas que una señal no corta (el disco,
    `execve`) sí las corta una que mata (`signals::wait`).
  - Con un manejador, `kill` le da la CPU al destinatario (`sched::yield_to`), pero un tic
    del reloj justo entonces se la devuelve al siguiente de la ronda: no te fíes de ese
    orden.
  - `/dev/null` es de la personalidad (`What::Null`), no del disco, y existe desde que
    arranca el disco. El `sh` de BusyBox se lo da como entrada a lo que corre en segundo
    plano.
  - `rt_sigreturn` vuelve por `iretq` (`frame.vector = 0`): `sysretq` perdería `rcx` y
    `r11`, que el código interrumpido sí tenía.
  - `execve` lo carga el hilo `linux keeper` (`processes.rs`): el proceso espera y repite la
    llamada, y el programa viejo sigue hasta que el nuevo está listo, para poder devolver el
    error.
  - N8: un hilo de Linux es un `linux::Task`; el `Process` lo comparten sus hilos (`Rc`), y
    cada `Task` deja ver sus campos (`Deref`). El espacio de direcciones es del `Process`: se
    libera al soltarlo el último hilo (`Drop`), nunca en `sched` (que solo libera el de las
    tareas de Hélix). El primer hilo de un proceso no se libera hasta que se recoge el
    proceso; los demás, al terminar, los libera el guardián.
  - La memoria anónima de un proceso de Linux no se da al hacer `mmap` ni `mprotect`: se da
    al tocarla, por un fallo de página o por el núcleo al copiar a ella (`linux::demand`,
    desde `syscall::copy_user`). Las pilas de los hilos (8 MiB en la glibc) costarían si no
    lo que cuesta ponerlas a cero.
  - Una espera en un `futex` recuerda si la despertaron (`futex::Waiting::woken`): la
    llamada se repite al despertar, y repetirla sin eso volvería a esperar.
  - Los sockets son de la personalidad (`sockets.rs`). Desde N9 también con nombre en una
    carpeta: `bind` hace el nombre en la capa escribible de `fs` (`MKSOCK`) y `connect` busca el
    socket por el inodo de ese fichero, no por la ruta. Un datagrama a una ruta (`sendto`) aún
    da `ENOENT`.
  - N9: lo escrito va a una capa en la memoria de `fs`, encima del disco (docs/helixfs.md). Sus
    inodos empiezan en 2³² (`Attributes::writable`). Sus páginas **nunca** van a la caché de la
    mejora 6 (`storage::read_file` las olvida): cambian. Un `MAP_SHARED` de un fichero de la capa
    mapea las páginas del propio servidor (`PAGES`): su entrada pasa a `SHARED` y cada mapeo la
    sujeta (`hold`).
  - Un `read` o `write` de un fichero del disco va en peticiones de 64 KiB (una ranura), una
    tras otra hasta acabar (`p.disk_done`): nunca da una lectura o escritura corta antes del
    final del fichero. Wine lee cada sección de un DLL con un solo `pread` y, si le llega
    corto, deja el resto a cero (N10).
  - Mejora 7 (docs/helixfs.md): en un disco helixfs 2 que se puede escribir, `SYNC` (lo piden
    `fsync`, `fdatasync`, `syncfs` y `sync`) lleva la capa al disco en un commit con copia en
    escritura (`helix-user/src/bin/fs/commit.rs`). Un `fsync` guarda **todo**, no solo su fichero.
    En el disco de N5 a N9 (versión 1, de solo lectura) `SYNC` da 0 y no hace nada: no cambies
    eso, o los casos de N9 dejan de dar lo mismo que el tmpfs de Linux.
  - Los números de inodo del disco se mantienen y se reutilizan: por eso la respuesta de `SYNC`
    lista los inodos que el commit cambió o liberó, y `storage::answer` olvida sus páginas de la
    mejora 6. Un fichero abierto durante un commit se queda en la capa (ya guardado) hasta que se
    cierra.
  - Durante un commit, un driver que vuelve a arrancar lo para (`stopped`): no se le repite la
    petición, como fuera de un commit. Después, `fs` mira en el disco qué superbloque quedó
    (`reconcile`).
  - Los arranques de la cadena de la mejora 7 (`kernel/m7.sh`) llevan `m7.boot` en la partición
    de arranque, y el núcleo hace solo esa prueba (`tests_m7.rs`). Su disco, `m7.img`, vive en el
    `/tmp` del contenedor, no en la carpeta compartida con Windows. `M7_ONLY=1 bash kernel/run.sh`
    hace solo la cadena.
  - Mejora 8: helixfs 3 es la 2 con una lista de instantáneas (`fs/snapshots.rs`), cada una la
    tabla de inodos de un estado. Lo libre sale de todas las tablas (`free_now`): algo nuevo que
    escriba en el disco toma sus bloques de `self.free`, nunca de lo que usa una instantánea.
    `SNAPSHOT`, `ROLLBACK` y `FORGET` acaban en `new_state`: la lista, un flush, el superbloque y
    otro flush; si se corta, lo que digan los superbloques (`read_supers`).
  - `storage::fail_after(j)` corta el driver a mitad de su petición j: el dispositivo la hace,
    pero nadie la contesta. Un corte en el superbloque o en el flush de después deja la operación
    hecha sin que se cuenten sus bloques: `tests_m8::cut_op` la deshace sin cortar y sigue, hasta
    una pasada sin corte, que es la que se mide.
  - `ROLLBACK` pide la capa vacía y ningún handle abierto (si no, `BUSY`), y su respuesta hace que
    el núcleo olvide todas las páginas del disco. `SNAPSHOT` hace antes un commit, y su respuesta
    dice qué olvidar aunque falle después. `M8_ONLY=1 bash kernel/run.sh` hace solo su cadena
    (`kernel/m8.sh`, con el núcleo sin sello).
  - Un programa del anillo 3 que entra en pánico dice dónde y por qué (`helix-user/src/lib.rs`).
    Un módulo de `fs` va en `src/bin/fs/` con `#[path]`: la raíz de un programa busca sus módulos
    al lado, en `src/bin`, donde cada fichero es otro programa.
  - El `sh` de BusyBox ejecuta casi todos sus comandos con `execve("/proc/self/exe")`. El núcleo
    lo cambia por la ruta del programa del proceso (`linux::proc_exe`), y un fichero de
    arranque no tiene ruta. Por eso los casos de N9 corren `/bin/sh` del disco, un enlace al
    BusyBox de N4 en `/usr/bin/busybox`; y la ley ve ese programa como `sh`. En Linux, BusyBox
    necesita `/proc` montado: `linux-bench` lo monta antes de los casos de N9.
  - Un fallo de una tarea de Linux (#PF, #GP, #UD, #DE) con manejador para su señal, y sin
    bloquearla, le llega como señal (`signals::fault`), con `si_addr` y con `err`, `trapno` y
    `cr2` en el `ucontext`. La biblioteca estándar de Rust pone su propio manejador de
    `SIGSEGV`: un fallo en un programa de Rust pasa primero por él, que vuelve a dejar la acción
    por defecto y repite la instrucción, y la tarea se para como antes.
  - W^X con permiso de alternar (N9): solo los programas de `linux::MAY_ALTERNATE`, por ruta. Su
    página pedida escribible y ejecutable empieza escribible, y cada fallo la cambia
    (`linux::alternate`). Para cualquier otro, pedirlo sigue dando `EACCES`.
  - El guion de `docker run ... bash -c '...'` de `kernel/run.sh` va entre comillas simples: un
    apóstrofo en uno de sus comentarios (como «N4's») lo corta.
  - Nunca dos `kernel/run.sh` a la vez en la misma copia: comparten `kernel/out/` (los registros
    del puerto serie y `disk.img`) y se mezclan. Y no edites `run.sh` ni `linux-bench/boot.sh`
    mientras corre: bash y el contenedor los leen a medida que avanzan.
  - N10, Wine. Sus ficheros salen de 44 paquetes de Ubuntu (`kernel/wine-debs.txt`, con su
    SHA-256; caché en `kernel/out/wine/`) y `kernel/wine-tree.sh` hace el árbol: cada fichero con
    su SHA-256 (`kernel/wine-files.txt`) y el prefijo (`kernel/wine-prefix.txt`). El prefijo lo
    hace una vez el `wineboot` de ese Wine en un contenedor (`lab/wine/prefix.sh`, caché
    `kernel/out/wine/prefix.tar`): es la herramienta del ordenador de desarrollo, no parte de
    Hélix. Un arranque con N10 tarda: empezar la sesión son unos 100 000 millones de ciclos.
  - `zlib1.dll` no está en ningún paquete: lo hace el `postinst` de `libwine` con el de
    `libz-mingw-w64`, y `wine-tree.sh` lo repite.
  - La glibc y su cargador están una sola vez en el disco (los de N6, en
    `/lib/x86_64-linux-gnu` y `/lib64`): una regla de la ley sobre una ruta tiene que nombrar la
    única copia. No metas otra en `wine-files.txt`. Los paquetes de Ubuntu traen las suyas en
    `/usr/lib/x86_64-linux-gnu`: `n13-tree.sh` y `n15-tree.sh` las quitan o las mueven (N6.4
    falló por la de N13 hasta el hito N15).
  - En Wine, los ficheros no los abre el programa de Windows (`wine64`) sino `wineserver64` en
    su nombre, que le pasa el descriptor por el socket (`SCM_RIGHTS`). Y los abre por
    `dosdevices/z:`, un enlace a `/`: por eso `fs` devuelve, tras los atributos de OPEN y
    CREATE, la ruta con los enlaces seguidos (`storage::resolved_path`), y la ley mira también
    esa.
  - Wine busca `ntdll.so` haciendo `realpath` de su propio ejecutable: los enlaces de `/proc`
    (`/proc/self`, `/proc/thread-self`, `/proc/self/exe`) los da `linux::proc_link`.
  - `wineserver` es un guion (`#!/bin/sh`): `execve` ejecuta su intérprete, un nivel, como
    `binfmt_script`. `task::load_locked` mira la primera línea por la ventana de carga y la
    cierra siempre antes de seguir; si no, el núcleo se para con «already mapped».
  - `wineserver64` vigila más de 64 descriptores: `poll` acepta hasta 1024.
  - `/usr/lib/wine/wine64` está en `linux::MAY_ALTERNATE`: pide memoria escribible y
    ejecutable al cargar cada DLL (`linux::BOTH_ASKED` lo cuenta), aunque luego no alterna.
  - El Linux de la vara de medir arranca con la CPU emulada sin SMAP (`-cpu max,-smap`,
    `linux-bench/boot.sh`): con SMAP, QEMU (TCG) toma las lecturas de pila de un `iretq` de
    anillo 3 por del núcleo y Linux mata los procesos de Wine. Linux 6.8 ya no acepta `nosmap`
    en x86 (lo ignora sin decir nada). Hélix no activa SMAP.
  - `ONLY=N10` deja en la partición de arranque un fichero `only`: el núcleo arranca el disco,
    corre solo `tests10` y termina con FAIL. `TRACE=1` compila el núcleo con la *feature*
    `trace` (`helix-kernel/src/trace.rs`): cada llamada que falla a una tarea de Wine, cada
    `execve`, `clone` y `exit`, y el volcado de cada fallo, por el puerto serie. Nunca en un
    arranque que cuenta.
  - N13: la traza copia también lo que los programas trazados (el quiosco, WebKit, Python,
    BusyBox, Wine) escriben en su salida de error (`stderr:`), y en un fallo la cima de la pila y
    las direcciones de vuelta por la cadena de `rbp` (Ubuntu 24.04 compila con *frame pointers*):
    con las líneas `mmap` de la traza se sabe de qué biblioteca es cada una. Así se vio que el
    `int3` del proceso de red de WebKit era un `g_error` de GLib. Las líneas llevan `@<ms>`.
  - Con la traza el arranque va lento de verdad (cada byte del puerto serie es una escritura en
    la carpeta compartida con Windows), pero el reloj del núcleo no se atrasa: desde N13 los ticks
    siguen al TSC (`apic::tick`), medido al arrancar contra el temporizador del APIC. Antes se
    perdían las interrupciones que llegaban con las interrupciones cerradas, y el reloj iba hasta
    ocho veces lento. Para medir tiempos, sin la traza.
  - `/proc/<pid>/statm` dice las páginas que están de verdad en la memoria
    (`memory::resident_in`): WebKit mata su proceso web si residente menos compartido pasa de 8 GiB,
    y JavaScriptCore reserva decenas de GiB que no toca. Y `lseek` a 0 en un fichero de `/proc` lo
    hace otra vez (el monitor de memoria de WebKit rebobina `/proc/meminfo`).
  - Para saber en qué se va el tiempo de un arranque bajo QEMU sin tocar el núcleo: un segundo
    `-qmp` y `human-monitor-command` «info registers» cada 50 ms (RIP, CPL, CR3, HLT), y los
    símbolos con `nm` del ELF del núcleo o del programa de `helix-user` (están en 0x400000). Así
    salió que el SHA-256 de `fs` era un quinto del tiempo cargando el escritorio; `helix-user` usa
    ahora las instrucciones SHA si CPUID las da (QEMU TCG las emula; la CPU de este PC no las
    tiene), con «abc» comprobado antes.
  - El lado de Linux de `kernel/n13.sh` necesita su `initramfs` comprimido (480 MiB sin comprimir
    no caben en 2 GiB) y `lo` levantado en su `init`.
  - N11, el sistema sellado. `kernel/run.sh` hace el disco en un primer contenedor y compila
    después el núcleo con su sello (`HELIX_SEAL`, de `out/disk.seal`: el SHA-256 de la tabla de
    inodos). El cargador sin sello va en `out/unsealed/`, y es el de la cadena de la mejora 7
    (`m7.sh`), cuyo disco cambia en cada arranque. Un núcleo compilado sin `HELIX_SEAL` (el de
    `check.sh`, por ejemplo) no sella nada.
  - Con sello, `fs` comprueba cada contenido del disco la primera vez que lo lee
    (`check_content`): todo lo que lee del disco pasa por `read`. `read_raw` es solo para quien
    hace su propio SHA-256 (`walk`, el de VERIFY).
  - Con sello solo se escribe dentro de los sitios de datos que lista el disco en
    `/etc/helix/data` (`/tmp`, `/w` y `/wine`): `may_change`, en cada operación de `fs` que hace,
    cambia o quita un nombre, o copia arriba uno del disco. Una prueba nueva que escriba en otro
    sitio recibe `EROFS`. Para añadir un sitio, `DATA_PLACES` en `helixfs.py`, y eso cambia el
    sello.
  - Con sello, el núcleo no carga programas de la capa escribible (`task::program_file`), ni
    mapea su código: la región de un fichero de la capa lleva `linux::FROM_LAYER` en su
    protección, que `mprotect` conserva. Un guion de la capa sí corre: su intérprete es del disco.
  - Un `EIO` del disco sellado se anota con su ruta (`seal::broken`) solo mientras `fs` corre: si
    `fs` paró (T2), el `EIO` no es de ningún fichero.
  - Los arranques T1 y T2 (`kernel/n11.sh`, con el fichero de arranque `n11.boot`) usan copias
    del disco que cambia `helixfs.py --tamper`, en el `/tmp` del contenedor.
  - Mejora 9: `helix-launch` (`kernel/helix-launch`) es un programa de Rust para la personalidad
    Linux (musl, solo la biblioteca estándar), en el disco sellado, como `linux-check`. Lee
    `/etc/helix/services` (`kernel/services.txt`, `helixfs.py --text`). Sus servicios de prueba son
    modos de `linux-check` (`m9.rs`). La compilación tiene 10 paquetes desde entonces.
  - `dup2(3, 3)` no hace nada, y deja `FD_CLOEXEC` como estaba: la biblioteca estándar abre los
    sockets con `SOCK_CLOEXEC`, así que quien pasa un descriptor por `execve` tiene que quitarlo
    con `fcntl(fd, F_SETFD, 0)`. Le pasó al socket de `eco` en el primer arranque de prueba.
  - Una prueba de arranque que espera a un programa (`sched::wait_full`, `tests_m7::sh`) se queda
    para siempre si el programa no termina, y QEMU espera su hora entera. Los clientes de prueba
    llevan su propio límite (`pide`, 10 s); para depurar, `BOOT_TIMEOUT=900`.
  - Una prueba de salud no mide lo que la propia prueba guarda: el informe de la segunda ronda
    (sus `String`) se suelta antes de medir el montón (`tests_m9`, como `tests10`).
  - Mejora 10, los perfiles (`kernel/profiles.txt`, en el disco en `/etc/helix/profiles`): quien
    mira las rutas es `fs` (`fs/confine.rs`), no el núcleo. El núcleo calcula la confinación de cada
    proceso (`profiles.rs`), se la da a `fs` con un número (`op::CONFINE`) y cada petición la lleva
    en `Request::confined`. Las peticiones del propio núcleo llevan 0, y nada las confina: cargar un
    programa no es que el proceso lo lea. Una comprobación nueva de `fs` que lea, cambie o conecte va
    con `may_read`, `may_write` (dentro de `may_change`) o `may_connect`, siempre con la ruta ya
    resuelta.
  - `fs` contesta `error::CONFINED` (-1013), no `EACCES`: `linux::ask_with` lo anota y se lo da al
    programa como `EACCES`. Así no se confunde con un `ACCESS` de `fs` que no es de un perfil.
  - Ejecutar se mira en el núcleo, con la ruta resuelta de lo que corre (`Program::runs`, que en un
    guion son el guion y su intérprete), en `task::load_from_disk`. Los perfiles se leen antes del
    primer programa del disco, por la ranura y no con `storage::read_file`: así no cambian las
    páginas guardadas ni lo que N6 cuenta de lo leído.
  - Un `request(...)` nuevo del protocolo lleva `confined: 0`.
  - Mejora 11, la caché de bloques de `fs` (`fs/cache.rs`) y las rutas que ya resolvió: `op::CACHE`
    (40) dice lo que encontró, y con `length` 1 la vacía antes. N5.5 y N5.6 la vacían antes de
    medir el driver (`tests5::cold_cache`): con ella, `fs` casi no le pide nada. C3 se mide en
    `kernel/m11.sh`, con un disco que se puede escribir. `ONLY=M11` no pasa por N5: antes de una
    tanda medida, un arranque completo.
  - Bajo QEMU TCG, un marco que tuvo código traducido hace lenta cada escritura en él mientras QEMU
    guarde algo de lo traducido. Por eso un marco que el núcleo da para escribir en él se pone a
    cero al darlo: las pilas del núcleo, desde la mejora 12. Una orden que va varias veces más
    lenta solo en arranques completos se mira con `perf` junto a QEMU, con los símbolos de su
    versión (`tb_invalidate_phys_page_range`, `notdirty_write`): así se encontró en la mejora 11.
  - Desde el 2026-11-07 (docs/ampliacion.md) se construye primero y las tandas van después. Un
    arranque del sistema es `ONLY=SYS RUNS=1 bash kernel/run.sh`: el núcleo arranca `helix-launch`
    (`system.rs`, con su guardián) y `tests_sys.rs` lo usa como una persona en la consola. Los
    arranques de prueba no lo arrancan: cuentan las tareas de Linux que quedan.
  - `helix-launch` lee también `/etc/helix/services.d/*` (`kernel/services.d/`). Lo que escribe cada
    servicio va a `/tmp/helix/log/NOMBRE.log`, y `helix-launchctl` le pregunta por
    `/tmp/helix/launch.sock`. Todo en `/tmp/helix` porque el sistema sellado solo escribe en sus
    sitios de datos. Un servicio bajo demanda puede escuchar en `tcp:127.0.0.1:PUERTO`, nunca en otra
    dirección.
  - `helix-api` y `helix-mcp` (`kernel/helix-api`) llevan su propio JSON y su propio HTTP: el
    espacio de trabajo del núcleo no toma nada de fuera (N1.6). Leen `/proc/helix` (`procfs.rs`,
    `helix_file`) y hablan con el gestor por su socket. Ninguno cambia la ley, el sistema inmune ni
    los perfiles: eso solo se propone (`/dev/helix/proposals`, P1), y lo aprueba una persona (R3).
  - P1, el canal de la persona (`helix-kernel/src/person.rs`): las propuestas las guarda el núcleo, y
    quién propone lo anota él. Solo se aprueba en la consola de la persona, que abre Ctrl+Alt+H visto
    en `input::deliver`, antes que ningún programa.
    - Mientras está abierta, `sched::PERSON` deja sin turno a todas las tareas de Linux, y sus
      teclas no llegan a nadie. Al cerrarla, `let_keys_go` suelta las teclas que los programas vieron
      bajar.
    - El núcleo dibuja con su propia letra (`helix-kernel/src/font.txt`) y devuelve lo que tapó.
    - Solo `person.rs` crea una `HumanAuthorization` en el núcleo (`check.sh`).
    - Se prueba con `ONLY=P1 RUNS=0 bash kernel/run.sh`: QMP hace de persona.
    - No añadas ficheros a `/proc/helix`: SYS.5 cuenta 8.
  - El disco puede ir en un NVMe (`DISK=nvme`) y la red en una e1000 (`NIC=e1000`), solo para
    desarrollo: los arranques que cuentan siguen con virtio.
  - D5, USB: un driver `xhci` por controlador (`helix-user/src/bin/xhci.rs`) para todo lo HID de
    sus puertos raíz; dice qué es cada dispositivo con `kernel/input-protocol.rs` (NAME, KEYS, HELLO
    y GONE), que incluyen el núcleo y los drivers. El núcleo numera `/dev/input/eventN` por orden de
    aparición, detrás de los virtio (los de N12 no cambian de número). `xhci/hid.rs` imita a
    `hid-input` de Linux y a su núcleo de entrada (`MSC_SCAN` antes de cada tecla, la rueda en clics
    y en alta resolución, nada de lo repetido): un cambio ahí se compara con Linux con
    `ONLY=D5 RUNS=0 bash kernel/run.sh` (`D5_TRACE=1` añade la traza del xHCI de QEMU).
  - El nombre y la versión de un dispositivo USB son los de `usbhid`: el fabricante y el producto
    (sin sufijo de aplicación), y la versión es el `bcdHID` del descriptor HID, no `bcdDevice`.
  - QEMU da cada evento de QMP al dispositivo activo de su clase: un teclado USB se activa al
    crearse, un ratón o una tableta la primera vez que se le piden informes. Los botones y la rueda
    van al último que se activó (la tableta en los dos sistemas). Y con un solo puerto libre, QEMU
    enchufa un hub suyo: por eso `qemu-xhci,p2=8,p3=8`.
  - En la prueba de D5 el núcleo lee `/tmp/d5.log` de `linux-check teclas` cada cuarto de segundo
    y lo pasa al puerto serie, para que el host vea «D5 ready» y «D5 device d» mientras corre. No uses
    `tests_m7::text` para eso: recorta el final y la última línea esperaría a la siguiente.
  - D4, sonido: el driver `virtio-snd` (`helix-user/src/bin/virtio-snd.rs`) comparte su búfer con
    el **núcleo** (`kernel/sound-protocol.rs`): es el único canal en el que el núcleo toma páginas
    (`sound::deliver` se queda la concesión) y escribe en ellas por el mapa directo. Hasta dónde
    llegan las muestras va en la página de control (GIVEN), no en mensajes: la cola de órdenes del
    driver tiene 16 sitios.
  - `sound.rs` sigue los estados de ALSA. Las llamadas que esperan (HW_PARAMS, PREPARE, DRAIN y
    WRITEI_FRAMES) se repiten al despertar: HW_PARAMS vuelve a elegir con la misma estructura, las
    órdenes al driver recuerdan `pending` y `answer`, y WRITEI guarda lo escrito en `p.written`,
    el mismo campo que las tuberías.
  - Al driver solo van periodos enteros, como el `virtio_snd` de Linux 6.8, y DRAIN completa el
    último con silencio. Por eso un *xrun* solo se ve cuando lo tocado alcanza a lo escrito.
  - `linux-check sonido` y `helix-sound` usan el mismo `helix-sound/src/alsa.rs` (`#[path]`), las
    llamadas de ALSA sin `alsa-lib`. Las señales de `linux-check/src/d4.rs` y de `kernel/d4.py`
    tienen que ser las mismas. Se prueba con `ONLY=D4 RUNS=0 bash kernel/run.sh`.
  - El `virtio_snd` de Linux está en `linux-modules-extra` (113 MB): `run.sh` lo baja solo con
    `ONLY=D4`. QEMU graba lo que suena con `-audiodev wav` a 48000 Hz: con su frecuencia por defecto,
    44100, remuestrearía y las muestras no cuadrarían. El aviso «Could not create a backend for
    voice virtio-sound.in» es del WAV, que no graba.
  - La segunda tanda (docs/ampliacion.md, «un sistema de verdad») compara con Linux por
    `kernel/both.sh`: `ONLY=BOTH PIECE=G1 RUN="/usr/bin/linux-check grupos" RUNS=0 bash
    kernel/run.sh`. Hélix corre la orden desde el fichero de arranque `both.boot`
    (`tests_both.rs`), y Linux, desde su init. `both.py` compara las líneas «PIECE ...» y quita
    antes los códigos de terminal que OVMF escribe por el puerto serie.
  - G1: cada proceso que arranca el núcleo lidera su grupo y su sesión (`sched.rs`, al darle su
    pid), y `fork` los hereda. Las señales de parar paran todo el proceso en el acto, como un
    final (`signals::stop_group`): un hilo parado no recibe turno (`stopped`, aparte del
    `frozen` del sistema inmune). `SIGCONT` lo reanuda al mandarse, antes de mirar qué hace con
    él.
  - Un proceso que hace `setsid` deja su grupo huérfano (su padre está en otra sesión): ahí
    `SIGTSTP`, `SIGTTIN` y `SIGTTOU` se descartan, como en Linux. Una prueba que quiera parar
    con ellas pone al hijo en un grupo suyo.
  - Y1, los pseudoterminales (`tty.rs`): la disciplina de línea sigue a la de Linux, carácter a
    carácter (`receive`, `erase`, `output_char`). Un cambio ahí se compara con
    `ONLY=BOTH PIECE=Y1 RUN="/usr/bin/linux-check tty" RUNS=0`, que también corre el `sh`
    interactivo de BusyBox y compara lo que escribe byte a byte.
  - El terminal de control es de la sesión (`Pty::session`), no del proceso: `/dev/tty` busca el
    que tiene la sesión. Las señales de ^C, ^Z y `SIGWINCH` van al grupo en primer plano con
    `signals::send_group`.
  - Una prueba de terminales que corra en Linux tiene que cerrar el maestro en los hijos que hace:
    lo heredan con `fork`, y el esclavo no se cuelga mientras quede uno abierto.
  - K1, `helix-term` (`kernel/helix-term`): dibuja con la misma `font.txt` que el núcleo, y
    `kernel/k1.py` lee las capturas de QMP letra a letra con ella. Si cambias la letra o el
    tamaño de la celda (12 por 18), cambia los dos.
  - El servicio `consola` (`kernel/services.d/consola`) se mantiene vivo en todo arranque del
    sistema: sin pantalla, `helix-term` espera sin hacer nada.
  - E1: `reboot` (169) lo pueden pedir el gestor (`system::manager`) y una persona, un proceso
    cuya sesión tiene terminal de control (`tty::has_control`). Un servicio o un agente, no.
    `power.rs` lee de AML solo el paquete detrás de `_S5_`. Un arranque que apaga no llega a su
    veredicto: `kernel/e1.sh` mira la salida de QEMU y el evento `SHUTDOWN` de QMP.
  - R1, la red como servicio: el sistema (`system::start`) arranca la red apagada, y solo la
    enciende la persona (`network on`) o lo que recuerda `/home/.helix/network`. Lo que ven los
    programas (`/sys/class/net`, `/proc/net`, `/etc/resolv.conf`, `SIOCGIF*` y netlink) sale de lo
    último que dijo la pila (`net::state`, `netif.rs`), sin preguntarle: nada de eso espera.
  - N18, dos tarjetas: `net.rs` lleva una lista de `Card` (cada una con su driver, su canal de
    control y su cuenta de arranques); el driver de la segunda habla con `net` por su ranura 4, y la
    pila (`helix-net`) elige la tarjeta de cada paquete por la subred de su destino. Lo que ven los
    programas (R1: `/sys/class/net`, `netif.rs`) es solo la primera. Una prueba que necesite la
    dirección de otra la pide con `net::config_on(i)`.
  - N19, las dos ranuras: un disco instalado tiene la partición de arranque, Sistema A, Sistema B (las
    dos del tipo del sistema; la primera es A) y Datos. El estado está en el sector 2 de la partición
    de arranque (FAT32 no lo usa), con el formato de `kernel/slots-protocol.rs`, que incluyen el
    cargador, el núcleo, el instalador y `helix-update`: un cambio ahí toca los cuatro. El núcleo de
    cada ranura es `\HELIX\A\KERNEL` o `\HELIX\B\KERNEL`, ficheros enteros de 16 MiB hechos al
    instalar en un solo tramo, que se reescriben en su sitio: no escribas la FAT desde Hélix.
  - El cargador elige la ranura (gasta un intento o vuelve a la buena) con el Block I/O de UEFI sobre
    su partición, y dice cuál en `BootInfo::slot`; sin estado, el núcleo que lleva dentro, como
    antes. El núcleo es el tercer cliente del driver del disco del sistema (`block::layout_with`):
    sus peticiones llevan `KERNEL_TAG` y van por el canal de informes, como las de `xhci` en la
    mejora 14. Solo `slots.rs` las hace, y solo al estado, a los núcleos de las ranuras y a la
    ranura que no está en uso.
  - Arrancar bien (N19) es la pantalla de entrada (`helix-display`, `helix-session`, `helix-kiosk`)
    y el sistema inmune vigilando, medio minuto seguido, antes de 10 minutos; si no, el núcleo
    reinicia (`slots::watch_boot`). En el primer arranque de la máquina (nada aprendido guardado,
    `learning::first_boot`) basta con que aprenda: solo empieza cuando entra una persona. Un cambio que retrase la pantalla de entrada en la máquina
    emulada puede hacer que una versión buena vuelva atrás sola.
  - `helix-update` es `helix-install` con otro nombre (un enlace en el disco): `--update N`. Lee el
    disco N solo con la propuesta `update N` aprobada, y lo comprueba entero antes de escribir.
  - N20, el arranque verificado: con Secure Boot activo (la variable `SecureBoot`), el cargador arranca
    el núcleo de una ranura solo si lleva una firma de una clave RSA de la `db` del firmware
    (`helix-sign`: ELF, firma y 16 bytes al final). Si no, va a la ranura buena (`last::REFUSED`). El
    cargador no tiene clave propia. `helix-update` toma sus claves de `/etc/helix/keys` del disco
    sellado; sin ellas, comprueba solo los SHA-256, como en N19. Las firmas las hace openssl (`kernel/sign.sh`,
    `helix-install --sign-kernel`, `--make-update --sign`): el código de Hélix nunca lee una clave
    privada. La única que hay en el repositorio es la de las pruebas (`helix-sign`, `rsa::testing`,
    con la *feature* `test-signing`), que no es de nadie.
  - N21, cada arranque cuenta y el rescate. El estado es el segundo formato (`HXSLOTS2`):
    - Cada ranura tiene sus intentos. El cargador gasta uno por arranque, y `slots::watch_boot` se
      los devuelve al arrancar bien, en todo arranque desde una ranura.
    - Sin intentos en ninguna ranura, el cargador arranca su propio núcleo con `BootInfo::rescue`,
      y `rescue.rs` corre `helix-install --rescue` desde `\HELIX\PROGRAMS` (lo copia el
      instalador), solo si su SHA-256 es el de `HELIX_RESCUE_SHA256` (`run.sh`).
    - En el rescate, el driver del disco sirve solo al núcleo (`partitions.rs`, un `LAYOUT` sin
      más clientes), y `storage::system_device` dice cuál es el disco del sistema aunque no haya
      volumen.
    - Lo que decide el rescate (`helix-install/src/rescue.rs`, `sealed.rs`) se prueba en el
      anfitrión. Cada núcleo lleva su sello detrás de `HELIX-SEAL-MARK1` (`seal.rs`, `SEAL_MARK`):
      no quites `seal::mark()` de `main`, o el enlazador la tira.
  - W1, PulseAudio: `helix-sound` habla también el protocolo nativo de PulseAudio por el mismo
    socket (`helix-sound/src/pulse/`; una conexión que no empieza por `HSND` ni `HVOL` lo habla). En
    la sesión, `helix-session` escucha en `$XDG_RUNTIME_DIR/pulse/native` y pasa cada cliente a una
    conexión `sound` del gestor. Un cambio en lo que el servidor contesta se prueba contra
    `connection/tests.rs`, que lee como `libpulse` 16.1.
  - D3, interrupciones: el dispositivo `n` de PCI tiene el vector `0x50 + n` (`irq.rs`). Sus entradas en
    la IDT van en `.text`, no en `.text.hot.0`. Un driver pide las suyas con `Interrupts::enable`
    (`helix-user/src/irq.rs`); con MSI-X escribe él la entrada de la tabla. Espera con
    `Interrupts::wait`: un tic como mucho, así que una interrupción que no llega no cuelga nada. Un
    driver virtio solo quita `VIRTQ_AVAIL_F_NO_INTERRUPT` si el dispositivo aceptó el vector de la cola.
  - G2, grabar: cada dirección del sonido es un `Pcm` de `sound.rs` (`PLAYBACK`, `CAPTURE`), y
    `What::Sound` lleva la suya. Un driver solo tiene captura si dice `READY_IN` y comparte
    `SHARED_PAGES_CAPTURE` páginas: `hda` no lo hace. Las etiquetas de las órdenes son de las dos
    direcciones (`NEXT_TAG`), porque un `DONE` solo dice la suya.
  - C2 (docs/ampliacion.md):
    - El tiempo de CPU de una tarea de Linux son tics del temporizador. `sched::tick` apunta cada tic
      al hilo que interrumpió, en el anillo 3 o en el núcleo (`Task::charge`), y `wait4` suma el
      del hijo al padre. Los relojes de CPU de `clock_gettime` (2, 3 y los negativos) leen eso,
      no el tiempo desde el arranque.
    - Una región de `mmap` que mapea un fichero o el *framebuffer* lleva `MAPS_FILE`: `mremap` la
      mueve, pero no la hace crecer.
    - `mremap` mueve las entradas de la tabla de páginas (`memory::move_page`), no copia nada.
    - Una llamada nueva de número 335 o más tiene que ir también en `linux-check odd`, que espera
      `ENOSYS` en todas las que Hélix no tiene (N4.3).
  - I2, inotify: las vigilancias son rutas, no inodos (`inotify_logic.rs`, probado en el
    anfitrión). Los eventos los da la personalidad al terminar bien cada llamada que cambia algo:
    `on_path`, `rename`, `symlink`, `open` (crear lo dice `storage::made`, un byte del `CREATE`
    de `fs` tras la ruta), `read` y `write` de un fichero del disco, `Drop for Open` (cerrar), y
    `media.rs`. Una llamada nueva que cambie ficheros tiene que llamar a `inotify::changed`, o
    los programas no se enteran. Sin instancias, `inotify::watched()` es falso y no cuesta nada.
  - P2, pidfds y `waitid`: un pidfd es `What::Pidfd(pid)` y se puede leer cuando el proceso ha
    terminado. Quien espera en `poll` lo despierta `processes::ended`, por `pidfd::ended`. `wait4`
    y `waitid` comparten `usage_of` y `account` (el tiempo de los hijos, C2).
  - T2, los temporizadores de POSIX: los guarda `alarms.rs`, con el mismo hilo que `setitimer`, por
    `(pid, número)`. Se ponen en marcha con `kick`, que lo despierta. Su señal lleva `SI_TIMER`, y
    entonces `Info::pid` es el número del temporizador, `Info::status` sus vencimientos de más y
    `Info::value` su `sigval`. `execve` los borra (`alarms::forget`).
  - F2, las tuberías con nombre: el nombre es de `fs` (`Kind::Fifo`, con `MKSOCK` y `length` 1) y lo
    que pasa por ella es una tubería del núcleo (`fifo.rs`, por inodo). `open` cierra enseguida el
    *handle* de `fs` de una tubería con nombre (`attributes.is_fifo()`). Quien espera al otro lado
    guarda su extremo en `Task::fifo_pending`.
  - L2, los enlaces duros: un nodo de la capa cuenta sus nombres (`Upper::names`). `fs` lo libera
    sin nombres ni *handles*, y el commit lo escribe una vez, con `links` igual a sus nombres. La
    operación `LINK` funciona por ruta o por *handle* (con `position` 1, para `O_TMPFILE`).
  - M2, la memoria compartida de System V: los segmentos y las uniones `(pid, dirección)` están en
    `shm.rs`, y mapear y desmapear en `linux.rs` (`attach_frames`, `detach_frames`, marca `SHM`).
    `fork`, `execve` y el final del proceso avisan a `shm` (`forked`, `gone`).
  - S3, las copias dentro del núcleo (`copy.rs`): una llamada que hace varias peticiones al
    servidor guarda en la tarea qué petición espera (`Task::copying`). Al repetirse, `ask` da la
    respuesta pendiente a cualquiera que la pida. Una llamada nueva que encadene peticiones tiene
    que hacer lo mismo (lo hacen `read_disk` y `write_disk` con `disk_done`).
  - T3, las fechas: el núcleo pone la hora en cada mensaje de petición a `fs`, tras la petición
    (`NOW_AT`). `fs` guarda tres fechas por nodo (`Upper::times`; las de las carpetas del disco que
    cambian, en `dir_times`), y el commit escribe la de modificación. `ATTRIBUTES` mide 72: un
    servidor que deja `atime` y `ctime` a 0 da la de modificación para las tres.
  - K3, `fork` con copia al escribir: una página privada escribible pasa a `SHARED | PRIVATE |
    COPY_ON_WRITE` y de solo lectura en el padre y en el hijo. La primera escritura la rompe
    (`memory::break_cow`): en `linux::fault`, en `linux::demand` (las copias del núcleo) y en
    `processes::write_in`. Código nuevo que escriba en la memoria de una tarea por otro camino
    tiene que llamar antes a `break_cow`. Y nada debe hacer escribible una entrada con `PRIVATE`.
  - N2a, IPv6: cada tarjeta de `helix-net` tiene su `ipv6::Ipv6`, con sus direcciones, sus vecinos,
    sus routers y su ICMPv6, y sus tramas salen por `poll` como las demás. Una prueba de
    `helix-net` que cuente las tramas que salen tiene que dejar aparte las de IPv6 (`Kind::Ipv6`):
    al encenderse se comprueba la dirección y se pregunta por routers.
  - N2b y N2c, IPv6 para los programas: en `helix-net`, en el protocolo con `net` y en `sockets.rs`,
    una dirección IP es de 16 bytes, con la IPv4 mapeada (`::ffff:a.b.c.d`). Cada socket IP sabe su
    familia: lo que llega en un `sockaddr` se lee por su propia familia (`sockaddr_of`) y lo que se
    da sale en la del socket (`name_of`). `::1` y 127.0.0.0/8 son la misma tubería del núcleo.
  - `MSG_PEEK` en un socket de red va a la pila como `PEEK`/`PEEK_FROM` y deja los bytes donde están:
    el servidor de Wine mira un byte de cada socket que se puede leer, y hasta N18 cada vistazo se
    comía uno (una descarga de `curl.exe` acababa con «~200 bytes missing»).
  - La ley mira la ruta resuelta de un `OPEN` aunque los permisos o un perfil lo nieguen (`fs` la
    escribe antes de mirarlos): Wine abre por `dosdevices/z:`, y sin eso un `/etc/shadow` negado por
    sus permisos no contaba como bloqueo de la ley (N18.3).
  - A1, los programas aprobados: con sello, un fichero que no está en el disco sellado es
    código si la persona aprobó su SHA-256 (`approvals.rs`). La lista está en
    `/home/.helix/programs` del volumen de datos, del usuario 0. Una prueba que copia un programa
    tiene que cambiarle un byte, o su SHA-256 es el de uno del disco.
  - La vista previa (`ONLY=PREVIEW RUNS=0 bash kernel/run.sh`, `kernel/preview.sh`) no es una
    prueba: el sistema en http://localhost:8080, con la pantalla, el teclado y el ratón por QMP
    (`preview.py`). Por defecto (`PREVIEW_MODE=system`) es el arranque del sistema de B1: la
    pantalla de arranque, la de entrada y la sesión de cada persona. `console` arranca la terminal,
    y `desktop` el escritorio de N13 solo.
    Ocupa el `run.sh` de esta copia hasta que se para (`docker stop helix-os-preview`).
  - U1, los usuarios, sin root: un proceso solo cambia de usuario por `/dev/helix/login`
    (`login.rs`), con la contraseña. Ningún `fs` deja a nadie saltarse los permisos, salvo al
    propio núcleo (credenciales 0): las peticiones de un hilo del núcleo no miran permisos, las
    de un programa de Linux sí (`linux.rs`, `ask_with`). Las contraseñas de prueba están en
    `kernel/accounts.py`, y `/etc/shadow` es del usuario 0, que no es nadie. `helix-term` entra
    antes del intérprete: una prueba de pantalla tiene que entrar primero (`k1.py`, `login`).
  - V1, el volumen de datos: `storage.rs` lleva dos volúmenes (`SYSTEM` y `DATA`), y cada
    petición va al suyo por la ruta (`/home`), por el *handle* (`DATA_HANDLE`, el bit 40) o, si es
    `SYNC` sin *handle*, al de datos. Los inodos del de datos llevan `VOLUME_INODES` (el bit 60):
    para saber si un fichero está en el disco sellado, `Attributes::on_system_disk`, no
    `writable`. Una ranura (`slot`) que da `storage` es la del sistema o, desde `SLOTS`, la del de
    datos: no la uses como índice de un solo volumen.
  - La cuarta tanda (`docs/ampliacion.md`) se construyó en paralelo, con un agente por pieza, y se
    junta en la rama `tanda4`, que no llega a `main` hasta que sus pruebas pasan.
  - B1, el arranque del sistema: es el que lleva `\HELIX\PROGRAMS\system.boot` (`startup.rs`); sin
    fichero de arranque sigue siendo el de N1 a N11. En él, los servicios son `helix-system`
    (999, sin entrada posible) y solo esa cuenta abre `/dev/fb0` y `/dev/input`. Las consolas
    (`consoles.rs`) son `ioctl` sobre `/dev/fb0`: `0x48c0` CLAIM, `0x48c1` STATE y `0x48c2` SHOW, y
    `POLLPRI` cuando cambia quién está delante. Fuera de ese arranque, CLAIM no hace nada. Los
    registros de `helix-launch` son 0600 allí: las pruebas los leen con `tests_b1::kernel_text`.
  - L1, las sesiones: `helix-session` es el gestor (como 999), el hijo que entra por
    `/dev/helix/login` y la sesión (como la persona). Los sockets del sistema (`launch.sock`,
    `time.sock`, los de `helix-display`) son de 999: la sesión los pide al gestor, que mira qué
    deja pasar (`serve_session.broker`, `wayland`, `ctl`).
  - U2: las cuentas nuevas y las contraseñas cambiadas están en `/home/.helix/{passwd,group,shadow}`
    (del usuario 0), y `accounts.rs` las mezcla con las del disco sellado: lo de los datos manda.
  - I1: la GPT la lee el driver (`gpt.rs`, `PROBE`/`PROBED`), no el núcleo; con particiones de
    Hélix, un driver sirve a dos `fs` (`LAYOUT`, `partitions.rs`). `/dev/helix/disk/N`,
    `/dev/helix/system` y `/dev/helix/loader` solo los abre el proceso cuya propuesta `install N`
    aprobó la persona (`disks.rs`). El segundo virtio-blk solo es `/home` si tiene helixfs y no GPT.
  - C1: `helix-display` compone varias ventanas (`wm.rs` es lógica pura, con pruebas en el
    anfitrión). El escritorio es la ventana de `app_id` `helix-desktop`. Su control,
    `$XDG_RUNTIME_DIR/helix-display.ctl`, una orden por línea (`list`, `focus`, `minimize`,
    `maximize`, `close`, `area`, `top`, `watch`). `HELIX_DISPLAY_INPUT` es una FIFO solo para pruebas.
  - O1, GNOME: el portapapeles es `helix-display/src/data.rs` (`wl_data_device_manager` 3, sin
    arrastrar); el descriptor de `receive` va tal cual al dueño (`send`), y `helix-display ctl
    selection` lee la selección como texto. El bus de sesión lo arranca `helix-session` (`bus.rs`):
    `dbus-daemon` en `/tmp/run-<uid>/bus` (lo abre a 0777, la sesión lo cierra a 0700), y
    `helix-session --bus` es lo mismo, solo, para las pruebas. La sesión da también `GTK_A11Y=none`,
    `NO_AT_BRIDGE=1`, `GSETTINGS_BACKEND=keyfile` y `GSK_RENDERER=cairo`. Los `*.gschema.override` de
    `kernel/apps/` los compila `n13-build.sh` (el de O1 deja la calculadora sin bajar monedas, R9).
    `kernel/o1-host.sh` prueba los dos programas en un contenedor; `ONLY=O1 RUNS=0` arranca la prueba.
  - X1, los programas de X11: `helix-display` es el gestor de ventanas X de cada Xwayland (`xwm.rs`; los
    bytes de X11, nuestros, en `x11proto.rs`). Xwayland 23.2 solo da superficie a las ventanas que el
    gestor redirige a mano con Composite (`RedirectSubwindows`), dice el serial de cada superficie con
    un mensaje `WL_SURFACE_SERIAL` al gestor (no con una propiedad), y no acepta programas hasta que
    el gestor coge `WM_S0`. Cada programa de X11 de Inicio pasa por `helix-display x11` (`x11run.rs`):
    su propio Xwayland, su `:N` (el nombre abstracto atado sin escuchar, el socket en
    `$XDG_RUNTIME_DIR/x11/XN` y el enlace en `/tmp/.X11-unix`), y la orden `xwayland :N` con dos
    descriptores por la conexión de control. `serve_windows.py` sabe que es de X11 por `X-Helix-X11` o
    por las bibliotecas del ELF. A un Xwayland no se le ofrecen los dos protocolos de W2 (con el puntero
    relativo, `xterm` perdía su Ctrl+clic tras salir el ratón de su ventana). En el anfitrión,
    `bash kernel/x1-host.sh`; el arranque, `ONLY=X1`.
  - W2, Wine con ventanas: el driver de Wayland de Wine 9.0 (`winewayland.drv`, en `libwine`) se
    elige con `HKCU\Software\Wine\Drivers`, `Graphics` = `wayland`, que lleva la plantilla del prefijo
    de las personas (`/usr/lib/helix/wine-prefix`, de `lab/wine/prefix.sh`), no el prefijo de N10. No
    arranca sin `zwp_pointer_constraints_v1` ni `zwp_relative_pointer_manager_v1` (`constraints.rs`).
    Wine dibuja su propio marco y abre una conexión por proceso con ventanas: un `.desktop` con
    `X-Helix-Frame=program` lo lanza `serve_windows.py` con un socket suyo, que entrega a
    `helix-display` por la conexión de control (`listen program APP_ID` y el descriptor, `listen.rs`).
    `helix-wine` hace `~/.wine` desde la plantilla (enlaces al disco sellado, el registro copiado) y
    deja lo que dicen Wine y el programa en `$XDG_RUNTIME_DIR/helix-wine-NOMBRE.log`. Sin `fonts-wine`
    los botones del título salen como «0 1 r»; sin `evdev.xml` de `xkb-data`, Wine no tiene teclado.
    Wine escribe el registro en su sitio: `prefix.sh` copia los `.reg` de la plantilla, no los enlaza.
  - J1, el navegador (`kernel/helix-web/web.c`): se compila con el quiosco (`n13-build.sh`). En
    WebKitGTK 2.52 `enable-hyperlink-auditing` no hace nada: los `ping` de los enlaces y los
    *beacons* los para una regla de contenido (`block_pings`), y sin ella no arranca. Un certificado
    malo solo pasa por los ficheros de la persona (`~/.config/helix-web/anchors.pem` y
    `exceptions`); el almacén del sistema es el `ca-certificates.crt` que hace `n13-build.sh`.
    `kernel/j1.sh` cambia el `/etc/resolv.conf` del contenedor mientras corre (el DNS de QEMU le
    pregunta a él) y lo devuelve al acabar. En el anfitrión: `bash kernel/j1-host.sh`.
  - H1 y S2, el sonido: `sound.rs` elige la tarjeta (virtio-sound primero; si no, la primera PCI
    de clase 04/03, con el driver `hda`), y `system::start` la arranca. El volumen lo aplica
    `helix-sound` (`HVOL`). En QEMU, `hda-output` va con `mixer=off`, o las muestras no son
    exactas; y el contador de respuestas de la RIRB de QEMU solo vuelve a empezar con RINTCTL
    encendido.
  - S2, la hora: el núcleo solo acepta `clock_settime` de `/usr/bin/helix-time`, del disco
    sellado, y solo después de `clock sync on`. `/etc/helix/version` lleva el commit del que
    `run.sh` hizo el disco.
  - `helixfs.py`: `--folder` no hacía sus carpetas si había `--file` o `--text` (el nombre del
    bucle tapaba el argumento), y el disco sellado no tenía `/home`. Arreglado en la cuarta tanda:
    el sello de antes y el de después no son el mismo.
  - D6, AHCI: el driver de un disco SATA elige el puerto por lo que hay en el disco (el primero
    con la marca de helixfs en el bloque 0 o 1). En QEMU, la partición de arranque va siempre en
    el puerto 0 del AHCI de q35, y el disco de Hélix en el 2 (`DISK=ahci`). QEMU no deja un disco
    IDE de solo lectura: el sellado va con `snapshot=on`.
  - D7, el teclado PS/2: el único driver que toca puertos, y solo 0x60 y 0x64, por `port_in` y
    `port_out` con la capacidad `pci::LEGACY_I8042`. Ninguna otra tarea del anillo 3 debe tocar
    puertos: no le des a nadie `IOPL` ni un mapa de E/S en la TSS. Lo que una tarea escribe sale
    por el puerto serie detrás de `HELIX-TASK <nombre>: `, y las pruebas que lo buscan no lo
    anclan al principio de la línea.
  - A3, instalar programas de Ubuntu: `helix-get` (`kernel/helix-get`, musl, sin nada de fuera)
    comprueba `InRelease` con el `gpgv` de Ubuntu (`kernel/apps/a3.txt`) y desempaqueta con su
    propio ar, tar, gzip, zstd y xz. Lo que ejecuta lo aprueba la persona de una vez (propuesta
    `package`, `person.rs`); `forget` lo quita sin la persona (`approvals.rs`: cada SHA-256 lleva su
    porqué, `<uid> <paquete>`). Para probarlo en Linux antes que en Hélix: `helix-get/dev/try.sh`
    (con la *feature* `dev` y `dev/kernel.py` en lugar del núcleo), que además compara 170 paquetes
    desempaquetados con los de `dpkg-deb -x`. Lo que el disco tiene entero para las dependencias está
    en `/var/lib/helix-get/system` (`n13-tree.sh`).
  - D8, las memorias USB: el almacenamiento masivo está en el mismo `xhci` de D5
    (`xhci/storage.rs`), y el servidor de ficheros es `fat` (`helix-user/src/bin/fat.rs`), no
    `fs`. Lo que es FAT32 y exFAT (`fat/*.rs`) es lógica pura: se prueba en el anfitrión con
    `rustc --edition 2024 --test kernel/helix-user/src/bin/fat/tests.rs` sobre las imágenes de
    `kernel/d8-images.sh` (en `kernel/out/d8/`). Lo que `fat` muestra de la FAT32 tiene que ser lo que
    da el `vfat` de Linux (`d8-fat32.list`, hecha montándola en un contenedor privilegiado): no
    cambies modos, enlaces, tamaños de carpeta ni bloques sin mirar esa lista.
  - E2, ext2 a ext4, solo lectura: es el tercer sistema de ficheros de `fat` (`fat/ext4.rs`), no un
    servidor aparte. Una `Entry` de ext lleva `unix` (su modo y sus enlaces), y su sitio es su inodo
    (`Place { dir: 0, .. }`). Un bloque 0 en sus tramos es un hueco (ceros). Lo que da `fat` de ext se
    compara con el árbol del que salen las imágenes (`kernel/e2-images.sh`, `tree.list`), no con un
    Linux montado: `mke2fs -d` pierde los nanosegundos y lo que pasa de 2038, y el guion los vuelve a
    poner con `debugfs`.
  - E3, NTFS, solo lectura: el cuarto sistema de ficheros de `fat` (`fat/ntfs.rs`). Lee sus
    ficheros él mismo (`Ntfs::read`), no por el camino de clusters de `volume.rs`. Las imágenes de
    prueba las escribe la libntfs-3g de Ubuntu llamada desde Python (`kernel/e3-fill.py`).
    libntfs-3g da `EBUSY` o pierde cambios si una carpeta está abierta dos veces: el guion cierra
    cada fichero por su carpeta (`ntfs_inode_close_in_dir`) y hace el enlace duro al final, con
    todo cerrado. Sus enlaces simbólicos son de Interix: el lector los esconde como ntfs-3g.
  - El núcleo tiene un tercer volumen, MEDIA (`storage.rs`), y `media.rs` lo monta en
    `/media/<etiqueta>`: `/media` está en el disco sellado, es de 0 y es un sitio de datos, así que
    solo el núcleo hace ahí la carpeta de cada memoria. Los *handles* de una memoria llevan el número
    de su montaje: uno de una memoria anterior da `EIO`. Expulsar es `umount2` (el `umount` de
    BusyBox), solo de su dueño.
  - Nunca FUSE en un contenedor de prueba: un montaje FUSE que se queda sin su demonio en la VM de
    WSL2 cuelga todo `sync()` de la máquina, y los contenedores que lo esperan no se pueden parar
    (papercuts.md, 2026-11-21). Por eso `d8.py exfat-fill` llena la imagen exFAT sin montarla.
  - `n12.wait_for` (y con él los `d*.py inject`) busca líneas que **empiezan** por el texto: las
    marcas para la persona de QMP van solas en su línea (`kprintln!("D8-swap")`).
  - Los paquetes de N6 (`libc6`, `coreutils`) se bajan a `kernel/out/packages/` con sus
    SHA-256 fijados en `kernel/run.sh`, que también fija el de cada fichero que va al disco
    (`kernel/out/packages/files.txt`, escrito por `run.sh`).
  - Mejora 13, fase 1 (S1): el cargador pasa una página por debajo de 1 MiB (`MEMORY_TRAMPOLINE`,
    `BootInfo::trampoline`), y la MADT se lee por la RSDP de E1 (`BootInfo::acpi`). Las demás CPUs
    arrancan en `smp::start`, antes de las pruebas, y dicen que
    están. Desde la fase 2 entran luego en el planificador: esperan en su bucle ocioso, en la pila con
    la que arrancaron, hasta que otra las despierta (un `WAKE`, `smp::wake_one`), y desde entonces
    corren hilos como la de arranque.
  - El trampolín (`smp.rs`) está en `.rodata` y se copia a esa página; el núcleo escribe en la copia
    lo que solo se sabe al arrancar. Corre sobre unas tablas de páginas suyas (la mitad del núcleo y
    la página uno a uno: las del núcleo no mapean la mitad baja), que se sueltan cuando han llegado
    todas.
  - Dentro del núcleo, GS es el bloque de la CPU (`smp::PerCpu`): `swapgs` al entrar desde el anillo 3
    y antes de volver (`trap_common`, `syscall_entry`). Mientras, el GS de la tarea (el de Wine) está
    en `KERNEL_GS_BASE`, y es ahí donde lo escribe `sched`. Cargar un selector en GS (`gdt::load`) pone
    su base a cero: el bloque se escribe después. Las pilas de cada CPU van en ranuras propias, después
    de las de los hilos (`memory::alloc_cpu_stack`): un caso de N8 corre 48 hilos, de 64 ranuras.
  - `serial::print` toma un cerrojo por línea (el id de APIC de quien escribe). Una CPU que falla a mitad
    de su propia línea sigue escribiendo, para decir por qué.
  - Mejora 13, fase 2: el cerrojo grande (`bkl.rs`, de turnos). Lo toma toda entrada al núcleo de una
    CPU que no lo tiene ya, y lo suelta `trap_common` al volver al anillo 3 o al bucle ocioso, ya en la
    pila de lo que retoma (`PerCpu::exit`, una palabra con todo lo que hace la salida, casi siempre 0).
    Mientras la CPU de arranque es la única en el planificador (`bkl::SOLO`, siempre con `-smp 1`), lo
    tiene para siempre y ninguna entrada paga por él. Un hilo del núcleo lo tiene mientras corre: con hilos del
    núcleo listos, las demás CPUs esperan a la entrada, con las interrupciones apagadas. Por eso un hilo
    del núcleo que espera algo de otra CPU duerme al menos un tic (`sched::sleep`), nunca cede en bucle.
  - Solo la CPU de arranque cuenta `TICKS`, y antes de tomar el cerrojo: una CPU que lo espera no para
    el tiempo. Las demás, sin nada que hacer, paran su temporizador (`apic::timer`: en la máquina
    emulada cada interrupción y su fin toman el cerrojo global de QEMU, que necesitan también las CPUs
    que corren) y esperan un `WAKE`. Un hilo que se despierta espera al siguiente cambio de la CPU que
    lo despertó (como con una CPU; como mucho un tic), y `switch_once` despierta otra CPU con un `WAKE`
    cuando deja un hilo que aún podría correr (se le acabó el turno o lo cedió) y hay alguno que otra
    CPU podría tomar. Con un `WAKE` en cada despertar, una petición y su respuesta (N3.6) iban de una
    CPU a otra con una interrupción en cada sentido: 551 275 ciclos la ida y vuelta, en vez de unos
    91 000. Mirar los 64 huecos en cada cambio también se notaba en cada ida y vuelta (M11.1).
  - Cada CPU tiene su hilo en marcha (`PerCpu::current`, que `smp::current` lee de una vez: vale en un
    hilo del núcleo con interrupciones, que puede seguir en otra CPU) y su bucle ocioso, que no es una
    ranura (la CPU de arranque lo tiene en su pila de CPU). `smp::this()` solo con las interrupciones
    apagadas. Un hilo corre en una sola CPU a la vez (`Thread::cpu`).
  - Al cambiar de hilo `trap_common` carga CR3 (toda la TLB, también con el mismo espacio) ya fuera de
    la pila del que deja: cargado antes en `switch_once`, la CPU volvía a tomar entradas de esa pila, y
    escribir luego el primer marco de un hilo nuevo en la ranura reutilizada iba a parar al marco
    viejo. Entre medias nada necesita el espacio siguiente: el núcleo llega a la memoria de una tarea
    recorriendo él sus tablas (`syscall::copy_user`), nunca por CR3. El bucle ocioso corre sobre las
    tablas del núcleo.
  - Mejora 13, fase 3 (S3): los hilos de un mismo proceso corren a la vez en varias CPUs (ya no hay
    `busy_elsewhere`). Cuando una entrada al núcleo quita o rebaja una página de un espacio que otra
    CPU tiene en CR3 (`PerCpu::root`), `memory` lo apunta en `tlb.rs`, y la página física se suelta
    después. Antes de soltar el cerrojo, `tlb::finish` pide a cada una de esas CPUs que vacíe su TLB
    (`PerCpu::flush_wanted` y un IPI `FLUSH`) y espera a que lo haga (`flush_done`). Una CPU contesta
    en la interrupción `FLUSH`, que no toma el cerrojo, o, si espera el cerrojo con las interrupciones
    apagadas, en su bucle de espera (`bkl::wait_for`, `smp::flush_if_asked`): si no, las dos se
    esperarían para siempre. Así `munmap` y `mprotect` no vuelven antes, y nada se suelta antes.
    `memory::destroy_address_space` se para si otra CPU aún tiene ese espacio.
  - La mitad del núcleo también: la CPU que crea un hilo escribe su primer marco en la pila del hilo
    y la guarda en su TLB hasta su siguiente cambio. Por eso `memory::free_kernel_stack` suelta los
    marcos solo tras una ronda de `FLUSH` a todas las CPUs que no están en su bucle ocioso
    (`tlb::kernel_stack_gone`). Sin eso, el primer marco de un hilo nuevo en una ranura reusada iba
    al marco viejo, y el hilo arrancaba de ceros (un `#GP` en el `iretq` de `trap_common`). Código
    nuevo que toque la pila de un hilo que no corre en esa CPU tiene el mismo problema.
  - Dos hilos que fallan a la vez en la misma página sin tocar: el segundo la encuentra ya puesta.
    `linux::fault` mira primero si la página ya permite el acceso (`allows_now`), y entonces solo
    invalida su entrada y vuelve. `execve` espera (`sched::retry_later`) hasta que ninguna otra CPU
    corre el espacio viejo, salvo el prestado de `vfork`.
  - La afinidad (S4): `Thread::affinity`, que heredan los hilos y procesos nuevos. `can_run` la mira, y
    `must_leave` saca a un hilo de una CPU que ya no le toca. Una llamada al sistema que se queda sin
    hacer porque el hilo deja su CPU a la entrada se repite (`rip -= 2`) cuando vuelve a correr.
    `/sys/devices/system/cpu/online` y `possible` dicen las CPUs en marcha (`smp::online_mask`).
  - El APIC (para la mejora 14): `apic.rs` va por la ventana de memoria o, si el firmware dejó el modo
    x2APIC (`IA32_APIC_BASE`, EXTD), por los MSR. La CPU de arranque mira el modo (`apic::learn_mode`)
    antes de tocar su APIC, y las demás se ponen en el mismo al arrancar (`apic::match_mode`). La MADT
    da CPUs con entradas de tipo 0 y de tipo 9. Una línea de arranque (`smp::tell_firmware`) dice lo
    que dejó el firmware. `X2APIC=1 SMP=4 bash kernel/m13.sh` lo prueba en QEMU (un fichero de arranque
    `x2apic`).
  - S6: `bkl::wait_for` cuenta las esperas de cada CPU (`PerCpu::lock_waits` y `lock_cycles`), y
    `tests_m13.rs` las dice en líneas de desarrollo. `kernel/m13-linux.sh` corre lo de S2 en el Linux
    de Ubuntu, en la misma máquina emulada.
  - Una tarea que otra CPU termina, congela o para (G1, `sched::set_stopped`) mientras corre, o una de
    Linux cuando se abre la consola de la persona (P1, `sched::PERSON`), deja su CPU en su siguiente
    entrada al núcleo (`sched::must_leave`, y un `WAKE` para que sea ya): no hace ni una llamada más.
    Solo se mira cuando `sched::leave_now` lo marca (`PerCpu::leave`): quien termine, congele o pare
    un hilo, o cierre el paso a las tareas de Linux, pasa por ahí.
    Apagar, reiniciar o parar (E1, `power.rs`) para antes las demás CPUs con un `STOP`
    (`smp::stop_others`): ningún programa sigue corriendo en ellas. Si se recoge
    (`reap`) antes, desde una llamada al sistema, queda libre para todos (`Thread::reaped`) y su pila, el
    espacio de una tarea de Hélix y su `linux::Task` (que puede soltar el del proceso) los suelta
    `sched::bury` en una entrada al núcleo, cuando ninguna CPU está ya en ella. Un hilo del núcleo que
    recoge espera un tic.
- El escritorio (`ui/`):
  - El servidor de la shell (`ui/serve.py`) ejecuta programas en dos sitios, y en ninguno más:
    el intérprete de la persona por un pseudoterminal (T1, `serve_pty.py`, solo con `--terminal`)
    y los programas de Inicio (C1, `serve_windows.py`, `POST /launch`, sin shell). La prueba H2
    del hito H mira las llamadas con `ast`; un módulo nuevo no ejecuta nada.
  - Sus rutas viven en módulos (`serve_<área>.py`): `ROUTES_GET` y `ROUTES_POST` (R2, S2),
    `extra()` (F1, T1), `serve_session.handle` (L1, U2) y `serve_windows` (C1). En una sesión
    de Hélix, `serve_session.handle` va primero en cada `do_*`: sin la cookie del secreto de la
    sesión (`HELIX_SESSION_TOKEN`), 403. Ese secreto es también la llave de `/files` y `/pty`.
  - Mientras el escritorio está bloqueado, el servidor responde 423 a todo salvo a
    `/lock` y `/unlock`. Un endpoint nuevo pasa por `locked_out` como los demás.
  - Lo que el escritorio guarda en la máquina vive en la carpeta de estado del servidor
    (`--state-dir`): ficheros, composición, cerradura, reloj y notificaciones.
  - Z1: el quiosco pinta sin compositing, en la CPU. Cada cambio del DOM repinta su zona y todo lo
    que hay debajo, y cada fotograma de una animación también. Por eso nada se anima para siempre
    salvo con `data-effects="full"`, lo que se dibuja cada pocos segundos compara antes de poner
    (`put`, `classed`, `drawn` de `shell.js`; `data-drawn`), y el fondo es una imagen (`ui/helix.png`,
    de `ui/helix.svg` con `kernel/z1-helix.py`): WebKit vuelve a dibujar entero un fondo SVG en cada
    repintado. Un cambio que pinta se mide con `bash kernel/z1-host.sh` (Z1.1, a velocidad nativa,
    con `Z1_BEFORE` contra la página de antes).
- Hélix Live (`os/`):
  - **QEMU en Docker no tiene KVM** en Windows 10, porque WSL2 no da virtualización
    anidada: la máquina se emula por software y arrancar tarda minutos.
  - El sistema base queda en caché en el volumen `helix-os-work`
    (`docker volume rm helix-os-work` para empezar de cero).
  - No edites `os/build.sh` ni `os/boot-test.sh` mientras se ejecutan: bash lee el guion
    según avanza.
  - En la máquina emulada, cargar los programas BPF tarda segundos. Nada que deba
    aprenderse desde su arranque puede lanzarse tras una espera fija: `helix capture
    --ready FILE` avisa cuando el sensor está enganchado.
  - Una comprobación de «calma» tiene que exigir actividad: un servicio congelado también
    está en calma (hito C, primera pasada).
  - tty1 es el escritorio (`helix-desktop.service`); `helix top` está en tty2.
  - El núcleo de Ubuntu trae el LSM BPF compilado pero no activo: la entrada de arranque
    añade `lsm=…,bpf`, y sin eso el enforcer no carga.
- No recompiles `target/` (helix para musl, `target/sensor`, `target/enforcer`) mientras
  corre una pasada del laboratorio: el contenedor tiene esos binarios montados y en
  ejecución. Para trabajar en paralelo, compila con otro `--target-dir` u `OUT=`.
- Los programas BPF se compilan con `-fms-extensions`: los kernels recientes incrustan
  structs anónimos con nombre (por ejemplo, `struct filename` mete `name` en uno) y, sin
  esa opción, clang no ve sus campos. Lo destapó la CI, cuyo kernel es más nuevo que el
  6.18 de WSL2.
- Las mitades de **prueba** de ADFA-LD y de PLAID ya se usaron (puertas 1a y 1a′): no se
  ajusta nada mirándolas. Para elegir hiperparámetros, solo `--half dev`.
- LID-DS 2021 solo se distribuye por Proton Drive (enlace en el README de
  github.com/LID-DS/LID-DS), que no se puede descargar por script. Sus `.zip` no se
  extraen a disco: `lab/lidds_export.py` lee solo `<nombre>.sc` y `<nombre>.json` de
  cada uno. El formato está sacado del cargador oficial (`dataloader/syscall_2021.py`,
  `recording_2021.py`); si los ficheros reales difieren, se adapta el conversor mirando
  solo la estructura, nunca resultados (`docs/fase1.md`, puerta 1a″).
- Los `.npz` de DongTing son pickle: nunca `np.load(allow_pickle=True)`. Usa
  `lab/npz_export.py`, que solo admite las clases de numpy que necesitan, y en sus listas
  el orden es [entrenamiento, validación, prueba normal, ataques], comprobado con ADFA-LD.
- El laboratorio necesita un contenedor `--privileged --cgroupns=private` y tracefs
  montado dentro (`lab/setup-cgroups.sh` lo hace). Sin tracefs, bpftrace dice
  `tracepoint not found` aunque el kernel lo tenga.
- `sha2` necesita `force-soft` para `x86_64-unknown-none` (ya configurado en
  `crates/helix-audit/Cargo.toml`); sin eso, rustc sale con el código 101.
- Las explicaciones y la salida de la CLI están en inglés como el resto del código.
- El corrector ortográfico (cSpell) lee `cspell.json`: inglés y español, y las palabras propias del
  proyecto en `.cspell/helix-words.txt` (Linux, los nombres de Hélix, el español de los comentarios).
  Una palabra nueva y correcta va ahí (el arreglo rápido «Add to project dictionary»). Para los
  documentos, que están en español, hace falta la extensión del diccionario español
  (`.vscode/extensions.json` la recomienda).
- Los ganchos LSM-BPF son **globales al kernel de WSL2** (lo comparten Docker Desktop y
  las distros). `helix-enforcer` solo actúa sobre los cgroups que recibe; no lo lances
  pasándole el cgroup raíz. Si muere su padre, muere él y se sueltan los enlaces.
- `enforcer/` y `sensor/` son GPL-2.0 por exigencia del kernel (los programas LSM-BPF,
  `bpf_d_path` y la lectura de memoria del kernel solo admiten licencias compatibles con
  GPL).
- **bpftrace es inyectable**: escribe las rutas y los nombres tal cual, así que un fichero
  con un salto de línea en el nombre fabrica líneas del bus. Solo sirve para comparar
  (`--sensor bpftrace`). Además, avisa de `Lost N events` por stdout, no por stderr.
- En helix-sensor, el lector no se despierta en cada evento (`WAKE_AFTER`, lectura cada
  10 ms): despertarlo en cada envío frenaba 4 veces un proceso con muchas llamadas en
  WSL2. No vuelvas a `bpf_ringbuf_submit(e, 0)`.
- helix-sensor lee las aperturas en `do_filp_open`, así que el `exec` también aparece como
  una apertura de lectura del binario (`O <tid> ... /usr/bin/python3`), igual que lo ve
  el gancho `file_open` del enforcer.
- Un cambio en el motor que deba ser solo de velocidad se demuestra con los JSON de
  `eval adfa --half dev --calibrate dev` y `eval plaid --half dev --window 50`, idénticos
  byte a byte antes y después (`docs/evidence/engine-bench/`).
- Los lotes del bus (`sensor::BATCH`) se reservan enteros y son pequeños a propósito.
  Lotes grandes que crecen al llenarse hacen que el `malloc` de musl pida páginas nuevas
  al kernel en cada lote: un 20 % del tiempo. Para perfilar el binario musl, compílalo
  con `-C force-frame-pointers=yes` y usa `perf ... --call-graph fp`; el `memcpy` de musl
  no se deja desenrollar de otra forma.
- Toda línea que lea helix pasa por `sensor::lossy_lines` (o `stream_lines`) y por `Stream::accepts`
  (R11): no leas un flujo con `BufRead::lines()`, que se para al primer byte que no es
  UTF-8.
- No edites ficheros con Python `open(p, 'w')` en Windows: escribe CRLF. Usa
  `newline='\n'` o el tool Edit (`check.sh` lo vigila).
- Los ficheros `.sh` y `.py` del laboratorio deben tener finales de línea LF
  (`.gitattributes`); con CRLF fallan dentro del contenedor.
