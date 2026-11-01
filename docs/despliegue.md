# Despliegue fuera del laboratorio · análisis (2026-11-01)

El whitepaper pide que la fase 1 sea «publicable como herramienta libre independiente,
útil desde el primer día». Hoy helix solo funciona dentro del contenedor del laboratorio.
Este documento explica por qué y propone cómo llevarlo a una máquina Linux real, que casi
siempre está gestionada por systemd. Es un análisis: todavía no hay código ni criterios.

## Por qué el laboratorio no sirve tal cual

El laboratorio monta su propia jerarquía de cgroups (`lab/setup-cgroups.sh`):

- mueve **todos** los procesos de la máquina a `/sys/fs/cgroup/system`;
- crea `helix/{watched,limited,quarantine}` bajo la raíz;
- el actuador mueve procesos entre esos cgroups y escribe en sus `cpu.max` y
  `cgroup.freeze`.

Dentro de un contenedor con su propio espacio de nombres de cgroups no molesta a nadie.
En una máquina con systemd rompe sus reglas de delegación
([systemd.io/CGROUP_DELEGATION](https://systemd.io/CGROUP_DELEGATION/)):

- «Never create your own cgroups below arbitrary cgroups systemd manages, i.e cgroups you
  haven't set `Delegate=` in.»
- «Never write to any of the attributes of a cgroup systemd created for you.»
- La delegación solo existe para unidades de servicio y de *scope*: «It's expressly not
  available on slice units.»

Sacar un proceso del cgroup de su servicio deja a systemd con una cuenta equivocada de esa
unidad. No hay una forma limpia de que helix tenga cgroups propios donde meter los
procesos de otros servicios.

## Propuesta: que las medidas las aplique systemd

systemd ya ofrece, para cualquier unidad, las dos medidas que helix necesita, y lo hace
con el mismo mecanismo del kernel:

| helix | systemd |
|---|---|
| vigilar | los cgroups de las unidades elegidas (`--units nginx.service,app.service`): el sensor y el enforcer reciben sus ids, como ahora reciben los del laboratorio |
| limitar | `systemctl set-property --runtime <unidad> CPUQuota=10%` |
| aislar | primero las pruebas de `/proc` (R5), y después `systemctl freeze <unidad>` (el congelador de cgroups v2) |
| revertir | `systemctl thaw <unidad>` y quitar el límite (`CPUQuota=`) |

Lo que cambia, dicho de frente:

- **La granularidad pasa del proceso a la unidad.** Un proceso comprometido dentro de un
  servicio congela el servicio entero. En el laboratorio ya pasaba en la práctica: tras
  cada ataque, el operador tenía que liberar el servicio. Pero en una máquina real cuesta
  disponibilidad, y hay que decirlo.
- **La herencia viene gratis.** Los hijos de un servicio están en su mismo cgroup, así que
  la medida los alcanza por construcción (R5).
- **Una unidad que se reinicia cambia de cgroup**, y con él de id. helix tendría que
  volver a resolver los ids y pasárselos en marcha al sensor y al enforcer. Hoy los
  cargadores solo los reciben al arrancar.
- **helix corre como su propia unidad** (`helix.service`), fuera de las vigiladas, así que
  no se observa a sí mismo.

## Qué habría que construir

1. Un actuador `systemd` junto al actual (`crates/helix/src/actuator.rs` ya tiene el rasgo
   `Actuator`). La unidad de un proceso sale de `/proc/<pid>/cgroup`
   (`0::/system.slice/nginx.service`).
2. `--units` en `capture` y `watch`, para vigilar unidades en lugar de la jerarquía del
   laboratorio. Eso supone pasar de tres ids fijos a una lista.
3. Que el sensor y el enforcer acepten ids nuevos en marcha, para las unidades que se
   reinician.
4. `helix.service`, un guion de instalación y una guía: compilar `sensor/` y `enforcer/`
   contra el BTF de la máquina, `capture` → `learn` → `watch`.
5. Una prueba: un contenedor con systemd como PID 1, el servicio del laboratorio como
   unidad y los mismos ataques, con criterios fijados antes, como en las demás puertas.

El bloqueo en el kernel (enforcer) no cambia: ya filtra por ids de cgroup y bloquea antes
de la llamada, sin mover nada.
