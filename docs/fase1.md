# Fase 1 · Prototipo inmune sobre Linux

> Whitepaper, hoja de ruta: «Sistema inmune con eBPF: perfiles de lo propio, detección
> de anomalías y cuarentena. Publicable como herramienta libre independiente, útil desde
> el primer día.» Puerta: **detecta ataques reales con pocos falsos positivos**.

Este documento fija **antes de medir** qué significa cruzar esa puerta. El whitepaper no
da números; los de abajo son una propuesta (revisable por Marcos), pero no se mueven a
la vista de los resultados: si no se cumplen, la puerta no está cruzada y se dice.

## Qué se construye

| Pieza | Crate | Papel en el whitepaper |
|---|---|---|
| Motor inmune | `helix-immune` (`no_std`) | Inmunidad adaptativa: lo propio, puntuación, respuesta graduada, memoria, tolerancia, explicaciones |
| Ley | `helix-policy` (`no_std`) | Inmunidad innata: políticas declarativas deterministas |
| Auditoría | `helix-audit` (`no_std`) | Registro encadenado que no se puede borrar sin dejar rastro |
| `helix` | `helix` | Sensor eBPF (bpftrace), actuadores (cgroups v2), CLI, evaluación |

El motor es `no_std` porque la fase 3 lo porta al núcleo propio; `check.sh` comprueba
que compila para `x86_64-unknown-none`.

## Puerta 1a · ADFA-LD (ataques reales grabados)

**Conjunto**: ADFA-LD (Creech y Hu, UNSW 2013), trazas de llamadas al sistema de un
servidor Ubuntu: 833 normales de entrenamiento, 4372 normales de validación y 746 de
ataque repartidas en 60 ataques reales de 6 tipos (Adduser, Hydra_FTP, Hydra_SSH,
Java_Meterpreter, Meterpreter, Web_Shell), 10 de cada.

**Protocolo** (implementado en `helix eval adfa`):

1. El perfil se aprende **solo** de las 833 trazas de entrenamiento. Los umbrales se
   calibran con validación cruzada de 5 pliegues sobre esas mismas 833 (cada traza se
   puntúa con un modelo que no la vio). Ni la validación ni los ataques tocan el modelo
   ni los umbrales.
2. Validación normal y ataques se parten en dos mitades fijas:
   - normales: índice par → *desarrollo*, impar → *prueba* (por orden de nombre);
   - ataques: ejecuciones impares de cada tipo (`_1`, `_3`…) → *desarrollo*, pares → *prueba*.
3. Los hiperparámetros (orden del n-grama, ventana, evidencia) se eligen mirando **solo
   desarrollo**. La mitad de *prueba* se evalúa una vez con la configuración elegida y
   ese es el resultado que cuenta.

**Unidad**: un falso positivo es un *proceso normal* (traza) que alcanza el nivel; un
ataque detectado es una *ejecución de ataque* (carpeta) con al menos un proceso que
alcanza el nivel —un incidente se compone de varios procesos y basta con cazar uno
para contenerlo—. También se informa la tasa por traza de ataque, la AUC y la latencia.

**Criterios (mitad de prueba)**:

| Métrica | Umbral |
|---|---|
| Procesos normales que llegan a **limitar** o más | ≤ 1 % |
| Procesos normales que llegan a **aislar** | ≤ 0,25 % |
| Ataques (ejecuciones) que llegan a **limitar** o más | ≥ 90 % |

### Enmienda 1 (2026-11-01, antes de abrir la mitad de prueba)

Mirando **solo desarrollo** apareció un problema del protocolo, no del detector: los
umbrales calibrados con validación cruzada sobre las 833 trazas de entrenamiento salen
de cuantiles extremos (0,5 %, 0,1 %) que dependen de 4 u 8 trazas atípicas. El
resultado da saltos: con ventana 150 se detecta el 20 % de los ataques de desarrollo y
con 200 el 100 %, sin que el detector haya cambiado de naturaleza.

