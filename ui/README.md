# Hélix · shell (prototipo)

El primer paso hacia el «entorno gráfico propio, ligero» del perfil local del whitepaper.
Por ahora corre en un navegador, servido solo en tu máquina, y se conecta en directo al
sistema inmune de la fase 1. Es un experimento fuera del orden de las fases: la puerta 1
sigue sin cruzarse. **No todo funciona todavía**, y la propia interfaz dice qué no.

```bash
python ui/serve.py --run lab/out/gate-1b-wide     # y abre http://127.0.0.1:8090
python ui/serve.py                                # sin conexión con helix
```

## Qué toma del whitepaper

| Principio | En la shell |
|---|---|
| **Agente de sistema**: el usuario pide y el agente lo traduce a un cambio declarativo que el usuario revisa y aprueba | La barra «¿Qué quieres hacer?» (Ctrl+K). Abrir o cerrar una ventana no cambia el sistema y se hace sin más. Todo lo que cambia la composición llega como **propuesta**, con lo que cambia antes → después, y solo se aplica si lo apruebas |
| **La IA asiste, no gobierna** | De momento el agente es de reglas, sin modelo, y lo dice. Con un modelo local entenderá lenguaje natural, pero seguirá proponiendo en lugar de hacer |
| **Explicador**: «¿qué es esto y por qué está aquí?» | El botón `?` de cada ventana, proceso, decisión y aviso |
| **Nada oculto** | La app *Procesos*: qué corre, para qué y quién responde |
| **Reproducible y reversible** | El escritorio entero es `composition.json`. La app *Composición* lo edita, y cada cambio queda en el historial (quién, por qué, antes y después) y se puede deshacer, también como propuesta |
| **Capacidades**: nada tiene permiso salvo que se lo concedas | *Archivos* pide «leer ~/Documentos» antes de abrirse. La concesión, y su retirada, son cambios de la composición, con su historial |
| **Cero telemetría** | La página prohíbe por CSP cualquier petición fuera de su origen: ni fuentes, ni CDN, ni nada. El servidor solo escucha en 127.0.0.1 |

De otros sistemas toma:

- la barra de órdenes de macOS (Spotlight) y el dock;
- de Windows, la barra de tareas y el ajuste de ventanas: arrastrar al borde izquierdo o
  derecho llena esa mitad, arrastrar arriba o hacer doble clic maximiza;
- lo mínimo de GNOME;
- lo declarativo con marcha atrás de NixOS.

## Qué funciona y qué no

| Funciona | No funciona todavía |
|---|---|
| Ventanas (mover, ajustar, maximizar, minimizar, redimensionar), dock y barra arriba o abajo | *Archivos* y *Terminal* son cascarones: no tocan el sistema |
| El agente: abrir y cerrar apps, tema, acento, barra, fijar o quitar apps del dock, «¿qué pasa?» y «¿qué es…?» | Lenguaje natural de verdad (hace falta un modelo local) |
| El explicador, las propuestas, el historial y deshacer | Revertir o tolerar desde la interfaz: hoy es `helix revert <pid> --why …` (R3, una persona con un motivo) |
| El sistema inmune en directo y los avisos cuando algo escala o el kernel bloquea | *Procesos* solo ve los procesos escalados, porque helix no publica todavía la lista completa |

## Ficheros

- `serve.py`: el servidor local. Sirve la shell, la composición (`GET`/`PUT /composition`),
  el historial (`GET /history`) y, con `--run`, el estado de `helix watch` (`GET /state`).
  Es un puente provisional mientras la shell sea una página: la del perfil local hablará
  directamente con el sistema.
- `composition.json`: la composición por defecto. Tus cambios van a
  `composition.local.json` y el historial a `history.local.jsonl`; ninguno de los dos se
  versiona.
- `index.html`, `shell.css`, `shell.js`: la shell, sin dependencias ni nada externo.
