# Arquitectura · Hélix OS, fase 1

La ley de diseño de este repositorio. Cada regla se puede citar (R1…R11) y dice dónde se
hace cumplir; si una regla no tiene comprobación, lo dice.

## El flujo

```
              kernel Linux (WSL2 6.18)
   tp_btf: sys_enter, sched_process_{fork,exec,exit} · fentry: do_filp_open, security_socket_connect
   LSM-BPF: file_open, socket_connect ──► -EPERM antes de que la llamada surta efecto
                          │  helix-sensor (o bpftrace, para comparar) y helix-enforcer,
                          │  solo los cgroups vigilados
                          ▼
   ┌────────────── helix watch ──────────────────────────────────────────┐
   │  sensor::Tracker ──► Event ──► helix-immune::Engine ──► Escalation   │
   │        │                         (lo propio, puntuación,   │         │
   │        └──► Fact ──► helix-policy::Policy ──► regla rota ──┤         │
   │                                                            ▼         │
   │   explain ──► helix-audit (cadena SHA-256) ◄── actuator (cgroup v2)  │
   │                     ▲                         limited / quarantine   │
   │   control (personas): revert · tolerate · confirm ──┘                │
   └──────────────────────────────────────────────────────────────────────┘
```

| Crate | `no_std` | Qué es en el whitepaper |
|---|---|---|
| `helix-immune` | sí | Inmunidad adaptativa: perfil de lo propio (n-gramas Witten-Bell), puntuación en línea, respuesta graduada, memoria, tolerancia, explicaciones |
| `helix-policy` | sí | Inmunidad innata: políticas declarativas deterministas |
| `helix-audit` | sí | Registro de auditoría encadenado |
| `helix` | no | Sensor eBPF, actuadores cgroup v2, aprendizaje, demonio, CLI, evaluación |
| `sensor/` (C, GPL-2.0) | — | El bus de observación: programas BPF CO-RE (tracepoints con BTF y fentry) y su cargador (libbpf), que escribe las líneas que lee `helix` |
| `enforcer/` (C, GPL-2.0) | — | El brazo de la ley en el kernel: programas LSM-BPF y su cargador (libbpf). GPL porque el kernel solo admite programas compatibles con GPL en estos ganchos |

## Reglas

**R1 · La IA solo endurece.** El motor solo produce `Escalation`, y su único constructor
(`Escalation::new`) devuelve `None` si el nivel nuevo no es mayor que el anterior.
`#[non_exhaustive]` impide construirla fuera del crate. Bajar un nivel no es una
escalada: es `Engine::revert`, que exige R3. *Comprobado*: pruebas
`an_escalation_never_lowers_or_repeats_a_level` y
`non_self_escalates_by_steps_and_never_goes_down`.

**R2 · La ley no depende de la IA.** `helix-policy` no depende de `helix-immune`; el
motor no puede leer, aprender ni relajar una regla. Cuando una regla se rompe (o el
kernel bloquea el intento), la medida (aislar) la decide la ley y el motor solo la anota
(`Engine::impose_policy`, para que los hijos la hereden). *Comprobado*: el grafo de
dependencias de `Cargo.toml`.

**R3 · Relajar exige a una persona.** `revert`, `tolerate` y `confirm_threat` reciben una
`HumanAuthorization` (quién y por qué, que van a la auditoría). Solo
`crates/helix/src/control.rs` la crea, a partir de una orden escrita por una persona
en la CLI. En el núcleo de Hélix, solo `kernel/helix-kernel/src/person.rs`, cuando la persona
aprueba en su consola, a la que no llega ningún programa (docs/ampliacion.md, P1). Es una
convención comprobada, no criptografía. *Comprobado*: `check.sh`
busca constructores fuera de ese fichero (salvo pruebas).

**R4 · Nada falla en silencio.** Una política que no se entiende impide arrancar (no se
convierte en una política vacía). Un registro de auditoría con la cadena rota impide
añadir entradas. Un sensor que avisa de algo que no es un evento (un error, eventos
perdidos) genera una entrada `sensor` en la auditoría: helix-sensor cuenta en el kernel lo
que no cabe en el búfer y lo dice (`L <n>`), y el `Lost N events` de bpftrace, que sale por
stdout y no por stderr, también se recoge. Una medida que no se puede aplicar se registra
como `MEASURE FAILED`. *Comprobado*: `a_bad_line_is_an_error_not_an_empty_policy`,
`reopening_continues_and_tampering_blocks_appends`, y C5 del banco del sensor.