Cambio: los umbrales se calibran sobre la **mitad de desarrollo de las normales de
validación** (2186 trazas apartadas, nunca aprendidas). El perfil se sigue aprendiendo
solo del entrenamiento y la mitad de prueba sigue sin tocar. Con este cambio, los falsos
positivos de desarrollo dejan de ser una medida limpia (los umbrales salen de ahí); los
de prueba sí lo son.

Configuración fijada para la prueba, elegida en desarrollo: orden 6, ventana 200,
evidencia [1, 1, 10, 30], tasas objetivo [5 %, 2 %, 0,5 %, 0,1 %]. En prueba se
evalúan **las dos** calibraciones (la enmendada, que es la que cuenta, y la original,
por transparencia), una vez cada una y sin más ajustes después.

## Puerta 1a′ · PLAID (datos nuevos; fijada el 2026-11-01, antes de medir)

La mitad de prueba de ADFA-LD está gastada, así que la puerta 1a se repite con datos que
helix no ha visto: **PLAID** (Ubuntu 18.04, seis exploits y técnicas de intrusión
modernas, según una revisión sistemática de HIDS, arXiv 2201.08066). Se usa en la versión codificada que
publica DongTing (Zenodo 10.5281/zenodo.6627050, CC-BY-4.0), que ya viene partida en
cuatro listas. La disposición se comprobó con ADFA-LD, cuyas trazas conocemos: [0]
entrenamiento normal (29 626), [1] validación normal (7407), [2] prueba normal (1145) y
[3] ataques (1145). Los ficheros son pickle; se cargan con un deserializador restringido a
las tres clases de numpy que usan.

**Protocolo** (`helix eval plaid`):

1. El perfil se aprende solo de [0]; los umbrales se calibran solo con [1] (apartadas,
   nunca aprendidas).
2. [2] y [3] se parten por índice: pares → *desarrollo*, impares → *prueba*.
3. Un único hiperparámetro se elige en desarrollo: la ventana, entre {50, 100, 200}. Se
   queda la que más ataques detecta en limitar o más, entre las que dejan como mucho un
   1 % de normales de desarrollo en ese nivel; si empatan, la mayor. Todo lo demás, los
   valores por defecto actuales (orden 6, evidencia [1, 1, 10, 30], tasas
   [5 %, 2 %, 0,5 %, 0,1 %], suelo [0,5, 1, 2, 4]).
4. La mitad de prueba se evalúa **una vez**.

**Unidad**: la traza, en ambos lados. PLAID no agrupa los ataques en ejecuciones, así que
cada traza de ataque cuenta como un ataque. Esto es más estricto que en la 1a.
**Criterios (mitad de prueba)**, los mismos números que la 1a:

| Métrica | Umbral |
|---|---|
| Trazas normales que llegan a **limitar** o más | ≤ 1 % |
| Trazas normales que llegan a **aislar** | ≤ 0,25 % |
| Trazas de ataque que llegan a **limitar** o más | ≥ 90 % |

Igual que en ADFA-LD, la versión codificada no conserva qué programa produjo cada traza,
así que se juzga con un único modelo general.

**Resultado**: no cruzada. Ventana elegida en desarrollo: 50. En prueba, 0,35 % de
normales en limitar o más (✓), 0 % en aislar (✓) y 21,5 % de ataques en limitar o más (✗).
Ver `docs/evidencia.md`.

## Puerta 1b · Laboratorio en vivo con eBPF

Un servidor web con una vulnerabilidad de inyección de comandos, tráfico legítimo y
ataques reales lanzados contra él, todo observado por el sensor eBPF en un contenedor
Linux (kernel 6.18 de WSL2).

**Criterios**:

| Métrica | Umbral |
|---|---|
| Ataques del guion que llegan a **limitar** o más (por el motor o por la ley) | 5 de 5 |
| Procesos legítimos que llegan a **limitar** o más durante ≥ 5 min de tráfico normal no visto | 0 |
| Toda medida queda en la auditoría, con explicación, y es reversible con `helix revert` | sí |

### Configuración fijada para la pasada de la puerta (2026-11-01, antes de lanzarla)

