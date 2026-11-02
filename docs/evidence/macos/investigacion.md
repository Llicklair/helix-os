> **Registro.** Investigación del 2026-11-02 para un N11 que iba a ser la personalidad macOS. Ese
> mismo día Marcos dejó la compatibilidad con macOS (docs/nucleo.md, «macOS: sus ideas, no sus
> programas»), y N11 pasó a ser el sistema sellado. Queda como registro de lo que se encontró. El
> analizador de Mach-O que se cita (`machoinfo.py`) era una herramienta de un solo uso y no está
> en el repositorio.

# N11 · programas de consola de macOS en el núcleo de Hélix: investigación

Fecha: 2026-11-02. Solo investigación: no se ha tocado el repositorio.

Método. Leí el código abierto de Apple (`apple-oss-distributions`: xnu, Libsystem, libpthread,
libmalloc, Libc, dyld), el de Darling (darling, darlingserver, darling-xnu) y la documentación de
GitHub, Rust y Apple. Además bajé tres binarios Mach-O x86_64 publicados por sus autores (uutils
coreutils, jq, ripgrep) y leí sus comandos de carga con un analizador propio
(`scratchpad/scripts/machoinfo.py`, solo lectura). En cada punto se marca qué está **verificado**
(en el código fuente o en el binario) y qué es **inferencia**. Las fuentes van al final.

---

## 0. Resumen

- **El contrato del núcleo de macOS es público.** XNU es código abierto (APSL 2.0). El formato
  Mach-O, la pila inicial, las clases de llamada (`0x1000000` para Mach, `0x2000000` para BSD y
  `0x3000000` para las dependientes de la máquina), el acarreo como señal de error, la commpage en
  `0x7fffffe00000` y el TSD en `%gs` se leen directamente en `bsd/kern/mach_loader.c`,
  `bsd/kern/kern_exec.c`, `bsd/dev/i386/systemcalls.c` y `osfmk/i386/cpu_capabilities.h`. Es el
  mismo caso que Linux en N4: escribir la personalidad desde lo publicado y comprobarla por caja
  negra.
- **Lo difícil no es el núcleo, es el userland.** Todo programa de macOS enlaza
  `/usr/lib/libSystem.B.dylib` y lo carga `/usr/lib/dyld`. En macOS 11 y posteriores esas
  bibliotecas solo existen dentro de la caché compartida de dyld. Ni esos binarios ni el SDK se
  pueden usar fuera de hardware de Apple (contrato de Xcode, §2.5 y §2.7). Así que Hélix necesita su
  propio libSystem y su propio dyld, igual que Wine trae sus DLL y no las de Microsoft. Hay tres
  maneras: el de Darling, uno construido con el código abierto de Apple, o uno escrito por Hélix.
- **Parte del libSystem de Apple no es abierta.** `libSystem_initializer` llama a los
  inicializadores de libxpc, libtrace, libsecinit, containermanager y corecrypto, y esos no están en
  `apple-oss-distributions` (verificado). Además, el arranque de libpthread hace una llamada MIG
  `host_info()` por `mach_msg` y aborta si falla (verificado). Con el userland de Apple, Hélix
  necesita Mach IPC desde el primer programa. Con uno propio, no.
- **Darling sirve, pero como Wine no.** Hoy (`v0.1.20260608`, activo: hay commits del 2026-11-02)
  Darling ya no tiene módulo de núcleo. Lo sustituye `darlingserver`, un proceso de Linux que lleva
  dentro trozos de XNU. El `libsystem_kernel` de Darling traduce cada llamada de macOS a llamadas de
  Linux dentro del propio proceso. Para correr tal cual sobre la personalidad Linux de Hélix, pide
  mucho más que Wine: espacios de nombres de montaje y de PID, overlayfs, `/proc/<pid>/maps`,
  `process_vm_readv` y `process_vm_writev`, y `epoll`, `eventfd`, `signalfd`, `timerfd` y
  `memfd_create`, que Hélix aún no tiene (N10 los deja en `ENOSYS`). Y `darlingserver` junta en un
  mismo binario código GPLv3 y código XNU (APSL 2.0), las dos licencias que `docs/nucleo.md` dice
  que no pueden ir juntas.
- **Lo que piden los programas ajenos está acotado, y lo he medido.** jq 1.8.2, uutils coreutils
  0.12.0 y ripgrep 15.2.0 (x86_64, publicados por sus autores) importan entre los tres **346
  símbolos** distintos de libSystem y ningún otro símbolo. Ninguno importa funciones `mach_*`.
  uutils enlaza además Foundation, libobjc y libiconv, pero no importa nada de ellas. Ninguno de los
  tres está firmado (no tienen `LC_CODE_SIGNATURE`).
- **Las referencias sin Mac: GitHub Actions.** Hay runners x86_64 estándar: `macos-15-intel` y,
  desde el 2026-02-26, `macos-26-intel`. GitHub deja de dar Intel tras retirar la imagen de macOS 15
  en «otoño de 2027». En un repositorio privado cuestan 0,062 $ por minuto; el plan Free incluye
  12 $ al mes (unos 190 minutos de macOS). En uno público, los runners estándar son gratis. Compilar
  en el PC con osxcross queda descartado: el contrato de Xcode prohíbe usar el SDK fuera de hardware
  de Apple.
- **Recomendación (sección 5):**
  - **N11 = opción B**: una personalidad XNU en el núcleo, fiel al ABI de XNU (cargador Mach-O,
    pila y `apple[]`, commpage, clases y acarreo, `%gs`, un juego pequeño de llamadas Mach), con
    un `dyld` y un `libSystem.B.dylib` mínimos escritos por Hélix. Licencia limpia, sin Mach IPC al
    principio y con la personalidad nativa que N14 necesita.
  - **Más tarde, la opción C**: el userland abierto de Apple, sin tocar, sobre esa misma
    personalidad.
  - **Darling, solo en el laboratorio**: segunda vara de medir, y trazas con `xtrace` en un
    contenedor. No como capa de Hélix.
  - **Primeros casos**: un `macos-check` propio en Rust, y uutils coreutils 0.12.0, que en macOS
    hace el papel de BusyBox. jq 1.8.2 (en C) va como segundo programa ajeno. Las referencias se
    sacan del runner `macos-15-intel`, en el mismo formato de línea que N4.

---

## 1. Lo que un programa de consola x86_64 de macOS pide al núcleo

### 1.1 Carga del Mach-O

**Verificado en `bsd/kern/mach_loader.c`:**

- **Ejecutables dinámicos** (`MH_EXECUTE` con `MH_DYLDLINK`): exigen dyld (`needs_dynlinker`).
  `LC_LOAD_DYLINKER` solo se acepta en el binario principal y una sola vez. Si hace falta dyld y no
  está, la carga falla.
- **En x86_64, PIE no es obligatorio.** `pie_required()` da `FALSE` para `CPU_TYPE_X86_64` y
  `TRUE` para `CPU_TYPE_ARM64`. Con `MH_PIE`, el binario principal se desliza por el ASLR. dyld se
  desliza siempre, con su propio desplazamiento («slide it by the independent DYLD ASLR offset
  regardless of the PIE-ness of the main binary»).
- **Los ejecutables estáticos solo están permitidos en x86_64**: `/* x86_64 static binaries
  allowed */`. En las demás arquitecturas se rechazan fuera de los núcleos de desarrollo.
- **`LC_MAIN` frente a `LC_UNIXTHREAD`.** Con `LC_MAIN`, el núcleo solo fija la pila: «kernel does
  *not* use entryoff from LC_MAIN. Dyld uses it», y marca `needs_dynlinker = TRUE`. El hilo
  arranca en la entrada de dyld (su `LC_UNIXTHREAD`). En un ejecutable estático, `LC_UNIXTHREAD`
  da directamente `rip` y, si quiere, la pila. Si un binario trae los dos, falla.
- **Página cero obligatoria.** En x86_64 de 64 bits se exige una página cero «dura» de al menos
  `0x1000` (`vm_map_has_hard_pagezero(map, 0x1000)`); si no, `LOAD_BADMACHO`. Los 4 GiB solo se
  exigen en arm64. Los binarios reales traen `__PAGEZERO` de `0x0` a `0x100000000`: lo vi en los
  tres.
- **La pila** va por defecto en `VM_USRSTACK64 = 0x00007FF7C0000000 - 1 MiB`
  (`osfmk/mach/i386/vm_param.h`), desplazada hacia abajo por el ASLR. Su tamaño es `MAXSSIZ`
  (64 MiB), salvo que `LC_MAIN.stacksize` diga otro.

**Lo que traen los binarios reales** (verificado con `machoinfo.py`):

