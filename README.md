# Hélix OS

**Un sistema operativo libre, unificado e inmune.** La visión completa está en el
[whitepaper](docs/whitepaper.pdf): microkernel en Rust con seguridad por capacidades,
cero telemetría y un sistema inmune en dos capas, una **innata** (reglas deterministas) y
otra **adaptativa** (una IA que aprende lo propio de cada máquina y *solo puede
endurecer, nunca conceder*).

Este repositorio empieza por donde dice la hoja de ruta: **fase 1, el sistema inmune
sobre Linux con eBPF**, antes de escribir un núcleo. El motor ya está escrito para
portarse (`no_std`) al núcleo propio de la fase 3.

> **Estado (2026-11-01)**: fase 1 construida y medida contra criterios fijados antes de
> medir ([`docs/fase1.md`](docs/fase1.md)). Resultados en
> [`docs/evidencia.md`](docs/evidencia.md):
> - Puerta 1a (ADFA-LD, ataques reales grabados): **no cruzada**. Detecta el 100 % de
>   los ataques, pero los falsos positivos quedan en el 1,05–1,19 % frente al ≤ 1 % pedido.
> - Puerta 1b (laboratorio eBPF en vivo): **cruzada en el segundo intento**. Detecta los 5
>   ataques reales con 0 falsos positivos en 300 s de tráfico legítimo no visto, y
>   contiene de verdad 4 de 6 (la ley llega tarde al traversal y a la persistencia).
>
> **La puerta 1 no está cruzada.** Siguiente paso: que la ley bloquee antes de la llamada
> con LSM-BPF.

## Qué hay

| Pieza | Qué hace |
|---|---|
| [`crates/helix-immune`](crates/helix-immune) | El motor inmune (`no_std`). Aprende lo propio de cada programa como un modelo de lenguaje de n-gramas de llamadas al sistema (Witten-Bell) y mide en bits cuánto se aparta cada proceso. Responde por grados: registrar → vigilar → limitar → aislar, con evidencia sostenida. Además tiene memoria inmunológica (reconoce al instante una amenaza ya confirmada), tolerancia (una persona confirma que algo era legítimo y pasa a ser propio) y una explicación legible de cada decisión. |
| [`crates/helix-policy`](crates/helix-policy) | La ley (`no_std`): reglas legibles como `no process can read /etc/shadow`, deterministas y nunca aprendidas. |
| [`crates/helix-audit`](crates/helix-audit) | Registro de auditoría encadenado con SHA-256 (`no_std`): editar, borrar o reordenar una entrada rompe la cadena. |
| [`crates/helix`](crates/helix) | El binario. Sensor eBPF (bpftrace), actuadores con cgroup v2 (limitar CPU, congelar en cuarentena guardando pruebas), `capture`/`learn`/`watch`, órdenes de personas (`revert`, `tolerate`, `confirm`) y la evaluación. |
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

# Puerta 1b: el sistema inmune en vivo, con eBPF, contra ataques reales (~13 min)
bash lab/lab.sh mi-pasada                  # resultados en lab/out/mi-pasada/gate.md
```

En una máquina Linux, fuera del laboratorio:

```bash
helix capture --out normal.log --seconds 600       # actividad normal
helix learn --events normal.log --out state.json   # aprende y calibra
helix watch --state state.json --policy policy.hx --control /run/helix
helix revert <pid> --why "falso positivo: copia de seguridad nocturna"
```

## Límites, dichos de frente

- **La ley reacciona; todavía no bloquea.** Una regla rota se detecta al entrar en la
  llamada y el proceso se congela milisegundos después, pero esa llamada ya se ejecutó.
  En el laboratorio, el traversal y la persistencia se detectan y la medida llega tarde
  (ver la contención en la evidencia). El kernel tiene LSM-BPF activo, así que se puede
  bloquear antes: es el siguiente paso.
- **Las acciones de vida muy corta escapan a la medida.** Si el proceso ya terminó cuando
  llega la decisión, solo queda la auditoría.
- **El sensor es bpftrace**, imprimiendo una línea por llamada. Sirve para un servicio,
  no para toda una máquina con carga alta. El paso siguiente es un programa CO-RE propio
  con un búfer en anillo.
- **ADFA-LD es de 2013 y su mitad de prueba ya está gastada**: no se puede reajustar nada
  mirándola.
- **El laboratorio es sintético**: un servicio, tráfico generado y ataques con guion.
- **Licencia sin decidir** (el whitepaper propone GPLv3 o MPL 2.0 para el núcleo).

## Mapa

- [`docs/whitepaper.pdf`](docs/whitepaper.pdf): la visión.
- [`docs/fase1.md`](docs/fase1.md): qué es la fase 1 y su puerta, fijada antes de medir.
- [`docs/evidencia.md`](docs/evidencia.md): lo medido, incluido lo que no salió.
- [`ARCHITECTURE.md`](ARCHITECTURE.md): reglas R1–R10 y decisiones.
- [`AGENTS.md`](AGENTS.md): comandos y trampas, para quien (o lo que) trabaje aquí.