Las pasadas cortas `smoke1`–`smoke4` fueron de desarrollo y sirvieron para corregir el
sensor y el motor (ver `docs/evidencia.md`). La pasada que cuenta es
`bash lab/lab.sh gate-1b`, con:

- 300 s de aprendizaje, 300 s de ventana tranquila, 8 peticiones/s y 20 s por ataque;
- los valores por defecto del motor: orden 6, ventana 200, evidencia [1, 1, 10, 30]
  (consecutiva), tasas [5 %, 2 %, 0,5 %, 0,1 %], suelo [0,5, 1, 2, 4] bits/llamada,
  convalecencia de 20 000 llamadas y una de cada 3 trazas apartada para calibrar;
- la política `lab/policy.hx`.

La tabla de **contención** (qué obtuvo de verdad el atacante) se informa aparte y no es
criterio de la puerta: se añadió después de ver las pasadas de desarrollo.

### Intento 1 (`gate-1b`): no cruzada

Un falso positivo en la ventana tranquila: el hilo principal del servidor llegó a limitar
y luego a aislar. Además, el traversal no se detectó porque el servidor estaba congelado
por ese mismo falso positivo. Causa comprobada: `learn` apartaba para calibrar una de
cada tres *trazas*, y el hilo principal es una sola traza larga (26 406 llamadas). Cayó
entera del lado de calibración, así que el modelo de `python3` no vio nunca `accept4`. En
las pasadas cortas de desarrollo cayó del lado del aprendizaje por azar.

### Mejora 1 · prevención con LSM-BPF (fijada el 2026-11-01, antes de escribir el código)

La ley de la fase 1 reacciona después de la llamada; el traversal y la persistencia se
detectaban, pero el dato ya había salido y la clave ya estaba escrita. Con esta mejora,
las reglas que se puedan expresar en el kernel (ruta exacta, directorio `/**` o puerto) se
bloquean *antes* de que la llamada surta efecto, con programas LSM-BPF limitados a los
cgroups vigilados. El resto siguen siendo reactivas.

Se mide con **una** pasada del laboratorio (`gate-1b-lsm`), con la misma configuración que
el intento 2, y estos criterios:

| Criterio | Umbral |
|---|---|
| Los cuatro criterios de la puerta 1b | se siguen cumpliendo |
| Traversal: el atacante no recibe `/etc/shadow` | sí |
| Persistencia: la clave no queda en `authorized_keys` | sí |
| Alcance: con el bloqueo activo, un proceso **fuera** de los cgroups vigilados sigue pudiendo leer `/etc/shadow` | sí |

**Resultado (`gate-1b-lsm`)**: cumplida, los cuatro criterios, con una contención de 6 de 6.
Ver `docs/evidencia.md`.

### Intento 2 (`gate-1b-2`): el último de esta sesión

Cambio, uno solo: la captura se parte **en el tiempo** (se aprende de los primeros dos
tercios y se calibra con el último). Los procesos de vida larga se cortan en la frontera y
quedan a ambos lados, igual que al desplegar, donde se aprende de su pasado y se juzga su
futuro. El resto de la configuración no cambia. Se informa el resultado sea cual sea, y no
habrá un intento 3 sin cambiar antes este documento.

## Mejora 2 · sensor CO-RE propio (fijada el 2026-11-01, antes de escribir el código)

El sensor de la fase 1 es bpftrace, que tiene tres problemas:

- **Rendimiento**: imprime una línea por llamada, con búfer de línea, desde búferes por
  CPU. Basta para un servicio a unas 700 llamadas/s (el laboratorio), pero no se ha
  medido hasta dónde llega.
- **Orden**: con búferes por CPU, la primera llamada de un hijo puede leerse antes que la
  bifurcación que lo creó.
- **Seguridad** (visto leyendo el código; falta comprobarlo): escribe las rutas y los
  nombres de programa tal cual, así que una ruta con un salto de línea mete líneas falsas
  en la entrada de helix (por ejemplo `X <tid>`, que le hace olvidar un proceso). Además,
  helix lee esa entrada como UTF-8 estricto y deja de leer al primer byte inválido: abrir
  un fichero cuyo nombre no es UTF-8 dejaría ciego al vigilante.