| | jq 1.8.2 `jq-macos-amd64` | uutils coreutils 0.12.0 | ripgrep 15.2.0 |
|---|---|---|---|
| Lenguaje | C | Rust | Rust |
| `cputype` / subtipo | x86_64 / `ALL` (3) | x86_64 / `ALL` | x86_64 / `ALL` |
| Banderas | `PIE`, `TWOLEVEL`, `DYLDLINK` | igual | igual |
| Versión mínima | `LC_BUILD_VERSION` macOS 14.0 (SDK 14.5) | `LC_VERSION_MIN_MACOSX` 10.12 (SDK 26.5) | 10.12 (SDK 26.5) |
| Enlaces | **`LC_DYLD_CHAINED_FIXUPS`** y `LC_DYLD_EXPORTS_TRIE` | **`LC_DYLD_INFO_ONLY`** (códigos de operación, `dyld_stub_binder`) | `LC_DYLD_INFO_ONLY` |
| Entrada | `LC_MAIN` | `LC_MAIN` | `LC_MAIN` |
| Bibliotecas | libSystem | libSystem, libobjc, Foundation y libiconv (sin importar nada de las tres últimas) | libiconv (sin importar nada) y libSystem |
| Variables de hilo (TLV) | `__thread_vars` y `__thread_bss` → `__tlv_bootstrap` | `__thread_vars`, `__mod_init_func` | `__thread_vars` |
| Firma | **ninguna** | **ninguna** | **ninguna** |

Lo que se deduce de la tabla: **un dyld para Hélix tiene que entender los dos formatos de enlace**,
las cadenas de fixups (que el enlazador de Apple usa con versiones mínimas recientes; inferido de la
tabla) y los códigos de operación de `LC_DYLD_INFO_ONLY`. También TLV y los inicializadores
(`__mod_init_func`). Su especificación está en `include/mach-o/fixup-chains.h` y en `loader.h` de
dyld (APSL; son datos de formato).

**Binarios universales (inferido, no medido).** Muchas herramientas se publican como binario
universal (`FAT_MAGIC 0xcafebabe`) con una parte x86_64 y otra arm64. XNU elige la mejor parte. El
cargador de Hélix tiene que elegir la de `CPU_TYPE_X86_64`. Si hay una `x86_64h` (Haswell), solo
puede usarla si el CPU de la máquina emulada tiene AVX2, BMI y lo demás.

### 1.2 Pila inicial y `apple[]`

**Verificado en `bsd/kern/kern_exec.c`.** El comentario de `exec_copyout_strings` da la disposición.
Desde `sp`, hacia arriba:

```
sp -> argc
      argv[0] … argv[argc-1], 0
      envp[0] … envp[n], 0
      applev[0] (= exec_path) … applev[n], 0
      PATH AREA, STRING AREA, 16 bytes
```

Para un ejecutable dinámico, `exec_mach_imgact` añade algo más. Si `load_result.dynlinker` está
puesto, baja la pila un puntero (`thread_adjuserstack(thread, -new_ptr_size)`) y escribe ahí la
dirección del `mach_header` del ejecutable (`copyoutptr(load_result.mach_header, ap, …)`). Por eso,
al entrar en `__dyld_start`, en `[rsp]` está el `mach_header` y debajo `argc`. El `mldr` de Darling
hace lo mismo (`stack.c`: `__put_user(lr->mh, sp++)`, y después `argc`).

**Las cadenas `apple[]` que pone XNU** (`exec_add_apple_strings`, verificado):

| Clave | Formato | Quién la lee (verificado cuando se indica) |
|---|---|---|
| `executable_path=` | ruta | dyld y `_NSGetExecutablePath` |
| `pfz=` | `0x%llx`, la página de texto de la commpage | libplatform (inferido) |
| `stack_guard=` | 1 valor aleatorio | Libc: el canario `__stack_chk_guard` |
| `malloc_entropy=` | 2 valores | libmalloc (verificado: «System malloc needs some entropy») |
| `ptr_munge=` | 1 valor | libplatform y libpthread (`parse_ptr_munge_params`, verificado) |
| `main_stack=` | `0x%llx,0x%llx,0x%llx,0x%llx` | libpthread (`parse_main_stack_params`, verificado; sin ella, `sysctl kern.usrstack`) |
| `executable_file=`, `dyld_file=` | `0xfsid,0xobjid` | dyld (inferido) |
| `executable_cdhash=`, `executable_boothash=` | hexadecimal | firma y sesión (inferido) |
| `th_port=` | `0x%x`, el puerto del hilo principal | libpthread (`parse_main_thread_port`; sin ella, `mach_thread_self()`) |
| `MallocNanoZone=1`, `MallocExperiment=`, `HardenedRuntime=`, `dyld_flags=`, `subsystem_root_path=` | opcionales | libmalloc y dyld |

Darling solo pone `executable_path=`, su `kernfd` y `elf_calls=` (verificado en `stack.c`), y su
libSystem funciona. Así que las bibliotecas aguantan que falten casi todas. Aun así, Hélix debería
poner las de entropía y `main_stack`, que no cuestan nada.

### 1.3 El ABI de las llamadas al sistema

**Verificado en `osfmk/mach/i386/syscall_sw.h`, `libsyscall/custom/SYS.h` y
`bsd/dev/i386/systemcalls.c`:**

- **La instrucción y las clases.** Se entra con `syscall`. `eax = (clase << 24) | número`, con
  `SYSCALL_CLASS_SHIFT 24`. Las clases son: `1` Mach, `2` Unix/BSD, `3` dependiente de la máquina
  (MDEP), `4` diagnóstico y `5` Mach IPC. En la práctica: BSD es `0x2000000 + n`, Mach es
  `0x1000000 + n` y MDEP es `0x3000000 + n`.
  - En x86_64 el número de una trampa Mach va en **positivo**. Los stubs llevan `-26` y el macro lo
    niega: `SYSCALL_CONSTRUCT_MACH(-##trap_number)`. Así, `mach_reply_port` es `0x100001a`.
  - Con el bit de clase, ningún número de XNU choca con uno de Linux x86_64 (todos por debajo de
    `0x200`). Aun así, en Hélix la personalidad va por tarea, como en N4.
- **Los argumentos** van en `rdi, rsi, rdx, r10, r8, r9`. El stub hace `movq %rcx, %r10` y
  después `syscall`.
- **El retorno de BSD.**
  - En éxito: `rax`, y `rdx` para un segundo valor (`uu_rval[1]`, que usan `fork` y `pipe`), con el
    **acarreo borrado**.
  - En error: `rax = errno` **positivo** y **acarreo puesto** (`regs->isf.rflags |= EFL_CF`). El
    stub hace `jnb 2f`; si no salta, va a `cerror`.
  - `ERESTART` retrocede `rip` 2 bytes. Hélix ya hace eso en `receive`.
  - `EJUSTRETURN` no toca los registros.
  - La llamada 0 es indirecta: el número va en `rdi` y quedan 5 argumentos.
- **Las trampas Mach** devuelven un `kern_return_t` en `rax`, sin convenio de acarreo: el stub es
  `syscall; ret`.
- **Los `errno` son los de BSD, no los de Linux.** Por ejemplo, `EAGAIN` es 35 y no 11. También
  cambian las señales (`SIGUSR1` es 30) y las banderas (`O_CREAT` es `0x200`). Es conocido; los
  valores están en las cabeceras de xnu.

**Números citados** (verificado en `bsd/kern/syscalls.master`): `exit` 1, `fork` 2, `read` 3,
`write` 4, `open` 5, `close` 6, `wait4` 7, `getpid` 20, `getppid` 39, `pipe` 42, `sigaction` 46,
`sigprocmask` 48, `ioctl` 54, `execve` 59, `munmap` 73, `mprotect` 74, `gettimeofday` 116, `csops`
169, `kdebug_trace64` 179, `sigreturn` 184, `mmap` 197, `sysctl` 202, `posix_spawn` 244,
`sysctlbyname` 274, `shared_region_check_np` 294, `psynch_mutexwait` 301, `psynch_mutexdrop` 302,
`psynch_cvwait` 305, `issetugid` 327, `__pthread_kill` 328, `__pthread_sigmask` 329,
`__disable_threadsignal` 331, `__semwait_signal` 334 (el `nanosleep` del Libc de Apple va por aquí;
verificado en `gen/nanosleep.c`), `proc_info` 336, `stat64` 338, `fstat64` 339, `lstat64` 340,
`getdirentries64` 344, `bsdthread_create` 360, `bsdthread_terminate` 361, `kqueue` 362, `kevent`
363, `bsdthread_register` 366, `workq_open` 367, `workq_kernreturn` 368, `thread_selfid` 372,
`kevent_qos` 374, `__mac_syscall` 381, `read_nocancel` 396, `write_nocancel` 397,
`close_nocancel` 399, `getattrlistbulk` 461, `openat` 463, `fstatat64` 470, `csrctl` 483,
`getentropy` 500, `ulock_wait` 515, `ulock_wake` 516, `terminate_with_payload` 520,
`abort_with_payload` 521, `ulock_wait2` 544, `map_with_linking_np` 550.

**Trampas Mach** (verificado en `osfmk/kern/syscall_sw.c`):

- Memoria: `_kernelrpc_mach_vm_allocate_trap` 10, `…_deallocate_trap` 12, `…_protect_trap` 14 y
  `…_map_trap` 15.
- Puertos: `_kernelrpc_mach_port_allocate_trap` 16, `…_deallocate_trap` 18, `…_mod_refs_trap` 19,
  `…_insert_right_trap` 21, `…_construct_trap` 24 y `…_destruct_trap` 25.
