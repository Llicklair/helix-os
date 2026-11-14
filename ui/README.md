# Hélix · escritorio (prototipo)

El primer paso hacia el «entorno gráfico propio, ligero» del perfil local del whitepaper:
un escritorio para personas, con su fondo, iconos, barra de tareas, menú de inicio,
notificaciones, pantalla de bloqueo y apps. Por ahora corre en un navegador, servido solo
en tu máquina, y por debajo está conectado en directo al sistema inmune de la fase 1.

Es un experimento fuera del orden de las fases: la puerta 1 sigue sin cruzarse. **No todo
funciona todavía**, y la propia interfaz dice qué no.

```bash
python ui/serve.py --run lab/out/gate-1b-wide     # y abre http://127.0.0.1:8090
python ui/serve.py                                # sin conexión con el sistema inmune
```

## Qué toma del whitepaper

| Principio | En el escritorio |
|---|---|
| **Agente de sistema**: pides y el agente lo traduce a un cambio declarativo que revisas y apruebas | El buscador del menú de inicio (Ctrl+K). Lo que no cambia nada (abrir una app, preguntar qué pasa) lo hace al momento. Lo que cambia tu sistema llega como **propuesta**, antes → después, y solo se aplica si la apruebas |
| **La IA asiste, no gobierna** | El agente es de reglas, sin modelo todavía, y lo dice. Con un modelo local entenderá lenguaje natural y seguirá proponiendo, no haciendo |
| **Explicador**: «¿qué es esto y por qué está aquí?» | El `?` de cada ventana, cada «¿Por qué?» de Seguridad y de las notificaciones, y el menú contextual del escritorio |
| **Nada oculto** | *Monitor*: qué está abierto o corriendo, para qué y quién responde |
| **Reproducible y reversible** | Todo sale de `composition.json`. Lo que cambias en *Ajustes* se aplica al momento con un «Deshacer», porque ahí decides tú. Todo cambio queda en el historial (*Composición*) y se puede deshacer |
| **Capacidades** | *Archivos* pide permiso para tus documentos antes de abrirse. Se retira en *Ajustes › Privacidad y permisos* |
| **Cero telemetría** | La página prohíbe por CSP cualquier petición fuera de su origen, y los fondos y los iconos están dibujados aquí. El navegador dice «sin conexión, a propósito». El servidor solo escucha en 127.0.0.1 |

De otros sistemas toma:

- **De Windows**: la barra de tareas con bandeja, el menú de inicio con buscador, los
  controles de ventana, el ajuste a media pantalla al arrastrar a un borde y la pantalla de
  bloqueo.
- **De macOS**: la búsqueda como forma principal de hacer cosas (Spotlight) y el centro de
  notificaciones.
- **De GNOME**: poca decoración.
- **De NixOS**: el sistema descrito en un fichero, con marcha atrás.

## Qué funciona y qué no

| Funciona | No funciona todavía |
|---|---|
| Ventanas (mover, media pantalla, maximizar, minimizar, redimensionar), barra de tareas, inicio, notificaciones, bloqueo, menú contextual | El navegador: solo explica por qué no hay red |
| *Archivos*, *Notas* y *Papelera*, sobre un sistema de ficheros de prueba guardado en tu navegador | El sistema de ficheros real |
| *Ajustes*: modo, acento, fondo, barra arriba o abajo, permisos | *Terminal*: es un cascarón |
| *Seguridad*: el sistema inmune en directo, explicado para personas, con los detalles técnicos plegados, y notificaciones cuando algo escala o el kernel bloquea | Revertir o tolerar desde la interfaz: hoy es `helix revert <pid> --why …` (R3: una persona, con un motivo) |
| El agente: abrir y cerrar apps, modo, acento, fondo, barra, anclar y desanclar, «¿qué pasa?», «¿qué es…?» | Lenguaje natural de verdad (hace falta un modelo local) |

## Ficheros

- `serve.py`: el servidor local. Sirve el escritorio, la composición (`GET`/`PUT
  /composition`, y `?default=1` para la de fábrica), el historial (`GET /history`) y, con
  `--run`, el estado de `helix watch` (`GET /state`). Es un puente provisional mientras el
  escritorio sea una página: el del perfil local hablará directamente con el sistema.
- `composition.json`: la composición de fábrica. Tus cambios van a
  `composition.local.json` y el historial a `history.local.jsonl`; ninguno de los dos se
  versiona.
- `index.html`, `shell.css`, `shell.js` (la shell), `apps.js` (las apps), `icons.js` (los
  iconos, dibujados aquí) y `vfs.js` (el sistema de ficheros de prueba). Sin dependencias.
- R2 y S2 (`docs/ampliacion.md`): `serve_network.py` (`/network`) y `serve_system.py` (`/sound`,
  `/time`, `/power`, `/system` y `/processes`), que importa `serve.py`; y en la página
  `network.js`, `sound.js`, `datetime.js`, `power.js`, `system.js` y `system.css`. Se prueban con
  `python ui/test/settings_test.py` (Playwright) y `python ui/test/serve_system_test.py`.