**Qué se construye**: `sensor/` (C + libbpf, CO-RE, GPL-2.0). Registros binarios en un
único búfer en anillo para todas las CPU, con lo que el orden es global. Las rutas salen
de las copias del kernel y no de la memoria del proceso. El cargador escribe el mismo
formato de líneas con búfer completo, sustituye los caracteres de control y cuenta lo que
no cabe. En helix, la lectura deja de depender de que la entrada sea UTF-8 válido, y cada
flujo solo admite sus propias etiquetas (el sensor no puede producir `A` ni `D`).
bpftrace sigue disponible con `--sensor bpftrace` para comparar.

**Criterios**:

| # | Criterio | Umbral |
|---|---|---|
| C1 | Fidelidad (`lab/sensor-selftest.sh`). Un programa de prueba en el cgroup vigilado hace llamadas conocidas, y helix-sensor debe informarlas exactas: 1000 `getppid` del hilo principal, 7 de un hijo y 5 de un hilo; la apertura y su modo de acceso; el puerto de un `connect`; las bifurcaciones de proceso y de hilo con su tgid, antes de la primera llamada del nuevo; el exec y las salidas. Ninguna línea de un proceso de fuera del cgroup | todo exacto |
| C2 | Inyección: una ruta y un nombre de programa con saltos de línea, y una ruta que no es UTF-8 | 0 líneas falsas, y el sensor sigue informando después |
| C3 | Capacidad del sensor solo (salida a fichero), con un generador de 4 hilos a ritmo fijo: 10 k, 30 k, 100 k, 300 k y 1 M llamadas/s durante 10 s cada uno | 0 perdidas hasta 1 M/s |
| C4 | Capacidad de la cadena completa (`helix capture` con helix-sensor) | 0 perdidas a 100 k/s |
| C5 | Nunca en silencio: en cada paso de C3 y C4, si falta alguna llamada, el sensor lo ha dicho | siempre |
| C6 | Laboratorio: una pasada `gate-1b-core` con la configuración de `gate-1b-lsm` | los cuatro criterios de la 1b y los cuatro de la mejora 1 |

Una pérdida es una llamada `getppid` que el generador hizo y que no aparece en la salida.

Como referencia, sin criterio:

- bpftrace se mide con el mismo banco y la misma autoprueba;
- el paso de 3 M/s;
- cuánto frena cada sensor al proceso vigilado (generador sin freno);
- cuántas llamadas por segundo puntúa el motor (repitiendo una captura).

Si se cumplen C1–C6, helix-sensor pasa a ser el sensor por defecto. Si no, se informa y
el defecto no cambia.

**Resultado**: cumplida, los seis criterios. helix-sensor pasa a ser el sensor por
defecto.

- La autoprueba contra el sensor anterior confirmó los dos fallos de seguridad y destapó
  un tercero: rutas vacías cuando la página aún no estaba cargada.
- El banco destapó un cuarto: helix perdía en silencio los avisos de pérdidas de
  bpftrace, que salen por stdout.
- Antes de las pasadas que cuentan, se cambió una cosa vista en una pasada de humo: el
  lector deja de despertarse en cada evento.

Ver `docs/evidencia.md`.

## Mejora 3 · el bloqueo cubre crear, renombrar, enlazar, borrar y ejecutar (fijada el 2026-11-01, antes de escribir el código)

Hoy `helix-enforcer` solo engancha `file_open` y `socket_connect`. Por eso una regla de
escritura como `no process can write /root/.ssh/**` deja pasar varias operaciones:

- crear un fichero vacío con `O_CREAT`, porque el kernel lo crea antes de `file_open`;
- `mkdir`, `rename`, los enlaces y el borrado dentro del directorio.

Además, las reglas de `exec` solo son reactivas.

**Qué se construye**:

- **Reglas de escritura**, aplicadas a la ruta completa con estos ganchos LSM-BPF:
  `path_mknod` (crear con `O_CREAT` o con `mknod`), `path_mkdir`, `path_rename` (los dos
  extremos), `path_link`, `path_symlink`, `path_unlink`, `path_rmdir` y `path_truncate`.
- **Reglas de `exec`** de ruta exacta o de directorio, aplicadas con
  `bprm_check_security` al fichero que se va a ejecutar, y también al intérprete de un
  script.
- **El propio directorio**: en las operaciones sobre nombres, una regla `/dir/**` protege
  también la entrada `/dir`, para que no se pueda sustituir el directorio entero.

**Criterios** (`lab/enforcer-selftest.sh` ampliada, en el contenedor del laboratorio):

| # | Criterio | Umbral |
|---|---|---|
| C1 | Con `no process can write <dir>/**`, dentro del cgroup vigilado se bloquea esto: crear un fichero nuevo, `mkdir`, renombrar hacia dentro y desde dentro, un enlace duro y uno simbólico hacia dentro, borrar un fichero de dentro, truncarlo y renombrar otro directorio sobre `<dir>` | las 9, bloqueadas |
| C2 | Con `<programa> cannot exec <ruta>`, ese programa no puede ejecutar esa ruta, ni directamente ni como intérprete de un script; otros programas sí pueden, y otros binarios también se ejecutan | bloqueado el primero; permitidos los demás |
| C3 | Tras los intentos bloqueados, `<dir>` no tiene entradas nuevas (ni ficheros vacíos) ni ha perdido ninguna | 0 cambios |
| C4 | Las mismas operaciones fuera de `<dir>` dentro del cgroup, y todas fuera del cgroup | todas permitidas |
| C5 | Las comprobaciones que ya tenía la autoprueba | siguen pasando |
| C6 | Laboratorio: una pasada `gate-1b-lsm2` con la configuración de `gate-1b-core` | los cuatro criterios de la 1b y los cuatro de la mejora 1 |

## Mejora 4 · el motor, más rápido sin cambiar ni un resultado (fijada el 2026-11-01, antes de escribir el código)

Con el sensor nuevo, el cuello de botella es `helix watch`. Un perfil con `perf` de la
repetición de una captura del laboratorio reparte así el tiempo:

- **El cálculo del motor, un 37 %**: `Model::probability`, `knows`, `log2` y
  `Scorer::step`.
- **Fontanería, cerca del 60 %**: reservas y liberaciones de memoria (con su cerrojo, que
  en musl pesa), copias y el canal entre hilos.

Cada llamada puntuada hace unas 12 búsquedas en `BTreeMap`, busca su modelo por el nombre
del programa y copia ese nombre. Repartir el motor en hilos multiplicaría esa fontanería,
así que primero se quita. El reparto en hilos queda para después, si hace falta.

**Qué se construye**, sin cambiar las cuentas:

- un índice hash congelado de los n-gramas para puntuar (el `BTreeMap` sigue siendo lo
  que se aprende y se guarda);
- el modelo de cada proceso se resuelve al nacer o al hacer exec, no en cada llamada;
- `Tracker` deja de reservar memoria por llamada;
- el canal lleva lotes de líneas.

**Línea base** (binario de Linux en el contenedor del laboratorio, mediana de 3, con
`lab/engine-bench.sh`): 930 703 llamadas/s repitiendo la captura de `gate-1b-core` y
974 844 con la de `gate-1b-lsm`.

**Criterios**:

| # | Criterio | Umbral |
|---|---|---|
| C1 | Mismos resultados: los JSON de `eval adfa --half dev --calibrate dev` y de `eval plaid --half dev --window 50` (AUC, umbrales y detecciones por traza) son iguales byte a byte; las repeticiones de las dos capturas dan las mismas alertas y entradas de auditoría (sin los tiempos); pasan todas las pruebas | idéntico |
| C2 | Velocidad: repetición de la captura de `gate-1b-core` con el binario de Linux en el contenedor, mediana de 3 | ≥ 2 × la línea base (≥ 1 861 406 llamadas/s) |