- Puertos propios: `mach_reply_port` 26, `thread_self_trap` 27, `task_self_trap` 28 y
  `host_self_trap` 29.
- Mensajes: `mach_msg_trap` 31, `mach_msg_overwrite_trap` 32 y `mach_msg2_trap` 47.
- Semáforos: del 33 al 39.
- Tiempo: `mach_timebase_info_trap` 89, `mach_wait_until_trap` 90 y `mk_timer_*` del 91 al 95.

**MDEP de 64 bits** (verificado en `osfmk/i386/machdep_call.c`):

- `[3] thread_fast_set_cthread_self64` (un argumento) y `[5]`/`[6] i386_set_ldt64` e
  `i386_get_ldt64`. El resto, `kern_invalid`, salvo `hv_*` con el hipervisor.
- `libsyscall/custom/custom.s` lo confirma para x86_64:
  `__thread_set_tsd_base: movl $0,%esi; movl $SYSCALL_CONSTRUCT_MDEP(3),%eax; syscall`. Es decir,
  **`0x3000003` con la base del TSD en `rdi`**.

**Hilos y señales** (verificado):

- **`bsdthread_create`** (`libpthread/kern/kern_support.c`) arranca el hilo con:
  - `rip` = el `thread_start` registrado;
  - `rdi` = el `pthread_t`, `rsi` = el puerto del hilo, `rdx` = la función, `rcx` = su argumento;
  - `r8` = la pila, `r9` = las banderas, y `rsp` = la pila.
- **`bsdthread_register`** debe devolver una máscara de características. libpthread exige
  `PTHREAD_FEATURE_FINEPRIO | BSDTHREADCTL | SETSELF | QOS_MAINTENANCE | QOS_DEFAULT`; si falta
  alguna: «Missing required kernel support».
- **Las señales** (`bsd/dev/i386/unix_signal.c`, `sendsig`) se entregan llamando al trampolín de
  espacio de usuario que el programa pasó en `sigaction`, con:
  - `rdi` = el manejador, `rsi` = `infostyle`, `rdx` = la señal;
  - `rcx` = `siginfo`, `r8` = `ucontext` y `r9` = un `token`.
  
  Se vuelve con `sigreturn` (184). No hay `SA_RESTORER` como en Linux.

### 1.4 La commpage

**Verificado en `osfmk/i386/cpu_capabilities.h`.** Está en `_COMM_PAGE64_BASE_ADDRESS =
0x00007fffffe00000`: una página de datos y, en `+0x1000`, una de texto. En la de texto está la zona
sin expulsión (PFZ), con `OSAtomicFifoEnqueue` y `OSAtomicFifoDequeue`. Campos de la página de
datos:

| Desplazamiento | Campo |
|---|---|
| `+0x000` | firma `"commpage 64-bit"` (16 bytes) |
| `+0x010` | `CPU_CAPABILITIES64` |
| `+0x01E` | `VERSION`, que vale 14 (`_COMM_PAGE_THIS_VERSION`) |
| `+0x020` | `CPU_CAPABILITIES` (32 bits) |
| `+0x022` | `NCPUS` |
| `+0x026` | `CACHE_LINESIZE` |
| `+0x02c` | `MEMORY_PRESSURE` |
| `+0x034` / `+0x035` / `+0x036` | `ACTIVE_CPUS` / `PHYSICAL_CPUS` / `LOGICAL_CPUS` |
| `+0x038` | `MEMORY_SIZE` |
| `+0x040` | `CPUFAMILY` |
| `+0x044` | `KDEBUG_ENABLE` |
| `+0x04D` / `+0x04E` | `KERNEL_PAGE_SHIFT` / `USER_PAGE_SHIFT_64` |
| `+0x050`… | datos de `nanotime`: `NT_TSC_BASE`, `NT_SCALE` (`+0x58`), `NT_SHIFT` (`+0x5c`), `NT_NS_BASE` (`+0x60`), `NT_GENERATION` (`+0x68`) |
| `+0x06c`… | `GTOD_GENERATION`, `GTOD_NS_BASE` y `GTOD_SEC_BASE` (`gettimeofday`) |
| `+0x080` / `+0x0C0` / `+0x0C8` / `+0x0D0` | `APPROX_TIME`, `CONT_TIMEBASE`, `BOOTTIME_USEC` y `NEWTIMEOFDAY_DATA` |
| `+0x100` | `DYLD_FLAGS` |

Quién la lee (verificado):

- **`mach_init_doit`** (`libsyscall/mach/mach_init.c`): `VERSION`, `KERNEL_PAGE_SHIFT` y
  `USER_PAGE_SHIFT_64` (con versión 14 o más), y llama a `_init_cpu_capabilities()`.
- **`mach_absolute_time`** en x86_64 (`libsyscall/wrappers/mach_absolute_time.s`) lee `rdtsc` y
  aplica `((tsc - NT_TSC_BASE) << NT_SHIFT) * NT_SCALE >> 32 + NT_NS_BASE`. **Si `NT_GENERATION`
  vale 0, se queda en bucle para siempre** («if 0, data is being changed... loop until stable»).
  Con el userland de Apple, Hélix tiene que rellenar bien esos datos y dejar que el usuario lea
  `rdtsc` (CR4.TSD a 0).
- **Las capacidades** tienen que salir de CPUID, la del CPU de verdad (inferido). libplatform elige
  con ellas qué versión de `memcpy` y compañía usa: si se anuncian AVX2 o AVX-512 que el CPU emulado
  no tiene, saltará un `#UD`.
- **Darling** rellena la firma, la versión, las CPU, las capacidades (por CPUID), la memoria y las
  potencias de la página, **pero no los datos de tiempo** (verificado en `mldr/commpage.c`). Su
  `libsystem_kernel` no lee el tiempo de la commpage (inferido).

### 1.5 El TSD por `%gs`

Verificado en `libsyscall/os/tsd.h`. En x86_64 cada hueco del TSD se lee como
`mov %gs:(slot*8)`, empezando por el propio `pthread_t` y siguiendo con `errno`, el puerto del hilo,
`ptr_munge` y los demás. La base se fija con MDEP 3 (arriba). Hélix ya guarda una base de GS por
hilo desde N9 (`sched::set_gs_base`, para Wine). La llamada `0x3000003` puede ir a ese mismo campo.

### 1.6 Qué llama de verdad el arranque de un programa

Esto viene de leer el código; **no lo he trazado en un Mac**. `libSystem_initializer`
(`Libsystem/init.c`, verificado) inicializa, por este orden:

1. `__libkernel_init`
2. `__libplatform_init`
3. `__pthread_init`
4. `_libc_initializer`
5. `_sanitizers_init`
6. `__malloc_init(apple)`
7. `_dyld_initializer`
8. `__pthread_late_init`
9. `libdispatch_init`
10. `_libxpc_initializer`
11. `_libtrace_init`
12. `_libsecinit_initializer`
13. `_container_init(apple)`
14. `__libdarwin_init`
15. `__malloc_late_init`

Lo que hace cada pieza, con el userland de Apple:

- **`mach_init`** (libsyscall, verificado): `task_self_trap` (28) y `mach_reply_port` (26), lee la
  commpage y fija el TSD (`_pthread_set_self(0)`).
- **`__pthread_init`** (verificado):
  - `mach_host_self()` (29) y **`host_info(HOST_PRIORITY_INFO)`**, una rutina MIG del subsistema
    `mach_host`, que empieza en 200. Va por `mach_msg` al puerto del host. **Si falla,
    `PTHREAD_INTERNAL_CRASH(kr, "host_info() failed")`**.
  - `mach_port_deallocate` (trampa 18).
  - Si no está `main_stack=`, `sysctl` de `KERN_USRSTACK`.
  - Si no está `th_port=`, `mach_thread_self()` (27).
  - `thread_selfid` (372), `__thread_set_tsd_base` (MDEP 3) y `__bsdthread_register` (366), con
    las características de arriba.
  - `workq_open` (367), solo si libdispatch registró una función de trabajadores.
- **`__malloc_init`** (libmalloc, verificado en `src/vm.c`): pide la memoria con `mach_vm_map`,
  `mach_vm_allocate` y `mach_vm_deallocate`. Son las trampas Mach 15, 10 y 12, no `mmap`.
- **dyld** (verificado en `DyldDelegates.cpp` y `DyldProcessConfig.cpp`, por las llamadas que
  aparecen):
  - Ficheros: `open`, `close`, `pread`, `stat` y `fstat`, y `fcntl` con `F_GETPATH` y
    `F_ADDFILESIGS_RETURN`.
  - Memoria: `mmap`, `munmap` y `mprotect`.
  - `__shared_region_check_np`.
  - `sysctlbyname`, con `kern.dyld_flags` y `security.mac.lockdown_mode_state`.
  - `getattrlist`, `getattrlistbulk`, `getfsstat`, `fsgetpath` y `realpath`.
  - `amfi_check_dyld_policy_self` (va por `__mac_syscall` «AMFI»; inferido) y `csr_check`
    (`csrctl`).
  - `task_info` y `host_info` (MIG), `getpid`, `abort_with_payload` y `kdebug_trace`.
- **libxpc, libtrace, libsecinit y containermanager** son cerrados. Lo que hacen al arrancar no se
  puede leer. Darling los sustituye por los suyos.