**R5 · Aislar no destruye.** Aislar congela el proceso (`cgroup.freeze`), nunca lo mata.
Antes de moverlo se copian sus pruebas de `/proc` (cmdline, exe, maps, ficheros y
sockets abiertos, entorno). Los hijos heredan limitar y aislar: bifurcarse no sirve para
escapar. Registrar y vigilar no se heredan, porque hablan de la conducta del padre y no
del hijo.

**R6 · Toda medida es reversible y explicada.** Cada escalada lleva una explicación
legible (`helix_immune::explain`) que va a la auditoría y a la salida. `helix revert`
devuelve el proceso a su cgroup de origen. La reversión también queda en la auditoría,
con quién la pidió y por qué.

**R7 · Lo que se mide es lo que se despliega.** La evaluación pasa cada traza por el mismo
`Engine` que corre en vivo; `learn` y `watch` cortan los procesos con el mismo
`sensor::Tracker`; `Scorer::top_scores` (calibración) usa el mismo cálculo que el motor.
*Comprobado*: `top_scores_matches_what_the_engine_sees`.

**R8 · El núcleo es portable.** `helix-immune`, `helix-policy` y `helix-audit` son `no_std` y
compilan para `x86_64-unknown-none`, el target del núcleo propio de las fases 2 y 3.
*Comprobado*: `check.sh`.

**R9 · Cero telemetría.** Ningún componente abre conexiones de red. `helix` no tiene
cliente de red; el sensor solo lee el kernel local. *Comprobado* por `check.sh`, que falla
en tres casos:
- si hay código de red en los crates (`std::net`, `TcpStream`…);
- si hay llamadas de red en los cargadores BPF (`socket(`, `connect(`…);
- si aparece una dependencia que no está en la lista de crates revisados.

Una dependencia nueva hay que revisarla y añadirla a mano. Verificado con mutaciones: los
tres casos hacen fallar la comprobación. El laboratorio, en Python, usa la red para sus
ataques y su tráfico: es un banco de pruebas, no una parte de Hélix.

**R10 · Contra la autoinmunidad: convalecencia.** Cuando una persona revierte un proceso,
todos sus hilos vuelven a Normal y el proceso tiene una convalecencia de
`CONVALESCENCE` (20 000) llamadas de su grupo. Durante ese tiempo la capa adaptativa
lo observa pero no actúa sobre él, porque salir de una congelación ya es raro de por sí:
cola de trabajo acumulada, clientes que se marcharon. La ley y la memoria inmunológica
siguen vigentes, y los procesos *hijos* no quedan cubiertos (una shell lanzada desde el
proceso se juzga igual). *Comprobado*:
`a_reverted_process_convalesces_but_its_children_and_the_memory_do_not` e
`immune_memory_still_works_during_convalescence`. Origen: en el laboratorio, liberar el
servidor tras congelarlo provocaba que se volviera a congelar en bucle (ver
`docs/evidencia.md`).

**R11 · Cada fuente solo dice lo que puede saber.** Las rutas y los nombres de programa
los elige quien vigilamos, así que no pueden poder fabricar líneas del bus. helix-sensor y
helix-enforcer sustituyen los caracteres de control (`?`) y, en los nombres, los espacios
(`_`). En `helix`, cada flujo solo admite sus etiquetas: el sensor nunca `A` ni `D`, el
enforcer solo `D`; las capturas, que escribe helix, todas. La lectura no depende de que
la entrada sea UTF-8 válido (los bytes inválidos pasan a U+FFFD). *Comprobado*:
`each_stream_says_only_what_its_source_can_know`,
`bytes_that_are_not_utf8_do_not_stop_the_reading`,
`names_are_one_word_without_control_characters` y la autoprueba del sensor
(`lab/sensor-selftest.sh`), que intenta falsificar líneas con una ruta y un nombre de
programa con saltos de línea. bpftrace no cumple la primera mitad (escribe las rutas tal
cual) y por eso solo se usa para comparar.

## Decisiones (y por qué)

- **Puntuar con un índice congelado y no con los mapas que se aprenden** (mejora 4). Lo
  que se aprende y se guarda sigue siendo `BTreeMap` (ordenado, `no_std`, un JSON
  estable). Para puntuar, cada `Model` construye la primera vez una tabla hash de
  direccionamiento abierto con las mismas cuentas, y la tira si vuelve a aprender. Las
  cuentas son las mismas, así que los resultados son idénticos byte a byte (comprobado
  con las evaluaciones de desarrollo).
- **El bus va por lotes pequeños, reservados de una vez** (mejora 4). Un lote sale cuando
  el lector no tiene nada más en el búfer (la siguiente lectura esperaría) o al llegar a
  256 líneas. Así no añade retraso en reposo y bajo carga cuesta un envío por lote. Los
  lotes de 1024 líneas que crecían al llenarse hacían que el `malloc` de musl pidiera
  páginas nuevas al kernel en cada lote.