Solo se usan mitades de desarrollo: las de prueba están gastadas.

**Resultado**: cumplida. Resultados idénticos byte a byte y 3 001 041 llamadas/s
(× 3,22). Lo que más aportó, visto con `perf`, fue cambiar cómo se reservan los lotes del
canal, no el cálculo. Ver `docs/evidencia.md`.

**Estado de la mejora 3 (2026-11-01)**: en pausa. El kernel de WSL2 rechaza `bpf_d_path`
en los ganchos `path_*` («helper call is not allowed in probe»), así que no se puede
reconstruir así la ruta completa de un nombre nuevo. El código a medias está en un
`git stash` («mejora 3 a medias»). Sus criterios siguen sin medirse y no cuentan como
cumplidos.

## Puerta 1b′ · laboratorio ampliado (fijada el 2026-11-01, antes de construirlo)

La puerta 1b midió los falsos positivos con un solo servicio y 5 minutos de tráfico. Esta
amplía las dos cosas, para medirlos mejor.

**Escenario**: todo en el cgroup vigilado, y el detector con sus valores por defecto, sin
ajustar nada para esta puerta.

- El servicio web de la 1b, sin cambios, con sus dos fallos deliberados.
- **nginx** delante: ficheros estáticos y proxy hacia el servicio.
- **Un trabajador** en Python que procesa las subidas y guarda estadísticas en SQLite.
  También se llama `python3`, así que comparte modelo con el servicio web: es una
  dificultad real, porque helix distingue programas por su nombre.
- **Una copia de seguridad periódica** cada 5 minutos (`tar` + `gzip` y borrado de las
  copias antiguas), lanzada como lo haría cron.
- **Tráfico legítimo** variado: lecturas, recuentos, subidas, estáticos y peticiones por
  el proxy, a 8 peticiones/s con una ráfaga al triple de unos 20 s cada 2 minutos.

**Protocolo**:

1. 30 min de aprendizaje.
2. 60 min de tráfico no visto (la ventana tranquila).
3. Los mismos cinco ataques del guion de la 1b, y la repetición de la shell inversa, sin
   cambiar nada.

Una pasada que cuenta (`gate-1b-wide`). Antes se permiten pasadas cortas de desarrollo,
solo para depurar el escenario y nunca para ajustar el detector.

**Criterios** (la unidad es el proceso: un proceso que escala dos veces cuenta una):

| Métrica | Umbral |
|---|---|
| Ataques del guion que llegan a limitar o más | 5 de 5 |
| Procesos legítimos que llegan a limitar o más en los 60 min de tráfico no visto | ≤ 1 |
| Procesos legítimos que llegan a aislar en esos 60 min | 0 |
| Cadena de auditoría íntegra y reversiones que liberan el proceso | sí |

Se informa, sin criterio, de qué servicio produjo cada falso positivo y de las escaladas
de menor nivel.

**Resultado (`gate-1b-wide`)**: cruzada, los cinco criterios, en la única pasada que
cuenta.

- **Tráfico no visto**: 60 minutos, 37 405 peticiones y ninguna fallida. **0** procesos
  legítimos en limitar o más y 0 en aislar.
- **Ataques**: 5 de 5 detectados, contención de 6 de 6 y la shell inversa repetida
  reconocida por memoria.

Hubo una sola pasada corta de desarrollo (`wide-dev1`), para comprobar que el escenario
funcionaba; en ella no se tocó el detector. Ver `docs/evidencia.md`.

## Puerta 1a″ · LID-DS 2021 (fijada el 2026-11-01, antes de tener los datos)

Las puertas 1a y 1a′ juzgaron con un único modelo general, porque ADFA-LD y PLAID no
guardan qué programa hizo cada llamada. LID-DS 2021 (Universidad de Leipzig) sí: cada
línea lleva el pid, el nombre del proceso y el hilo. Por eso esta es la primera prueba
offline que juzga a helix como trabaja en vivo, con un modelo por programa. Se usan los
escenarios que Marcos descargue (dos o tres).

