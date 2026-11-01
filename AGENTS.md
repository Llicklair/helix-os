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
bash lab/lab.sh <nombre>                        # puerta 1b: laboratorio eBPF en Docker (~13 min)
LEARN_SECS=60 QUIET_SECS=45 ATTACK_SECS=15 bash lab/lab.sh humo    # pasada corta
```

## Cosas que no son obvias

- La mitad de **prueba** de ADFA-LD ya se usó (puerta 1a): no se ajusta nada mirándola.
  Para elegir hiperparámetros, solo `--half dev`, `adfa-sweep` y `adfa-explore`.
- El laboratorio necesita un contenedor `--privileged --cgroupns=private` y tracefs
  montado dentro (`lab/setup-cgroups.sh` lo hace). Sin tracefs, bpftrace dice
  `tracepoint not found` aunque el kernel lo tenga.
- `sha2` necesita `force-soft` para `x86_64-unknown-none` (ya configurado en
  `crates/helix-audit/Cargo.toml`); sin eso, rustc sale con el código 101.
- Las explicaciones y la salida de la CLI están en inglés como el resto del código.
- Los ficheros `.sh` y `.py` del laboratorio deben tener finales de línea LF
  (`.gitattributes`); con CRLF fallan dentro del contenedor.
