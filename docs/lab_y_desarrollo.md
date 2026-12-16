# Laboratorio, Flujo de Desarrollo, CI y Releases

> **Para quién es:** desarrolladores, integradores y agentes que compilan, despliegan cambios en pruebas o publican releases (`v0.1.14`).
> **Reglas completas:** [Contrato `AGENTS.md`](../AGENTS.md).

---

## 1. Preparar el entorno de desarrollo (Debian 13)

Requiere **Rust >= 1.80** (`rustfmt` y `clippy`), `bats`, `shellcheck`, `python3`, `sqlite3`, `pkg-config`, `build-essential` y opcionalmente `nodejs` (`node --check`).

```bash
# Permisos compartidos en /opt/dev/nas_debian (si trabajan varios usuarios del grupo devs)
git config core.sharedRepository group
sudo chgrp -R devs /opt/dev/nas_debian
sudo chmod -R g+rwX /opt/dev/nas_debian
find /opt/dev/nas_debian -type d -exec sudo chmod g+s {} +
```

---

## 2. Trabajo en paralelo sin pisarse (`git worktree` y `/srv/...`)

> [!IMPORTANT]
> En Debian 13 `/tmp` vive en RAM (`tmpfs`). **Nunca** pongas `CARGO_TARGET_DIR` ni temporales pesados en `/tmp` ni en `/`: usa siempre una ruta en disco secundario (p. ej. `/srv/cargo-target`).

![Entorno de Laboratorio Multi-Agente con Git Worktrees](./assets/entorno_lab_worktrees.svg)

```bash
cd /opt/dev/nas_debian
git fetch origin
git worktree add ../nas_debian-mi-tarea -b feat/mi-tarea origin/main

export CARGO_TARGET_DIR=/srv/cargo-target-mi-tarea
export TMPDIR=/srv/cargo-target-mi-tarea/tmp
mkdir -p "$TMPDIR"
cd ../nas_debian-mi-tarea
```

**Reglas clave al desarrollar:**
* **1 archivo = 1 commit atómico** con mensaje en español (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`, sin firma GPG).
* **Tests seguros:** `cargo test` y `bats` nunca deben reiniciar `nas-web`/`smbd`/`nmbd`, mutar `/srv/nas`/`/etc` ni consultar internet (`?local=1`). Toda carpeta temporal de test se limpia con guard RAII (`Drop`).
* **Sin supresiones de CI:** prohibido `# shellcheck disable` o relajar aserciones.

---

## 3. Despliegue local y orquestación remota (`nasctl`)

### 3.1 Compilar e instalar en vivo (`deploy_local.sh`)

Como todo HTML/CSS/JS/SVG va incrustado en el binario `nas-web`, editar archivos del repo no cambia el panel activo hasta recompilar:

```bash
# Compila e instala nas-web (o todos los binarios con --all) y reinicia el servicio.
# Si se llama con sudo, compila como $SUDO_USER para no dejar root-owned artifacts.
# Calcula CARGO_BUILD_JOBS adaptativo (nice/ionice) y falla con exit 1 si /healthz cae.
CARGO_TARGET_DIR=/srv/cargo-target TMPDIR=/srv/cargo-target/tmp ./scripts/deploy_local.sh --all
```

Tras reiniciar `nas-web`, recarga el navegador con **`Ctrl + Shift + R`** (`app.js` tiene `Cache-Control: max-age=300`).

### 3.2 Flota remota con `nasctl`

`nasctl` ejecuta acciones por SSH sobre varios servidores leyendo el inventario en orden de precedencia: **`--inventory <ruta>` → `$NAS_INVENTORY` → `./inventory.yaml`**, con concurrencia acotada por `ResourceBudget` (`--concurrency <N>`).

---

## 4. Las 5 puertas CI obligatorias (antes de `merge`/`push`)

Las mismas comprobaciones que ejecuta `.github/workflows/ci.yml`:

```bash
export CARGO_TARGET_DIR=/srv/cargo-target
export TMPDIR=/srv/cargo-target/tmp

# 1. Bash y seguridad (incluye crates y wrappers packaging/nas-*)
find src scripts packaging -type f -name "*.sh" -print0 | xargs -0 -n1 bash -n && bash -n install.sh
find src scripts packaging -type f -name "*.sh" -print0 | xargs -0 shellcheck -x
shellcheck -x install.sh packaging/nas-{accounts,backup-manage,samba-apply,share-acl,share-dir,storage-apply,terminal}
! grep -RIn --exclude-dir=legacy --exclude-dir=tests --include="*.py" --include="*.sh" --include="*.rs" "StrictHostKeyChecking=no" src install.sh scripts crates packaging
! grep -FIn "StrictHostKeyChecking=no" packaging/nas-{accounts,backup-manage,samba-apply,share-acl,share-dir,storage-apply,terminal}

# 2. Suite BATS
PATH="$PATH:/usr/sbin" bats --print-output-on-failure tests/*.bats

# 3. Sintaxis JavaScript (29 módulos propios; en hosts sin node se valida en CI)
find crates/nas-web/assets/js -type f -name "*.js" -print0 | xargs -0 -n1 node --check

# 4. Suite Rust estricta
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

# 5. Empaquetado, paridad UI y auditoría estática
bash packaging/verify.sh
python3 scripts/parity_extract.py --check
python3 scripts/qa_ui_audit.py --static
```

---

## 5. Ciclo de releases (`Ed25519`) y actualización A/B

![Ciclo de Release Firmado Ed25519 y Actualización Atómica A/B](./assets/ciclo_release_y_actualizacion.svg)

### 5.1 Qué hace `.github/workflows/release.yml` al subir un tag `vX.Y.Z`

1. Valida que la versión del tag coincide exactamente con `Cargo.toml`.
2. Ejecuta **todas las puertas CI** (Bash, BATS, JS, Rust `fmt`/`clippy`/`test`, `--release --locked`, `verify.sh`, paridad).
3. Deriva la clave pública `packaging/release.pub` desde `secrets.NAS_RELEASE_KEY` (`./target/release/nas update pubkey`).
4. Ejecuta [`scripts/package.sh`](../scripts/package.sh) (haciendo staging en `$OUT_DIR`, nunca en `/tmp`) para generar `nas_debian-X.Y.Z.tar.gz`, `.sha256` y `nas-X.Y.Z.json`.
5. Firma `nas-X.Y.Z.json` con `Ed25519` (`update sign` sobre `version|commit|artifact|sha256|published_at`), verifica con `update verify` y publica los artefactos en GitHub Releases.

### 5.2 Actualización y rollback A/B en producción

```bash
# Consultar versión remota
sudo nas update check

# Actualizar al siguiente slot A/B (detecta --previous automáticamente, asegura dependencias
# base, repara runners y lanza backup deduplicate --migration si aplica)
sudo nas update apply --yes

# Volver al slot anterior si hace falta
sudo nas update rollback --yes
```