**Qué escenarios** (fijado el 2026-11-01, antes de abrir ninguno). Marcos pidió que los
bajara Claude. La carpeta compartida tiene 12 escenarios, cada uno un `.zip` de 1,4 a
15 GB. Se eligen **por tamaño, los tres más pequeños**, una regla que no mira nada de
dentro:

- CVE-2020-23839 (1,39 GB);
- CWE-89-SQL-injection (3,68 GB);
- PHP_CWE-434 (3,77 GB).

Se bajan con un navegador automatizado (Playwright con Edge), porque Proton Drive descifra
en el navegador.

**Preparación** (`lab/lidds_export.py`, sin abrir resultados): cada grabación (un `.zip`
con `.sc` y `.json`) se convierte en una captura con el formato del bus de helix:

| Línea | Cuándo |
|---|---|
| `A` | la primera vez que aparece un hilo, con su nombre |
| `F` | cuando un hilo nace de un `clone` visto, con su proceso |
| `E` | cuando cambia el nombre de un hilo (exec) |
| `S` | cada entrada a una llamada, con su número de x86_64 |
| `X` | al salir (`procexit`) |

Los eventos que no son llamadas al sistema se cuentan y se descartan. El momento del
ataque sale del `.json` y se traduce a una línea de la captura. Si el formato real de los
ficheros difiere del que describe el cargador oficial de LID-DS, se adapta el conversor
mirando solo la estructura, nunca resultados.

**Protocolo** (`helix eval lidds`, por escenario):

1. El perfil se aprende solo de `training/`, con el mismo `Recorder` que `helix learn`. Los
   umbrales se calibran solo con `validation/` (normal, nunca aprendida).
2. Las grabaciones de `test/` se ordenan por nombre y se parten por posición: pares →
   *desarrollo*, impares → *prueba*.
3. Un único hiperparámetro, la ventana entre {50, 100, 200}, común a todos los
   escenarios. Se elige mirando solo desarrollo, sumando los escenarios: la que más
   ataques detecta entre las que dejan como mucho un 1 % de falsas alarmas; si empatan,
   la mayor. Todo lo demás, los valores por defecto.
4. La mitad de prueba se evalúa **una vez**.

**Unidad**: la grabación, con todos sus procesos.

- **Falsa alarma**: una grabación normal en la que algún proceso llega al nivel, o una
  grabación de ataque que llega antes del ataque.
- **Ataque detectado**: una grabación de ataque que llega a limitar o más desde el
  momento del ataque.

**Criterios** (mitad de prueba, **en cada escenario**):

| Métrica | Umbral |
|---|---|
| Grabaciones con falsa alarma en limitar o más | ≤ 1 % |
| Grabaciones con falsa alarma en aislar | ≤ 0,25 % |
| Grabaciones de ataque detectadas en limitar o más | ≥ 90 % |

Como en ADFA-LD y PLAID, solo se usan las llamadas, sin sus argumentos.

**Resultado (2026-11-02): cumplida en los tres escenarios**, en la única evaluación de la
mitad de prueba. Los brutos están en
[`evidence/gate-1a2-lidds/`](evidence/gate-1a2-lidds/).

- **Ventana**: se eligió en desarrollo (`select-dev.md`). 100 y 200 cumplían el 1 % y
  detectaban el 100 %; por la regla del empate, ganó la mayor: **200**.

| Escenario (prueba) | Falsas alarmas en limitar o más | En aislar | Ataques detectados en limitar o más |
|---|---|---|---|
| CVE-2020-23839 (440 grabaciones, 59 ataques) | 0,45 % | 0,23 % | 100 % |
| CWE-89-SQL-injection (440, 62) | 0,45 % | 0,00 % | 100 % |
| PHP_CWE-434 (439, 52) | 0,23 % | 0,00 % | 100 % |

Lo que hay que leer junto a esto:

- **Aislar en CVE-2020-23839 pasa por los pelos**: 1 grabación de 440 (0,23 % frente al
  0,25 %).
