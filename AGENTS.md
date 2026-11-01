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
bash lab/lab.sh <nombre>                        # puerta 1b: laboratorio eBPF en Docker (~14 min)
LEARN_SECS=60 QUIET_SECS=45 ATTACK_SECS=15 bash lab/lab.sh humo    # pasada corta
ENFORCE=0 bash lab/lab.sh reactivo              # sin bloqueo en el kernel (la ley solo reacciona)
helix policy check lab/policy.hx                # qué reglas bloquea el kernel y cuáles son reactivas

# helix-enforcer (C + libbpf, en enforcer/) se compila en Linux contra el BTF del kernel:
docker run --rm -v "$(pwd -W):/src" -w /src/enforcer helix-lab-base make OUT=/src/target/enforcer
# autoprueba del enforcer solo (bloquea dentro del cgroup vigilado, no fuera):
docker run --rm --privileged --cgroupns=private -v "$(pwd -W)/lab:/lab" \
  -v "$(pwd -W)/target/enforcer/helix-enforcer:/usr/local/bin/helix-enforcer:ro" \
  helix-lab-base bash /lab/enforcer-selftest.sh
```

## Cosas que no son obvias

- Las mitades de **prueba** de ADFA-LD y de PLAID ya se usaron (puertas 1a y 1a′): no se
  ajusta nada mirándolas. Para elegir hiperparámetros, solo `--half dev`.
- Los `.npz` de DongTing son pickle: nunca `np.load(allow_pickle=True)`. Usa
  `lab/npz_export.py`, que solo admite las clases de numpy que necesitan, y en sus listas
  el orden es [entrenamiento, validación, prueba normal, ataques], comprobado con ADFA-LD.
- El laboratorio necesita un contenedor `--privileged --cgroupns=private` y tracefs
  montado dentro (`lab/setup-cgroups.sh` lo hace). Sin tracefs, bpftrace dice
  `tracepoint not found` aunque el kernel lo tenga.
- `sha2` necesita `force-soft` para `x86_64-unknown-none` (ya configurado en
  `crates/helix-audit/Cargo.toml`); sin eso, rustc sale con el código 101.
- Las explicaciones y la salida de la CLI están en inglés como el resto del código.
- Los ganchos LSM-BPF son **globales al kernel de WSL2** (lo comparten Docker Desktop y
  las distros). `helix-enforcer` solo actúa sobre los cgroups que recibe; no lo lances
  pasándole el cgroup raíz. Si muere su padre, muere él y se sueltan los enlaces.
- `enforcer/` es GPL-2.0 por exigencia del kernel (los programas LSM-BPF y `bpf_d_path`
  solo admiten licencias compatibles con GPL).
- No edites ficheros con Python `open(p, 'w')` en Windows: escribe CRLF. Usa
  `newline='\n'` o el tool Edit (`check.sh` lo vigila).
- Los ficheros `.sh` y `.py` del laboratorio deben tener finales de línea LF
  (`.gitattributes`); con CRLF fallan dentro del contenedor.