Lo que se deduce. **Con el libSystem de Apple, el mínimo de Mach no es cero**: hacen falta
`mach_msg` y un servidor MIG para al menos `host_info` y `task_info`, en los puertos de objetos del
núcleo (host, tarea e hilo). **Con un libSystem propio, el mínimo sí puede ser cero**: ninguno de
los tres programas medidos importa funciones `mach_*`.

### 1.7 El contrato que de verdad hay que clavar

Apple no garantiza el ABI de las llamadas al sistema; garantiza el de las bibliotecas dinámicas.
QA1118: «A statically linked binary assumes binary compatibility at the kernel system call
interface, and we do not make any guarantees on that front». Por eso Go dejó de hacer llamadas
directas en 1.11. Para un programa sin modificar, **el contrato es la interfaz binaria de libSystem**:

- **Los nombres**, con sus sufijos: `$INODE64`, `$NOCANCEL`, `$DARWIN_EXTSN`, `$1050`.
- **La disposición de las estructuras**: `struct stat` en su variante INODE64, `dirent` y `tm`. Y
  las estáticas que el propio programa trae inicializadas: `PTHREAD_MUTEX_INITIALIZER` lleva una
  firma que libpthread reconoce.
- **Los datos exportados**: `___stdinp`, `___stdoutp`, `___stderrp`, `___stack_chk_guard`,
  `_environ` y `__DefaultRuneLocale`. jq importa este último: las macros de `ctype` leen su tabla
  directamente, así que su disposición tiene que ser la de `_RuneLocale`.
- **Los valores**: los `errno` de BSD y los textos de `strerror`. El `io::Error` de Rust imprime el
  texto de `strerror_r`, del estilo «No such file or directory (os error 2)».

Si Hélix escribe su libSystem, los números de llamada son cosa suya, porque controla los dos lados.
Usar los de XNU vale la pena por otra razón: que más adelante funcione sin tocar el userland abierto
de Apple (sección 5, opción C), y los raros programas que hacen llamadas directas.

---

## 2. El problema del userland

### 2.1 libSystem, la caché compartida y lo que es abierto

`libSystem.B.dylib` es un paraguas que reexporta unas cuarenta bibliotecas de `/usr/lib/system/`.
Desde macOS 11 no están en el disco, sino dentro de la caché compartida de dyld (es conocido). El
contrato de macOS no permite sacarlas a hardware que no sea de Apple, y el de Xcode prohíbe
expresamente ejecutar el software de Apple fuera de él (§2.7, citado en 3.2). **Hélix no puede usar
ningún binario del sistema de Apple.** Tiene que traer el suyo.

Qué hay en `apple-oss-distributions` (verificado contra la lista de los 509 repositorios de la
organización):

- **Abierto**: xnu (con libsyscall dentro), dyld (con libdyld), Libc, Libsystem, libpthread,
  libmalloc, libplatform, libdispatch, libclosure, Libinfo, Libm, libunwind, CommonCrypto,
  copyfile, removefile, Libnotify, syslog, launchd (el antiguo), cctools, ld64, Csu, libiconv y
  keymgr.
- **No está**: **libxpc, libtrace, libsecinit, containermanager y corecrypto**. A los cuatro
  primeros los llama `libSystem_initializer`. corecrypto está detrás de CommonCrypto y, por tanto,
  de `CCRandomGenerateBytes`, que importan uutils y ripgrep.

### 2.2 Darling, hoy

Verificado en su repositorio, su documentación y sus versiones:

- **Licencia**: «The code of Darling is licensed under GNU GPL 3.0». Tiene 149 submódulos con sus
  propias licencias:
  - el código de Apple (darling-xnu, darling-dyld, darling-libsystem), APSL;
  - darling-corecrypto, una reimplementación «under GPL-3»;
  - darling-foundation, LGPL-2.1 (viene de Apportable);
  - darling-libtrace, BSD-2;
  - darling-libxpc, un fork del libxpc de NextBSD.
- **Arquitectura actual**:
  - **`mldr`**, un ELF de Linux, carga el Mach-O y dyld, monta la commpage y la pila, y salta a
    dyld.
  - **dyld** está enlazado estáticamente con «a subset of libSystem».
  - **`libsystem_kernel`** está modificado. El macro de llamada de libsyscall se sustituye para
    que vaya a las tablas de emulación (BSD, Mach y MDEP), y esas tablas llaman a Linux dentro del
    propio proceso (por ejemplo, `sys_write_nocancel` hace `LINUX_SYSCALL3(__NR_write, …)` y
    traduce el errno). La emulación está en `darling-xnu/darling/src/libsystem_kernel/emulation`,
    unos 294 ficheros.
  - **Lo de Mach** lo atiende **`darlingserver`**, por RPC.
  - Consecuencia que dice su documentación: **no corren programas que hagan llamadas directas**
    («Inability to run software making direct system calls»).
- **`darlingserver`** sustituyó al módulo de núcleo en `v0.1.20220704`, por estabilidad y para poder
  depurarlo. Es «userspace kernel server», como `wineserver`, y usa «microthreads» cooperativos. En
  vez de reimplementar Mach, **lleva dentro el código de XNU recortado** («duct-tape the necessary
  XNU code»; `duct-tape/xnu/{osfmk,bsd,…}`). Y lo enlaza con su C++ GPLv3 (verificado: cabeceras
  GPLv3 en `src/*.cpp`, y `APPLE_LICENSE` junto al código de XNU).
- **Lo que pide a Linux** (verificado en el código de `darlingserver` y `mldr`):
  - `unshare(CLONE_NEWNS)` y montajes: `overlay` sobre el prefijo, `tmpfs` en `/dev/shm`, `proc`, y
    `MS_REC | MS_SLAVE`.
  - `clone(CLONE_NEWPID)`, para arrancar `launchd` como PID 1 del contenedor.
  - `pidfd_open`, o en su lugar una «tubería de vida», que se añadió para WSL1.
  - `process_vm_readv` y `process_vm_writev`, para leer y escribir la memoria de los clientes.
  - `ptrace(PTRACE_ATTACH/GETREGS)`, como alternativa si no hay `NSpid`.
  - De `/proc`: `/proc/<pid>/maps`, `status`, `statm`, `task/` y `task/<tid>/stat`, además de
    `/proc/self/fd/`, `/proc/sys/fs/nr_open` y `/proc/sys/kernel/core_pattern`.
  - `epoll`, `eventfd`, `signalfd`, `timerfd` y `memfd_create`.
  - Sockets: `AF_UNIX` `SOCK_DGRAM` con `SCM_RIGHTS`, `SCM_CREDENTIALS` y `SO_PASSCRED`, y
    `SOCK_SEQPACKET`.
  - `prctl(PR_SET_DUMPABLE)`.
  - Desde cada proceso de macOS, la capa de emulación hace unas **170 llamadas distintas de Linux**
    (contadas por `LINUX_SYSCALL*(__NR_…)`). Entre ellas, `epoll_*`, `eventfd2`, `signalfd4`,
    `timerfd_*`, `inotify_*`, `fanotify_*`, los atributos extendidos, `name_to_handle_at` y
    `open_by_handle_at`, `personality`, `ptrace` y los semáforos SysV.
  - La documentación pide Linux 5.0 o más. Compilarlo necesita Clang 11 o más y hasta 16 GB de
    disco; instalado ocupa hasta 1 GB. No necesita Mac, ni Xcode, ni el SDK de Apple.