- **Modelo de n-gramas con Witten-Bell y no una red neuronal.** Funciona dentro del
  presupuesto del whitepaper (motor siempre activo con menos del 1 % de CPU), es `no_std`,
  y cada decisión se explica con las llamadas concretas que sorprendieron. La sorpresa se
  mide en bits, que es una escala con sentido.
- **Ventana de 200 llamadas.** Elegida en la mitad de desarrollo de ADFA-LD: los ataques
  son desviaciones sostenidas y las ventanas cortas se las pierden (AUC 0,65 con 20).
  Ver `docs/evidencia.md`.
- **Calibración sobre trazas apartadas.** Los cuantiles extremos estimados con pocos
  cientos de trazas dependen de un puñado de casos atípicos (enmienda 1 de
  `docs/fase1.md`).
- **Evidencia sostenida, no acumulada.** Un nivel exige `e` llamadas *seguidas* con la
  ventana por encima del umbral. Con evidencia acumulada, un proceso de vida larga (el
  hilo principal de un servidor) acababa sumando el umbral a base de rarezas sueltas a lo
  largo de las horas. La calibración usa el estadístico exacto equivalente,
  `Scorer::sustained_peaks`.
- **Suelo de efecto mínimo** (`Thresholds::FLOOR`, 0,5 / 1 / 2 / 4 bits por llamada). Con
  una carga muy regular, la calibración pura da umbrales de 0,05 bits, y entonces
  cualquier variación cuenta como anómala. Por debajo del suelo, una desviación no es
  evidencia. En ADFA-LD los umbrales calibrados ya estaban muy por encima, así que ahí no
  cambia nada.
- **PID del espacio de nombres de la tarea.** bpftrace da los PID globales del kernel;
  dentro de un contenedor (o de WSL2, que anida espacios de nombres) no coinciden con
  `/proc`. El sensor traduce con `curtask->thread_pid->numbers[level]` e informa del
  tgid de cada tarea al nacer, porque la medida actúa sobre el proceso y la tarea que la
  provocó puede ser un hilo que ya terminó.
- **helix-sensor como sensor, y bpftrace solo para comparar** (mejora 2). bpftrace sirvió
  para fijar el formato del bus, pero tenía tres problemas:
  - escribe las rutas tal cual (R11);
  - lee las rutas de la memoria del proceso, que puede no estar cargada;
  - con búferes por CPU y una escritura por línea, pierde dos tercios de los eventos a
    1 M llamadas/s.

  helix-sensor arregla los tres. Usa registros binarios en un único búfer en anillo de
  16 MB, cuyo orden de reserva es global: la bifurcación de un hijo llega antes que su
  primera llamada. Las rutas salen de las copias del kernel (`do_filp_open`,
  `security_socket_connect`). Escribe las mismas líneas que antes, así que las capturas,
  `learn` y `watch` no cambian. El lector se despierta por lotes (256 KB) y lee cada
  10 ms: despertarlo en cada evento frenaba 4 veces el proceso vigilado en la VM de WSL2.
  Se escribió en C con libbpf, igual que el enforcer, y no en Rust con aya, para tener una
  sola cadena de herramientas BPF.
- **La ley bloquea en el kernel lo que el kernel puede expresar** (mejora 1). Las reglas
  de ruta exacta, de directorio (`/dir/**`) o de puerto se compilan para
  `helix-enforcer`, cuyos programas LSM-BPF (`file_open`, `socket_connect`) devuelven
  `-EPERM` antes de que la llamada surta efecto. Las rutas son las que resolvió el kernel
  (`bpf_d_path`), así que `../` no sirve para esquivarlas. El resto (comodines a mitad
  de ruta, `exec`) sigue reactivo: se detecta después de la llamada.
  `helix policy check` dice qué regla va por cada camino.
- **El bloqueo solo alcanza a los cgroups vigilados.** Los ganchos LSM son globales al
  kernel, que en WSL2 comparten Docker Desktop y las distros. El programa compara el
  cgroup de la tarea antes de mirar ninguna regla, y el laboratorio comprueba que un
  proceso de fuera sigue leyendo `/etc/shadow`. El cargador muere con su padre
  (`PR_SET_PDEATHSIG`), así que al terminar no queda nada enganchado.
- **Un intento bloqueado también aísla.** Que un servicio intente leer `/etc/shadow` ya
  delata un abuso; se congela para investigarlo, igual que cuando la ley reacciona.
- **Lo que el bloqueo no cubre.** Con `O_CREAT`, el kernel crea el fichero vacío antes de
  `file_open` (sin el gancho `inode_create`); el contenido no llega a escribirse. Tampoco
  cubre `mkdir` ni `rename`.