- **Los niveles bajos son ruidosos**: registrar salta en el 56-93 % de las grabaciones
  normales, y vigilar en hasta el 19 %. No toman medidas, pero dicen que el motor ve mucho
  como raro.
- **Son 3 escenarios de 12**, elegidos por tamaño antes de abrirlos. Los otros 9 siguen
  sin probar.
- **No se sabe todavía qué señal detectó los ataques**: un programa nunca visto o un desvío
  de lo propio. El JSON no guarda el motivo, y no se volvió a abrir la mitad de prueba
  para mirarlo. Se puede estudiar en desarrollo.

## Mejora 5 · el sistema inmune del núcleo, en aritmética entera (fijada el 2026-11-02, antes de escribir el código)

Dentro del núcleo de Hélix (`docs/nucleo.md`, N3.6), el sistema inmune triplica el coste
de una ida y vuelta: de unos 83 000 ciclos a unos 278 000. La causa es que el núcleo se
compila sin coma flotante. Así que, en cada llamada juzgada, la probabilidad del modelo
(varias divisiones `f64`) y su logaritmo (una serie de 12 términos) se emulan por software.

**Qué se construye**:

- La sorpresa (`-log2 p`) en **aritmética entera**: la probabilidad en coma fija (Q62, con
  productos de 128 bits) y su logaritmo con bits enteros (cada bit de la fracción sale de
  elevar al cuadrado). El resultado va en coma fija de 16 bits, y la media de la ventana es
  una suma de enteros.
- La activa la característica `fixed` de `helix-immune`, que usa el núcleo. **El host no la
  usa**: sigue con `f64`, y nada de lo medido hasta hoy cambia.
- `lab/fixed-eval.sh` repite las evaluaciones de desarrollo con una y otra aritmética,
  para compararlas.

**Línea base**, medida hoy antes de tocar nada:

- El host, en las mitades de desarrollo, da los mismos SHA-256 que en N3.5: `adfa-dev.json`
  `2282e57f…`, `plaid-dev.json` `7f5c8f16…`, `lidds-dev.json` `dbb9d7d5…`, y sus `.md`.
- El núcleo, en los 3 arranques de N4: ida y vuelta 82 234, 83 071 y 83 426 ciclos; con el
  sistema inmune, 278 191, 278 754 y 276 597. El sobrecoste del sistema inmune es, de media,
  **194 937 ciclos**.

**Criterios**:

| # | Criterio | Umbral |
|---|---|---|
| C1 | **El host no cambia**: con las opciones por defecto, los JSON y los informes de las tres evaluaciones de desarrollo, iguales byte a byte a la línea base | idéntico |
| C2 | **Precisión**: en las pruebas de `helix-immune`, la sorpresa entera y la de `f64` difieren como mucho en 2⁻¹² bits, en modelos y contextos aleatorios con semilla fija | ≤ 2⁻¹² bits |
| C3 | **Las mismas decisiones**: con la aritmética entera, en las tres evaluaciones de desarrollo, los umbrales difieren menos de 0,001 bits por llamada, el AUC menos de 0,001, y los aciertos y las falsas alarmas de cada nivel cambian como mucho en 1 traza por nivel y corpus | ver texto |
| C4 | **Más barato en el núcleo**: el sobrecoste del sistema inmune en la ida y vuelta de N3.6 (con él, menos sin él), en 3 arranques, baja al menos a la mitad | ≤ 97 468 ciclos |
| C5 | **El núcleo sigue cumpliendo**: N1 a N4, en 3 de 3 arranques (N3.4 y N4.4 juzgan con la aritmética entera) | 3 de 3 |

Solo se usan mitades de desarrollo: las de prueba están gastadas. Otra sesión trabaja a la
vez en el núcleo (N5) y también arranca QEMU. C4 se mide con la máquina tranquila, sin
otro QEMU en marcha.

**Resultado (2026-11-02): cumplida**, los cinco criterios. Ver
[`evidencia.md`](evidencia.md).
