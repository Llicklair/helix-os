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