- **Un precedente que importa**: Darling se adaptó a WSL1 (issue #1206 y PR #1207, #1209 y
  darlingserver#4), es decir, a una capa que traduce Linux, como la de Hélix. Le tocó rodear la
  falta de `pidfd_open`, de `MAP_FIXED_NOREPLACE` y de `NSpid`, y fallos de `sendmsg` y de
  `SO_ACCEPTCONN`. Se puede hacer, pero el issue sigue abierto.
- **Alcance en consola**: su guía cita un shell con `echo`, `uname`, `sw_vers`, `ls`, `nm`, `otool`,
  `ps`, `launchctl` y `man`, además de `curl`, Clang y Swift (con el SDK instalado), Homebrew «albeit
  with issues with certain formulas», y Python, Ruby y Perl. Las interfaces gráficas, en
  desarrollo. **Solo x86_64** (inferido: todo su `mldr` y su emulación son x86_64 e i386).

### 2.3 ¿Se puede hacer un Mach-O estático?

**Para el núcleo, sí**: en x86_64, XNU acepta `MH_EXECUTE` sin `MH_DYLDLINK`, con `LC_UNIXTHREAD`
(verificado). **Apple no lo soporta** (QA1118) y no trae libc estática: «if you build `crt0.o`
yourself from Darwin's `Csu` module… we won't support such an endeavor».

Sirve como primera prueba de humo, propia, de Hélix, igual que N4 empezó por ELF estáticos antes de
los dinámicos de N6. Puede ser un Mach-O de pocos bytes, generado por una herramienta del
repositorio o enlazado con `ld64.lld -static` (esto último no lo he comprobado), que haga `write`
(`0x2000004`) y `exit` (`0x2000001`). **Los programas ajenos, en la práctica, son todos dinámicos**:
para cumplir N11 hace falta dyld y libSystem.

### 2.4 Un libSystem propio mínimo frente al userland de Darling

**Lo medido** (importaciones `N_UNDF|N_EXT` de la tabla de símbolos, agrupadas por ordinal de
biblioteca):

| Binario | Símbolos de libSystem | De otras bibliotecas |
|---|---|---|
| jq 1.8.2 | 136 | — |
| uutils coreutils 0.12.0 | 237 | 0 (enlaza Foundation, libobjc y libiconv sin importar nada) |
| ripgrep 15.2.0 | 132 | 0 (enlaza libiconv sin importar nada) |
| **Los tres juntos** | **346 distintos** | — |

Qué hay en esos 346:

- POSIX de ficheros, procesos (`posix_spawnp`, `fork`, `execvp` y `waitpid`), señales,
  `pthread_*`, `malloc`, `stdio` y `printf`, y `libm` (jq: `sin`, `pow`, `lgamma_r`, `j0`…).
- Las propias de Apple:
  - `___error`, `__tlv_bootstrap` y `__tlv_atexit`;
  - `__NSGetArgc`, `__NSGetArgv`, `__NSGetEnviron` y `__NSGetExecutablePath`;
  - `__dyld_image_count`, `__dyld_get_image_header` y su familia (para las trazas de Rust);
  - `_dlsym` (el `weak!` de Rust);
  - `_dispatch_semaphore_create`, `_dispatch_semaphore_wait` y `_dispatch_semaphore_signal` (el
    aparcado de hilos de Rust en Apple);
  - `_CCRandomGenerateBytes` y `_getentropy`;
  - `_kqueue` y `_kevent` (uutils);
  - `__DefaultRuneLocale`, `____chkstk_darwin`, `___stack_chk_guard`, `_memset_pattern16`,
    `_copyfile_state_*` y `__vprocmgr_detach_from_console`.

**Un libSystem propio mínimo** (opción B, sección 5):

- Un `libSystem.B.dylib` con ese nombre de instalación y versión de compatibilidad 1.0.0, que
  exporte directamente los símbolos. Con un espacio de nombres de dos niveles, dyld los resuelve en
  la biblioteca del ordinal; no hace falta reexportar subbibliotecas.
- Bibliotecas vacías con el nombre y la versión que piden: Foundation
  (`/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation`, compatibilidad
  300.0.0), `/usr/lib/libobjc.A.dylib` (1.0.0) y `/usr/lib/libiconv.2.dylib` (7.0.0). Los
  programas no importan nada de ellas; dyld solo exige que existan (inferido).
- Un `dyld` propio para `/usr/lib/dyld`. Tiene que:
  - aplicar los dos formatos de enlace;
  - resolver `dyld_stub_binder`, o enlazar todo al cargar;
  - preparar TLV (sustituir el `thunk` de cada `__thread_vars` por un `tlv_get_addr` propio sobre el
    TSD);
  - correr `__mod_init_func` e `__init_offsets`;
  - llamar a `main(argc, argv, envp, apple)` desde `LC_MAIN` y después a `exit`.
- **Lo que no se ve en el tamaño** es la fidelidad de lo que el programa imprime:
  - los textos de `strerror` (con los propios de Apple, del 106 en adelante);
  - el redondeo de `printf`; jq imprime sus números con su propio `dtoa` (`jv_dtoa`, de David Gay;
    verificado en su `COPYING`), lo que reduce el riesgo;
  - las tablas de `ctype`;
  - y los últimos bits de `libm` si un caso imprime funciones trascendentes con muchos decimales.
  
  Se puede tomar como especificación el Libc de Apple (APSL), y en buena parte el de FreeBSD, del
  que deriva, y comprobar contra el runner.

**El userland de Darling** (opciones A y C):

- Tiene la fidelidad del código de Apple: su `libsystem_c` es el Libc de Apple.
- Trae lo cerrado ya resuelto: libxpc, libtrace, corecrypto y Foundation.
- Su `libsystem_kernel` habla Linux, más el protocolo privado de `darlingserver`.

### 2.5 Otros precedentes, por contexto

- **maloader** (shinh, hacia 2012) cargaba Mach-O en Linux desde el espacio de usuario. Para las
  herramientas de Xcode 4–5 necesitaba las bibliotecas reales de un Mac. Abandonado.
- **ravynOS** tiene en su hoja de ruta «write a Mach-O image activator for the kernel», todavía
  pendiente, y Mach IPC como módulo de FreeBSD. En la práctica, sus programas siguen siendo ELF.

Ninguno resuelve el problema de Hélix mejor que Darling.

---

## 3. Programas de prueba y salidas de referencia, sin Mac

### 3.1 GitHub Actions

Verificado en el changelog de GitHub, en `actions/runner-images` y en la documentación de
facturación:

- **macOS 13 (Intel) se retiró el 2025-12-04.** GitHub creó la etiqueta `macos-15-intel` «to support
  standard runner users», y dice: «will no longer support this architecture on macOS after the
  macOS 15 runner image is retired in **Fall 2027**». Otras fuentes de terceros hablan de agosto de
  2027; no lo he visto en una fuente oficial.
- **Desde el 2026-02-26** está `macos-26-intel`: «Standard macOS runner for x64». Hoy el README da
  estas imágenes Intel:
  - macOS 26 (x64): `macos-26-intel`, `macos-26-large` y `macos-latest-large`;
  - macOS 15 (x64): `macos-15-intel` y `macos-15-large`;
  - macOS 14 (x64, obsoleta): `macos-14-large`.
  
  Las imágenes de macOS 26 traen Rust 1.98 y 1.99.
- **Coste**:
  - «Standard GitHub-hosted runners in public repositories» son gratis.
  - En un repositorio privado, macOS cuesta **0,062 $ por minuto** (macOS 3-core o 4-core, «M1 or
    Intel»). El plan Free incluye **12 $ al mes** y Pro, 18 $. Echando la cuenta, unos 190 y 290
    minutos de macOS.
  - Una pasada de referencia (compilar `macos-check`, bajar los programas, ejecutar los casos)
    debería ir en pocos minutos, unos céntimos de dólar (estimado, no medido).
  - Otra posibilidad es un repositorio público pequeño con solo `macos-check`, los casos y el flujo
    de trabajo: gratis. Si eso es aceptable lo decide Marcos (Hélix es privado).
- **Rust**: `x86_64-apple-darwin` bajó a Tier 2 con herramientas en Rust 1.90, porque Apple dejó
  x86_64 y porque GitHub deja de dar runners x86_64 gratis. Se sigue distribuyendo («Nothing changes
  right away»), pero sin pruebas automáticas garantizadas.
- **El calendario de x86_64**: macOS 26 (Tahoe) es el último para Mac Intel. Rosetta 2 completo
  llega hasta macOS 27; después queda un subconjunto (Apple, recogido por la prensa). **Las
  referencias hay que grabarlas ya y dejarlas fijas en el repositorio**, como
  `kernel/windows10.txt`.

### 3.2 Compilar en el PC (osxcross): no

**El contrato de Xcode y de los SDK de Apple** (`apple.com/legal/sla/docs/xcode.pdf`, EA2002;
verificado en el texto) dice:

- Cabecera: «USE OF APPLE SOFTWARE … IS AUTHORIZED ONLY FOR EXECUTION ON AN APPLE-BRANDED PRODUCT
  RUNNING MACOS».
- §2.1.A: «Install … on Apple-branded computers that are owned or controlled by You»; «(ii) You may
  use the macOS SDKs to test and develop application and other software».
- §2.5: «You are expressly prohibited from separately using the Apple SDKs or attempting to run any
  part of the Apple Software on non-Apple-branded hardware».
- §2.7: «You agree not to install, use or run the Apple Software … on any non-Apple-branded computer
  or device, or to enable others to do so».

osxcross necesita que el usuario saque el SDK de Xcode. **En el PC con Windows de Marcos, eso
incumple §2.5 y §2.7.** En cambio, compilar en un runner de GitHub sí cabe: es hardware de Apple
controlado por el usuario para ese trabajo (inferido; GitHub ofrece Xcode en esas imágenes).

**Lo que la licencia no parece prohibir** (inferido; que lo revise alguien que sepa de derecho, como
pide `docs/nucleo.md`):

- **Ejecutar en Hélix un programa nuestro compilado en el runner.** §2.1.A(ii) deja usar el SDK de
  macOS para «application and other software» sin decir dónde corre ese software. Lo que se limita
  es dónde corre el software de Apple.
- **Construir Mach-O sin el SDK de Apple.** `ld64.lld` y el `cctools-port` que usa Darling son
  abiertos. Así se construye Darling.

### 3.3 Programas que no son nuestros

Bajados de las versiones oficiales de sus autores; SHA-256 calculados aquí:

| Programa | Licencia | Fichero y SHA-256 | Por qué |
|---|---|---|---|
| **uutils coreutils 0.12.0** (2026-09-17) | MIT | `coreutils-0.12.0-x86_64-apple-darwin.tar.gz` `a845b274f91c23b779f097e15045f4bf7cbcf99d6e62e6878d9db816e6887586`; binario `coreutils` `c4b7f3039a584676db06932c536382c7104ba207d69ddf75c170bf524960e8fe` | **El BusyBox de macOS**: multillamada (`coreutils echo …`), con los casos de N4 casi tal cual. Es Rust: formatea él mismo, lo que reduce el riesgo de fidelidad |
| **jq 1.8.2** (2026-06-20) | MIT (más dtoa de Lucent/David Gay y decNumber con licencia ICU) | `jq-macos-amd64` `e94b266e3c26690550006abe63152b782280f4e14374accdf04cbde844f00bc0` | **Un programa en C** que solo enlaza libSystem: prueba el Libc (stdio, locale, `__DefaultRuneLocale`), con cadenas de fixups y TLV |
| ripgrep 15.2.0 (2026-07-15) | Unlicense o MIT | `ripgrep-15.2.0-x86_64-apple-darwin.tar.gz` `af7825fcc69a2afc7a7aea55fc9af90e26421d8f20fe59df32e233c0b8a231c1`; binario `rg` `0c9a0066db0d26b640777db88045b0ccdd58509a746700e43e1c4ff8707a5ed0` | Opcional: hilos, recorrido de carpetas y `mmap` |

También publican binarios x86_64: uutils findutils 0.10.0 y hyperfine 2.0.0. Homebrew tiene
«bottles» x86_64, pero dependen del prefijo `/usr/local` y de otras «bottles».

### 3.4 Cómo mirar el sistema de verdad (el paso previo de N10, para macOS)

- **En el runner, legal**, porque es hardware de Apple:
  - `otool -l`, `dyld_info -fixups -imports` y `nm -u` sobre los binarios;
  - `DYLD_PRINT_LIBRARIES=1`, para ver qué carga dyld;
  - `csrutil status`.
- **Trazar llamadas con `dtruss` o `dtrace` necesita el SIP desactivado.** No he encontrado una
  fuente actual que diga cómo está en los runners. Un informe de 2020 dice que estaba activo. **Hay
  que comprobarlo**: es un paso del flujo de trabajo.
- **Si no se puede trazar**, quedan dos caminos:
  - una biblioteca interpuesta propia (`DYLD_INSERT_LIBRARIES`), que funciona con binarios sin
    «hardened runtime», como estos;
  - Darling en un contenedor del PC (privilegiado, por el overlay y los espacios de nombres; está
    sin comprobar en Docker Desktop con WSL2), con su `xtrace`, que imprime las llamadas BSD y Mach
    que hace el userland de Apple.

---

## 4. Los muros y los riesgos, en concreto

1. **Licencias.**
   - **APSL 2.0** es libre, pero según la FSF «incompatible with the GNU GPL». Obliga, fichero a
     fichero, a publicar con APSL el código modificado que se «despliega fuera» (§2.2(c)), y permite
     «Larger Works» con otro código (§4).
   - **Hélix**, con licencia aún sin decidir (GPLv3 o MPL 2.0, según el whitepaper):
     - en el núcleo, nada de fuera (N1.6, sin cambios);
     - leer XNU como especificación (números, disposiciones, desplazamientos de la commpage) es usar
       datos de interfaz, no copiar código;
     - bibliotecas APSL como ficheros aparte en la imagen serían agregación, como Wine en N10
       (inferido).
   - **Darling**: GPLv3. `darlingserver` junta GPLv3 y XNU (APSL) en un binario; distribuirlo con
     Hélix hereda esa duda. darling-corecrypto es GPL-3. Foundation, LGPL-2.1.
   - **Apple**: nada de su SDK fuera de su hardware (§2.5 y §2.7), ni de sus bibliotecas del sistema.
2. **x86_64 se acaba.**
   - macOS 26 es el último en Intel. GitHub quita los runners Intel en otoño de 2027. Rust ya está
     en Tier 2.
   - Cada vez saldrán más herramientas solo para arm64, aunque los binarios universales aún traen
     la parte x86_64.
   - El núcleo de Hélix es x86_64: un Mach-O arm64 pediría emular la CPU, fuera de alcance.
   - Mitigación: grabar las referencias ya, aceptar binarios universales, y fijar los programas con
     su SHA-256.
3. **La caché compartida.**
   - No hay nada que copiar, y no se puede.
   - El dyld de Hélix, o el de Apple compilado desde el código, tiene que funcionar sin caché: que
     `shared_region_check_np` falle y que las bibliotecas se carguen desde el disco.
   - Darling demuestra que dyld puede ir así (con su dyld modificado). Con el dyld de Apple sin
     tocar, no lo he comprobado.
4. **La firma de código.**
   - En Intel, macOS ejecuta código sin firmar. En arm64 exige al menos una firma ad hoc, desde la
     beta 6 de macOS 11.
   - Los tres binarios x86_64 medidos **no están firmados**.
   - En Hélix, la firma no importa. Si un binario la trae, dyld solo llama a
     `fcntl(F_ADDFILESIGS_RETURN)`, y basta con contestar que sí.
   - Idea opcional: comprobar los hashes del CodeDirectory como señal más para el sistema inmune.
5. **Las piezas cerradas de libSystem** (libxpc, libtrace, libsecinit, containermanager,
   corecrypto). Con el userland de Apple hay que sustituirlas o reimplementarlas (Darling ya lo
   hizo). Con uno propio, no aparecen.
6. **Mach IPC.**
   - Con el userland de Apple es obligatorio desde el arranque: `host_info` por MIG en libpthread,
     o aborta.
   - Los puertos de Mach encajan con las capacidades de N3: nombres por tarea en una tabla, con
     derechos de envío y de recepción.
   - Pero tienen semántica de sobra: derechos de un solo envío, nombres muertos, notificaciones,
     conjuntos de puertos, memoria fuera de línea, «vouchers» y puertos de respuesta especiales.
     Es trabajo de verdad, no un muro.
7. **Fidelidad**:
   - los `errno`, las señales y las banderas de BSD;
   - las estructuras `$INODE64`;
   - `__DefaultRuneLocale`;
   - las firmas de los inicializadores estáticos de `pthread`;
   - los textos de `strerror`;
   - el redondeo de `printf`;
   - y los últimos bits de `libm`, si un caso imprime trascendentes con todos los decimales (el
     `linux-check` de N4 imprime un seno y una exponencial; en macOS conviene pensarlo).
8. **La commpage tiene que ser verdad.** Con el userland de Apple, el tiempo de la commpage tiene
   que estar bien relleno, o `mach_absolute_time` se queda en bucle. Y las capacidades tienen que
   ser las del CPU de verdad.
9. **Las referencias se toman en máquinas virtuales de GitHub** (macOS 15 o 26, Intel), y no se
   sabe si se puede trazar. Lo que dependa de la versión del sistema (`uname`, `sw_vers`) mejor
   dejarlo fuera de los casos.
10. **Darling sobre Hélix pide a la personalidad Linux** espacios de nombres, overlayfs, mucho
    `/proc`, `process_vm_*` y la familia `epoll`, `eventfd`, `signalfd` y `timerfd`. Y depende de un
    protocolo privado, el de `darlingserver`, que cambia entre versiones.

Ninguno de estos muros cierra el camino. Los únicos de verdad son legales: el SDK y las bibliotecas
de Apple no se pueden usar fuera de su hardware. Y los dos se rodean como Wine rodea los DLL de
Microsoft: con bibliotecas propias o abiertas, y referencias medidas en el sistema de verdad.

---

## 5. Camino propuesto para N11

### 5.1 Tres opciones

| | **A. Darling sin tocar, sobre la personalidad Linux** (el patrón de N10) | **B. Personalidad XNU en el núcleo, con un userland propio mínimo** | **C. Personalidad XNU en el núcleo, con el userland abierto de Apple** |
|---|---|---|---|
| Quién carga el Mach-O | `mldr`, un ELF de Linux | **El núcleo**: el Mach-O y dyld, como XNU y como N6 con ELF y `ld.so` | El núcleo |
| Llamadas que ve Hélix | Linux, unas 170 distintas, más el RPC de `darlingserver` | **XNU**: BSD `0x2000000` con acarreo, MDEP 3 y unas pocas trampas Mach | XNU completo para consola, **con Mach IPC y MIG** (`host_info`, `task_info`…), psynch y ulock, `bsdthread_*`, `workq_*`, `sysctl`… |
| userland | El de Darling: debs, hasta 1 GB instalado | `helix-dyld` y un `libSystem.B.dylib` propios (Rust o C, enlazados con `ld64.lld`, sin el SDK de Apple), más tres bibliotecas vacías | dyld, libsyscall, Libc, libpthread, libmalloc, libplatform, libdispatch y libunwind de Apple, compilados desde su código (de forma realista, con el sistema de construcción de Darling y la libsyscall original), con sustitutos para lo cerrado |
| Trabajo en el núcleo | Ampliar la personalidad Linux: espacios de nombres de montaje y de PID, overlay o algo equivalente, `/proc/<pid>/…`, `process_vm_*`, `epoll`, `eventfd`, `signalfd`, `timerfd`, `memfd_create`, `SCM_CREDENTIALS`… | Moderado: cargador Mach-O (y universal), pila y `apple[]`, commpage, despacho por clases, `errno` de BSD y unas 60–100 llamadas BSD (estimado, no contado) sobre lo que ya hay (servidor `fs`, tuberías, procesos, señales y futex convertido en ulock) | Lo de B y además Mach IPC con objetos del núcleo, `bsdthread_register` con sus características, y el tiempo de la commpage |
| Fidelidad de la salida | Alta: es el Libc de Apple | Hay que trabajarla (sección 4.7). Alta con programas que formatean ellos mismos (Rust, el dtoa de jq) | La más alta: el código de Apple, más los programas que hacen llamadas directas |
| Licencia | Duda: `darlingserver` junta GPLv3 y APSL; Darling es GPLv3 | **Limpia**: código propio; APSL solo como especificación | APSL en ficheros aparte. Lo cerrado, con código propio o de Darling (corecrypto GPL-3: mejor uno propio) |
| Qué construye para N14 | Poco: no hay personalidad macOS en el núcleo; el sistema inmune ve llamadas de Linux | **La personalidad macOS nativa** | Lo mismo, más completa |
| Incertidumbre principal | Cuánta Linux de verdad pide Darling sin `/proc` ni espacios de nombres (se mide como en N10) | Cuánto libSystem piden los programas elegidos (medido: 346 símbolos para tres) | Si el userland de Darling se compila con la libsyscall original sin grandes cambios (no lo he comprobado) |

### 5.2 Recomendación

**N11 con la opción B, diseñada para que C pueda llegar después sin rehacer el núcleo:**

1. **El ABI del núcleo es el de XNU, no uno inventado.** Mismos números, clases, acarreo, `rdx`,
   `ERESTART`, MDEP 3, commpage y `apple[]`, con el mismo formato. Así, cuando llegue el userland de
   Apple (C, en un hito posterior, como «una capa de Windows propia» en N10), no hay que tocar el
   núcleo, solo ampliarlo. La versión que se imita se fija: la de los runners, `Darwin 24.x` en
   macOS 15 o `25.x` en macOS 26.
2. **Una personalidad por tarea.** Habría un `Personality::Darwin` junto a `Helix` y `Linux`
   (`sched.rs`), y su despacho en `trap.rs`, en la línea del de Linux. Por ejemplo, en un `darwin.rs`
   con el mismo cuidado por el camino caliente (`.text.hot.*`).
   - Las llamadas BSD reutilizan lo de la personalidad Linux (ficheros, tuberías, procesos, señales,
     futex) traduciendo los valores.
   - Los puertos Mach, cuando lleguen, se apoyan en los mensajes con capacidades de N3.
3. **El userland propio, pequeño y medido.**
   - Un `helix-dyld` para `/usr/lib/dyld`: los dos formatos de enlace, TLV, los inicializadores y
     `LC_MAIN`.
   - Un `libSystem.B.dylib` con los símbolos que pidan los casos, ni uno más. Lo que falte se ve
     enseguida, porque dyld no podría enlazarlo y lo diría por su nombre (en la línea de N4.3).
   - Los textos y las tablas que imprime macOS salen del Libc abierto de Apple como especificación,
     y se comprueban en el runner.
4. **Darling, en el laboratorio**: ejecutar los mismos casos en Darling dentro de un contenedor,
   como segunda vara de medir (la de N10 fue Wine en Linux 6.8), y sacar con `xtrace` qué llamadas
   hace el userland de Apple, para preparar C.

**Si Marcos prefiere el patrón de N10** (una capa ya hecha primero), la opción A se puede hacer. Su
primer paso sería el mismo método de N10: el árbol mínimo de Darling en un contenedor, sin `/proc`
ni espacios de nombres, con las llamadas que Hélix no tiene en `ENOSYS`, para ver qué hace falta de
verdad. Mi lectura es que pedirá bastante más que Wine (sección 2.2). Y no deja en el núcleo la
personalidad macOS, que es lo que N14 quiere medir.

### 5.3 Los primeros casos

Los mismos en Hélix y en macOS:

- entorno `HOME=/` y `PATH=/bin` (`env -i` en el runner);
- `argv[0]` igual al nombre del programa;
- sin rutas absolutas en la salida.

En el runner, `/bin` no se puede escribir (es del sistema): los programas se ejecutan desde una
carpeta temporal llamándolos por su nombre (`PATH` a esa carpeta o `exec -a`).

| Caso | Programa | Qué prueba |
|---|---|---|
| 0 | `hello-static`: Mach-O estático propio, `LC_UNIXTHREAD`, `write` (`0x2000004`) y `exit` (`0x2000001`) | El cargador y las clases, sin dyld. Se ejecuta también en el runner Intel: XNU acepta estáticos x86_64 |
| 1 | `macos-check uno dos` (Rust, `x86_64-apple-darwin`, compilado en `macos-15-intel`), con la entrada `a b a c b a` | Como `linux-check`: argumentos, `HOME`, palabras contadas en un `BTreeMap`, la suma de 1/k² y su raíz, un bloque de 4 MiB, abrir `/etc/hostname` (su texto de error), 4 hilos (`bsdthread_create`, ulock y semáforos de dispatch), crear, leer, renombrar y borrar un fichero, y salir con 3. Sus modos `odd`, `wx`, `kernel`, `cli`, `astray` y `bench`, solo en Hélix |
| 2–13 | `coreutils <util> …` (uutils 0.12.0): `echo hola, Hélix`; `printf '%s %d %x %5.2f\n' texto 42 255 3.14159`; `seq 1 3 30`; `expr 6 '*' 7`; `expr 2 + 2 = 5`; `false`; `sha256sum` (entrada `abc`); `sort`; `wc`; `tr a-z A-Z`; `factor 1234567890`; `basename /usr/lib/helix/start.sh .sh`; `cat` (200 líneas) | Los casos de N4, con el «BusyBox» de macOS |
| 14 | `coreutils nada` | Error y código: la utilidad no existe |
| 15–18 | `jq -n '[range(5)]\|add'`; `jq -c '.a'` con la entrada `{"a":[1,2]}`; `jq -r '.[]\|ascii_upcase'` con la entrada `["uno","dos"]`; `jq . nada.json` | Un programa en C: stdio, locale y errores. Puede ir en una segunda tanda si el Libc propio tarda |

**La comparación byte a byte:**

1. **Un flujo de trabajo** en `macos-15-intel`, y también en `macos-26-intel`, para ver si la versión
   cambia algo. Hace esto:
   - comprueba `uname -m` = `x86_64`;
   - compila `macos-check`;
   - baja uutils y jq comprobando sus SHA-256 fijados;
   - ejecuta los casos y escribe una línea por caso con su código de salida, su salida y su error.
     Es el formato de N4: lo que no es ASCII imprimible va como `\xNN`.
2. **Lo que sale** se guarda en el repositorio como `kernel/macos15.txt`, igual que
   `kernel/windows10.txt`, junto con el `macos-check` compilado y su SHA-256. Así Hélix ejecuta el
   mismo fichero que se midió.
3. **En Hélix**, `kernel/run.sh` ejecuta los casos en QEMU tres veces y compara línea a línea.
4. **Opcional**: Darling en un contenedor como segunda referencia, con el mismo árbol.

### 5.4 Un esbozo de criterios

En la línea de N4 y N10, para fijarlos antes de empezar:

- **N11.1. Lo mismo que macOS.** En los casos 2 a 18, la misma salida estándar, el mismo error y el
  mismo código, byte a byte, que en macOS 15 en Intel (`kernel/macos15.txt`), con los binarios
  oficiales y su SHA-256.
- **N11.2. Lo nuestro, también.** `macos-check` da lo mismo que en macOS, con el mismo fichero.
- **N11.3. Lo que falta, dicho.** Una llamada BSD o una trampa Mach que Hélix no tiene devuelve
  `ENOSYS` (78 en BSD) con el acarreo puesto, o `KERN_INVALID_ARGUMENT` en Mach. Queda anotada con su
  nombre de `syscalls.master` la primera vez que cada programa la pide. `macos-check odd` pide todos
  los números BSD de 0 a 560 y varias trampas: nunca cuelga ni tumba el núcleo. Un símbolo que el
  libSystem de Hélix no tiene hace que dyld diga cuál y salga, como en macOS.
- **N11.4. Ningún permiso de más por venir de macOS.** Memoria del núcleo y una instrucción
  privilegiada: la tarea se para y las demás siguen. W^X igual. La ley: «coreutils cannot read
  /etc/shadow». El sistema inmune aprende los casos y aísla una variante que se sale de lo suyo.
- **N11.5. Salud.** 1000 ejecuciones de `coreutils true` dejan los marcos y el montón como al
  principio.
- **N11.6. Medido.** Una llamada BSD (`getppid`, 39) frente a la de Linux en Hélix, y lo que cuesta
  arrancar y terminar `coreutils true`. En macOS se mide en el runner, sin comparar: es otra
  máquina.
- **Lo que N11 no cubre, y se dice**: programas con ventanas (N12), arm64, Objective-C y Foundation
  de verdad, red y `launchd`.

### 5.5 Orden de trabajo

1. **Laboratorio (sin tocar el núcleo).**
   - El flujo de trabajo de referencia, con los volcados de 3.4 y un intento de traza.
   - Darling y `xtrace` en un contenedor, como dato para C.
2. **Núcleo.** `Personality::Darwin`, el cargador Mach-O (el estático primero), la pila y `apple[]`,
   la commpage, las clases, el acarreo, MDEP 3, `write` y `exit`. Con eso sale el caso 0.
3. **`helix-dyld` y `libSystem` mínimo**, para `macos-check`. Empezar por comprobar cómo se enlaza
   un dylib Mach-O propio con `ld64.lld` desde el PC, sin SDK; no lo he probado.
4. **uutils y después jq.** La anotación de lo que falta, la ley, el sistema inmune, la salud y las
   medidas.

---

## 6. Lo verificado y lo inferido

**Verificado, en el código fuente o en el binario:**

- **El cargador Mach-O** (`mach_loader.c`): PIE no obligatorio en x86_64, estáticos x86_64
  permitidos, página cero dura de 0x1000, `LC_MAIN` que no usa `entryoff`, y dyld con su propio
  desplazamiento.
- **La pila y `apple[]`** (`kern_exec.c`): la disposición, el `mach_header` metido en la pila y las
  claves de `apple[]`.
- **El ABI de llamadas**: las clases, los registros, el acarreo, `rdx`, `ERESTART` y la llamada
  indirecta (`syscall_sw.h`, `SYS.h` y `systemcalls.c`). Los números BSD (`syscalls.master`), las
  trampas Mach (`syscall_sw.c`) y MDEP 3 para el TSD (`machdep_call.c` y `custom.s`).
- **La commpage** (`cpu_capabilities.h`), y el bucle con `NT_GENERATION` a 0
  (`mach_absolute_time.s`).
- **El arranque de libSystem**:
  - el orden de `libSystem_initializer` (`init.c`);
  - el `host_info` por MIG y la caída si falla, `bsdthread_register` y sus características
    (`pthread.c`);
  - los registros de `bsdthread_create` (`kern_support.c`) y de la entrega de señales
    (`unix_signal.c`);
  - libmalloc sobre las trampas Mach VM (`vm.c`);
  - las llamadas de dyld (`DyldDelegates.cpp` y `DyldProcessConfig.cpp`).
- **Lo que es abierto en `apple-oss-distributions`** y lo que no.
- **Darling**: sus versiones, licencias y submódulos; lo que `darlingserver` pide a Linux; la mezcla
  de GPLv3 y XNU; las llamadas de Linux de su emulación; su `apple[]` y su commpage; el trabajo para
  WSL1; y su documentación (loader, emulación, darlingserver, cómo se compila, qué probar).
- **Los tres binarios**: sus comandos de carga, sus importaciones y que no están firmados. Y sus
  licencias.
- **GitHub**: las etiquetas, las fechas y el precio. **Rust**: Tier 2. **Apple**: el contrato de
  Xcode y QA1118. **Go 1.11**: usa libSystem.

**Inferido o sin comprobar:**

- Qué llama de verdad el arranque en un macOS real, en orden. Lo he sacado del código, no de una
  traza.
- Si los runners dejan usar `dtruss`, es decir, cómo tienen el SIP.
- Si las bibliotecas vacías con el nombre de instalación correcto bastan a dyld para Foundation,
  libobjc y libiconv. Lo esperado es que sí, porque no se importa nada de ellas.
- Si se puede construir un `libSystem.B.dylib` y un dyld propios con `ld64.lld` y Rust o C sin el
  SDK. Es plausible; no lo he probado.
- Si el userland de Darling se compila con la libsyscall original (opción C) sin grandes cambios.
- Que Darling funcione en Docker Desktop con WSL2.
- Que el dyld de Apple, sin tocar, funcione sin caché compartida.
- Las lecturas legales: que ejecutar en Hélix un programa nuestro compilado en el runner está
  permitido, que las bibliotecas APSL en ficheros aparte son agregación, y la mezcla de licencias de
  `darlingserver`. No soy abogado. `docs/nucleo.md` ya pide esa revisión antes de publicar.
- El coste por pasada en GitHub Actions: está estimado, no medido.

---

## Fuentes

**XNU y el código abierto de Apple** (todo en `github.com/apple-oss-distributions`, rama `main`,
leído el 2026-11-02):

- https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/mach_loader.c
- https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_exec.c
- https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/i386/syscall_sw.h
- https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/syscall_sw.h
- https://github.com/apple-oss-distributions/xnu/blob/main/bsd/dev/i386/systemcalls.c
- https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/i386/machdep_call.c
- https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/i386/cpu_capabilities.h
- https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/syscalls.master
- https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/kern/syscall_sw.c
- https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/i386/vm_param.h
- https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/mach_host.defs
- https://github.com/apple-oss-distributions/xnu/blob/main/bsd/dev/i386/unix_signal.c
- https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/custom/SYS.h
- https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/custom/custom.s
- https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/mach/mach_init.c
- https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/mach/mach_vm.c
- https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/os/tsd.h
- https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/mach_absolute_time.s
- https://github.com/apple-oss-distributions/Libsystem/blob/main/init.c
- https://github.com/apple-oss-distributions/libpthread/blob/main/src/pthread.c
- https://github.com/apple-oss-distributions/libpthread/blob/main/kern/kern_support.c
- https://github.com/apple-oss-distributions/libmalloc/blob/main/src/vm.c
- https://github.com/apple-oss-distributions/Libc/blob/main/gen/nanosleep.c
- https://github.com/apple-oss-distributions/dyld/blob/main/dyld/DyldDelegates.cpp
- https://github.com/apple-oss-distributions/dyld/blob/main/dyld/DyldProcessConfig.cpp
- https://github.com/apple-oss-distributions/dyld/blob/main/include/mach-o/fixup-chains.h
- Lista de repositorios: https://api.github.com/orgs/apple-oss-distributions/repos

**Darling**:

- https://github.com/darlinghq/darling
- Versiones: https://github.com/darlinghq/darling/releases/tag/v0.1.20260608 y https://github.com/darlinghq/darling/releases/tag/v0.1.20220704 (la llegada de `darlingserver`)
- https://docs.darlinghq.org/internals/basics/loader.html
- https://docs.darlinghq.org/internals/basics/system-call-emulation.html
- https://docs.darlinghq.org/internals/darlingserver/index.html
- https://docs.darlinghq.org/build-instructions.html
- https://docs.darlinghq.org/what-to-try.html
- https://github.com/darlinghq/darlingserver (`src/`, `duct-tape/`)
- https://github.com/darlinghq/darling-xnu (`darling/src/libsystem_kernel/emulation`)
- https://github.com/darlinghq/darling/tree/master/src/startup/mldr (`commpage.c` y `stack.c`)
- WSL1: https://github.com/darlinghq/darling/issues/1206, https://github.com/darlinghq/darling/pull/1207, https://github.com/darlinghq/darling/pull/1209 y https://github.com/darlinghq/darlingserver/pull/4
- Submódulos: https://github.com/darlinghq/darling-corecrypto, https://github.com/darlinghq/darling-foundation, https://github.com/darlinghq/darling-libtrace y https://github.com/darlinghq/darling-libxpc

**GitHub Actions**:

- https://github.blog/changelog/2025-09-19-github-actions-macos-13-runner-image-is-closing-down/
- https://github.blog/changelog/2026-02-26-macos-26-is-now-generally-available-for-github-hosted-runners/
- https://github.com/actions/runner-images (README; `images/macos/macos-26-Readme.md` y `images/macos/macos-26-arm64-Readme.md`)
- https://docs.github.com/en/billing/concepts/product-billing/github-actions

**Rust, Go y Apple**:

- https://blog.rust-lang.org/2025/08/19/demoting-x86-64-apple-darwin-to-tier-2-with-host-tools/
- https://rust-lang.github.io/rfcs/3841-demote-x86_64-apple-darwin.html
- https://go.dev/doc/go1.11
- https://developer.apple.com/library/archive/qa/qa1118/_index.html
- https://www.apple.com/legal/sla/docs/xcode.pdf (Xcode and Apple SDKs Agreement, EA2002)
- Firma en Apple Silicon: https://eclecticlight.co/2020/08/22/apple-silicon-macs-will-require-signed-code/ y https://developer.apple.com/documentation/macos-release-notes/macos-big-sur-11_0_1-universal-apps-release-notes
- Fin de Intel y de Rosetta: https://www.macrumors.com/2026/02/16/macos-tahoe-26-4-rosetta-2-warnings/ y https://www.techrepublic.com/article/news-apple-macos-27-drops-intel-mac-support-rosetta/

**Licencias**:

- https://spdx.org/licenses/APSL-2.0.html
- https://www.gnu.org/licenses/license-list.html (entrada APSL 2)
- https://github.com/tpoechtrager/osxcross

**Programas**:

- https://github.com/uutils/coreutils/releases/tag/0.12.0
- https://github.com/jqlang/jq/releases/tag/jq-1.8.2 (`COPYING`)
- https://github.com/BurntSushi/ripgrep/releases/tag/15.2.0

**Otros**:

- https://github.com/shinh/maloader
- https://github.com/ravynsoft/wiki/blob/main/pages/roadmap.mdx
