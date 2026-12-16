#!/bin/bash
# ==============================================================================
# Motor de Auto-Actualización desde GitHub
# ==============================================================================
# Shim de retrocompatibilidad hacia la plataforma nativa Rust:
# Redirige la invocación directa a `/usr/local/bin/nas update "$@"`.
# Conserva las funciones de utilería y ganchos cuando se importa con source.
# ==============================================================================

# Nota: no se usa `set -e` porque este archivo se importa con `source` en el
# asistente TUI. Los errores se manejan de forma explícita en cada paso.

LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" && pwd)"
# shellcheck source=src/lib/colors.sh
source "$LIB_DIR/colors.sh" 2>/dev/null || true

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# Origen y rama esperados. Pueden sobrescribirse mediante variables de entorno
# para entornos con forks propios (NAS_UPDATE_REPO / NAS_UPDATE_BRANCH).
EXPECTED_REPO="${NAS_UPDATE_REPO:-ftole/nas_debian}"
EXPECTED_BRANCH="${NAS_UPDATE_BRANCH:-main}"

# Huella GPG del firmante de confianza para tags firmados (40 hex, sin espacios).
# Vacío = sin verificación criptográfica (se advierte y se pide confirmación).
NAS_UPDATE_SIGNER="${NAS_UPDATE_SIGNER:-}"

# Exigir que la actualización provenga de un tag firmado (recomendado en producción).
# Por defecto es "true". Se desactiva únicamente si se define NAS_ALLOW_UNSIGNED_UPDATES=true.
if [ "${NAS_ALLOW_UNSIGNED_UPDATES:-false}" = "true" ] || [ "${NAS_ALLOW_UNSIGNED_UPDATES:-0}" = "1" ]; then
    NAS_REQUIRE_SIGNED_TAGS="${NAS_REQUIRE_SIGNED_TAGS:-false}"
else
    NAS_REQUIRE_SIGNED_TAGS="${NAS_REQUIRE_SIGNED_TAGS:-true}"
fi

# Normaliza la URL del remoto a la forma "propietario/repositorio" validando
# estrictamente que el host sea github.com (HTTPS o SSH).
_normalizar_remoto() {
    local url="$1" repo=""
    if [[ "$url" == "https://github.com/"* ]]; then
        repo="${url#https://github.com/}"
    elif [[ "$url" == "git@github.com:"* ]]; then
        repo="${url#git@github.com:}"
    elif [[ "$url" == "ssh://git@github.com/"* ]]; then
        repo="${url#ssh://git@github.com/}"
    else
        return 1
    fi
    repo="${repo%.git}"
    if [[ "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]]; then
        printf '%s\n' "$repo"
        return 0
    fi
    return 1
}

# Muestra un aviso respetando el contexto TUI o consola.
_aviso() {
    local msg="$1"
    if [ -t 0 ] && command -v whiptail &>/dev/null; then
        whiptail --title "${APP_TITLE:-Actualizador NAS}" --ok-button "< Aceptar >" --msgbox "$msg" 12 70
    else
        echo -e "${C_YELLOW}[!] $msg${C_RESET}"
    fi
}

# Valida la sintaxis de todos los scripts Bash del proyecto. Devuelve 0 si
# todos son válidos y un código distinto de cero si alguno falla.
_validar_sintaxis() {
    local f
    local -i fallos
    fallos=0
    while IFS= read -r f; do
        if ! bash -n "$f" 2>/dev/null; then
            echo "  [X] Error de sintaxis en: $f"
            fallos+=1
        fi
    done < <(find "$PROJECT_ROOT" -type f -name "*.sh" -print)
    [ "$fallos" -eq 0 ]
}

# Verifica la firma GPG de un tag y que el firmante coincida con el esperado.
# Usa la salida de estado (--raw) para no depender del texto humano de GPG.
# Devuelve 0 si la firma es válida y confiable.
_verificar_firma_tag() {
    local tag="$1" esperado="$2" salida fp
    if ! salida=$(git verify-tag --raw "$tag" 2>&1); then
        return 1
    fi
    fp=$(echo "$salida" | awk '/^\[GNUPG:\] VALIDSIG /{print $3; exit}')
    if [ -z "$fp" ]; then
        return 1
    fi
    if [ -n "$esperado" ]; then
        local esperado_norm fp_norm
        esperado_norm=$(printf '%s' "$esperado" | tr -d ' ' | tr '[:lower:]' '[:upper:]')
        fp_norm=$(printf '%s' "$fp" | tr -d ' ' | tr '[:lower:]' '[:upper:]')
        if [ "$fp_norm" != "$esperado_norm" ] && [ "${fp_norm: -16}" != "$esperado_norm" ] && [ "$fp_norm" != "${esperado_norm: -16}" ]; then
            return 1
        fi
    fi
    return 0
}

# Devuelve la tag firmada mas reciente (esquema vMAJOR.MINOR.PATCH) alcanzable
# desde la referencia dada. Imprime la tag o devuelve 1 si no hay ninguna valida.
seleccionar_tag_firmada() {
    local esperado="$1" ref="$2" tag
    while IFS= read -r tag; do
        [ -z "$tag" ] && continue
        [[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || continue
        git merge-base --is-ancestor "$tag" "$ref" 2>/dev/null || continue
        if _verificar_firma_tag "$tag" "$esperado"; then
            printf '%s\n' "$tag"
            return 0
        fi
    done < <(git tag --sort=-version:refname 2>/dev/null)
    return 1
}

# Ejecuta tareas de post-actualización no destructivas:
# 1. Instala paquetes base faltantes (tmux, lvm2).
# 2. Re-despliega o actualiza /usr/local/sbin/nas-terminal (0755 root:root).
# 3. Sincroniza /etc/sudoers.d/nas-web si la plantilla cambió, validando con visudo.
_hook_post_actualizacion() {
    local paquetes_faltantes=()
    if ! command -v tmux >/dev/null 2>&1; then
        paquetes_faltantes+=("tmux")
    fi
    if ! command -v lvs >/dev/null 2>&1 && ! dpkg -s lvm2 >/dev/null 2>&1; then
        paquetes_faltantes+=("lvm2")
    fi

    if [ ${#paquetes_faltantes[@]} -gt 0 ]; then
        if [ "${EUID:-$(id -u)}" -eq 0 ] && command -v apt-get >/dev/null 2>&1; then
            echo -e " [•] Instalando paquetes base requeridos (${paquetes_faltantes[*]})..."
            DEBIAN_FRONTEND=noninteractive apt-get update -qq >/dev/null 2>&1 || true
            DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "${paquetes_faltantes[@]}" >/dev/null 2>&1 || true
        fi
    fi

    if [ -n "${NAS_TERMINAL_DEST:-}" ]; then
        local term_dest="$NAS_TERMINAL_DEST"
        if [ -f "$PROJECT_ROOT/src/core/deploy.sh" ] && grep -q 'NAS_TERM_EOF' "$PROJECT_ROOT/src/core/deploy.sh" 2>/dev/null; then
            local tmp_term
            tmp_term="$(mktemp)" || return 1
            if awk '
                /^cat << '\''NAS_TERM_EOF'\'' > \/usr\/local\/sbin\/nas-terminal$/ { capture=1; next }
                capture && /^NAS_TERM_EOF$/ { capture=0; exit }
                capture { print }
            ' "$PROJECT_ROOT/src/core/deploy.sh" > "$tmp_term" 2>/dev/null && [ -s "$tmp_term" ]; then
                if [ "${EUID:-$(id -u)}" -eq 0 ] || [ -w "$(dirname "$term_dest")" ]; then
                    mkdir -p "$(dirname "$term_dest")" 2>/dev/null || true
                    cp -f "$tmp_term" "$term_dest" 2>/dev/null || true
                    chmod 0755 "$term_dest" 2>/dev/null || true
                    chown root:root "$term_dest" 2>/dev/null || true
                fi
            fi
            rm -f "$tmp_term" 2>/dev/null || true
        fi
    elif [ "${EUID:-$(id -u)}" -eq 0 ] && [ -d "$PROJECT_ROOT/packaging" ]; then
        for helper in nas-samba-apply nas-share-dir nas-share-acl nas-accounts nas-backup-manage nas-terminal nas-storage-apply; do
            if [ -f "$PROJECT_ROOT/packaging/$helper" ]; then
                install -m 0755 -o root -g root "$PROJECT_ROOT/packaging/$helper" "/usr/local/sbin/$helper" 2>/dev/null || true
            fi
        done
    fi

    if [ -n "${NAS_CAPTURE_DEST:-}" ] && [ -f "$PROJECT_ROOT/src/core/deploy.sh" ] && grep -q 'NAS_CAPTURE_EOF' "$PROJECT_ROOT/src/core/deploy.sh" 2>/dev/null; then
        local cap_dest="$NAS_CAPTURE_DEST" tmp_cap
        tmp_cap="$(mktemp)" || return 1
        if awk '
            /^cat << '\''NAS_CAPTURE_EOF'\'' > \/usr\/local\/bin\/nas-terminal-capture$/ { capture=1; next }
            capture && /^NAS_CAPTURE_EOF$/ { capture=0; exit }
            capture { print }
        ' "$PROJECT_ROOT/src/core/deploy.sh" > "$tmp_cap" 2>/dev/null && [ -s "$tmp_cap" ]; then
            if [ "${EUID:-$(id -u)}" -eq 0 ] || [ -w "$(dirname "$cap_dest")" ]; then
                mkdir -p "$(dirname "$cap_dest")" 2>/dev/null || true
                cp -f "$tmp_cap" "$cap_dest" 2>/dev/null || true
                chmod 0755 "$cap_dest" 2>/dev/null || true
                chown root:root "$cap_dest" 2>/dev/null || true
            fi
        fi
        rm -f "$tmp_cap" 2>/dev/null || true
    fi

    if [ -n "${NAS_CHPASSWD_DEST:-}" ] && [ -f "$PROJECT_ROOT/src/core/deploy.sh" ] && grep -q 'NAS_CHPASSWD_EOF' "$PROJECT_ROOT/src/core/deploy.sh" 2>/dev/null; then
        local chp_dest="$NAS_CHPASSWD_DEST" tmp_chp
        tmp_chp="$(mktemp)" || return 1
        if awk '
            /^cat << '\''NAS_CHPASSWD_EOF'\'' > \/usr\/local\/sbin\/nas-chpasswd$/ { capture=1; next }
            capture && /^NAS_CHPASSWD_EOF$/ { capture=0; exit }
            capture { print }
        ' "$PROJECT_ROOT/src/core/deploy.sh" > "$tmp_chp" 2>/dev/null && [ -s "$tmp_chp" ]; then
            if [ "${EUID:-$(id -u)}" -eq 0 ] || [ -w "$(dirname "$chp_dest")" ]; then
                mkdir -p "$(dirname "$chp_dest")" 2>/dev/null || true
                cp -f "$tmp_chp" "$chp_dest" 2>/dev/null || true
                chmod 0755 "$chp_dest" 2>/dev/null || true
                chown root:root "$chp_dest" 2>/dev/null || true
            fi
        fi
        rm -f "$tmp_chp" 2>/dev/null || true
    fi

    if [ -n "${NAS_GECOS_DEST:-}" ] && [ -f "$PROJECT_ROOT/src/core/deploy.sh" ] && grep -q 'NAS_GECOS_EOF' "$PROJECT_ROOT/src/core/deploy.sh" 2>/dev/null; then
        local gecos_dest="$NAS_GECOS_DEST" tmp_gecos
        tmp_gecos="$(mktemp)" || return 1
        if awk '
            /^cat << '\''NAS_GECOS_EOF'\'' > \/usr\/local\/sbin\/nas-user-gecos$/ { capture=1; next }
            capture && /^NAS_GECOS_EOF$/ { capture=0; exit }
            capture { print }
        ' "$PROJECT_ROOT/src/core/deploy.sh" > "$tmp_gecos" 2>/dev/null && [ -s "$tmp_gecos" ]; then
            if [ "${EUID:-$(id -u)}" -eq 0 ] || [ -w "$(dirname "$gecos_dest")" ]; then
                mkdir -p "$(dirname "$gecos_dest")" 2>/dev/null || true
                cp -f "$tmp_gecos" "$gecos_dest" 2>/dev/null || true
                chmod 0755 "$gecos_dest" 2>/dev/null || true
                chown root:root "$gecos_dest" 2>/dev/null || true
            fi
        fi
        rm -f "$tmp_gecos" 2>/dev/null || true
    fi

    if [ -n "${NAS_ADMIN_MANAGE_DEST:-}" ] && [ -f "$PROJECT_ROOT/src/core/deploy.sh" ] && grep -q 'NAS_ADMIN_MANAGE_EOF' "$PROJECT_ROOT/src/core/deploy.sh" 2>/dev/null; then
        local admin_dest="$NAS_ADMIN_MANAGE_DEST" tmp_admin
        tmp_admin="$(mktemp)" || return 1
        if awk '
            /^cat << '\''NAS_ADMIN_MANAGE_EOF'\'' > \/usr\/local\/sbin\/nas-admin-manage$/ { capture=1; next }
            capture && /^NAS_ADMIN_MANAGE_EOF$/ { capture=0; exit }
            capture { print }
        ' "$PROJECT_ROOT/src/core/deploy.sh" > "$tmp_admin" 2>/dev/null && [ -s "$tmp_admin" ]; then
            if [ "${EUID:-$(id -u)}" -eq 0 ] || [ -w "$(dirname "$admin_dest")" ]; then
                mkdir -p "$(dirname "$admin_dest")" 2>/dev/null || true
                cp -f "$tmp_admin" "$admin_dest" 2>/dev/null || true
                chmod 0750 "$admin_dest" 2>/dev/null || true
                chown root:root "$admin_dest" 2>/dev/null || true
            fi
        fi
        rm -f "$tmp_admin" 2>/dev/null || true
    fi

    if [ "${EUID:-$(id -u)}" -eq 0 ]; then
        if id -u nas-web >/dev/null 2>&1; then
            install -d -m 0750 -o nas-web -g nas-web /var/lib/nas 2>/dev/null || true
            install -d -m 2770 -o root -g nas-web /var/lib/nas/staging 2>/dev/null || true
            install -d -m 2770 -o nas-web -g nas-web /var/lib/nas/audit 2>/dev/null || true
            chown nas-web:nas-web /var/lib/nas/nas.sqlite* 2>/dev/null || true
            chmod 0640 /var/lib/nas/nas.sqlite* 2>/dev/null || true
        fi
    fi

    if [ -n "${NAS_SUDOERS_DEST:-}" ] || [ -n "${NAS_SUDOERS_DIR:-}" ]; then
        local sudoers_dir="${NAS_SUDOERS_DIR:-/etc/sudoers.d}"
        local sudoers_dest="${NAS_SUDOERS_DEST:-$sudoers_dir/nas-web}"
        if [ -f "$PROJECT_ROOT/src/core/deploy.sh" ] && [ -d "$sudoers_dir" ]; then
            local php_ver tmp_sudoers
            php_ver=$(php -r 'echo PHP_MAJOR_VERSION.".".PHP_MINOR_VERSION;' 2>/dev/null || echo "8.4")
            tmp_sudoers="$(mktemp)" || return 1
            if awk '
                /^cat << SUDOERS_EOF > \/etc\/sudoers\.d\/nas-web$/ { capture=1; next }
                capture && /^SUDOERS_EOF$/ { capture=0; exit }
                capture { print }
            ' "$PROJECT_ROOT/src/core/deploy.sh" > "$tmp_sudoers" 2>/dev/null && [ -s "$tmp_sudoers" ]; then
                sed -i -e "s/\${PHP_VER}/$php_ver/g" -e 's/\\\\/\\/g' "$tmp_sudoers" 2>/dev/null || true
                local valido=1
                if command -v visudo >/dev/null 2>&1; then
                    local visudo_err
                    if ! visudo_err=$(visudo -c -f "$tmp_sudoers" 2>&1); then
                        if echo "$visudo_err" | grep -q "regular expressions are not supported"; then
                            valido=1
                        else
                            valido=0
                        fi
                    fi
                fi
                if [ "$valido" -eq 1 ]; then
                    if [ ! -f "$sudoers_dest" ] || ! cmp -s "$tmp_sudoers" "$sudoers_dest" 2>/dev/null; then
                        if [ "${EUID:-$(id -u)}" -eq 0 ] || [ -w "$sudoers_dir" ]; then
                            mkdir -p "$sudoers_dir" 2>/dev/null || true
                            cp -f "$tmp_sudoers" "$sudoers_dest" 2>/dev/null || true
                            chmod 0440 "$sudoers_dest" 2>/dev/null || true
                            chown root:root "$sudoers_dest" 2>/dev/null || true
                        fi
                    fi
                fi
            fi
            rm -f "$tmp_sudoers" 2>/dev/null || true
        fi
    fi

    # 4. Recompilar e instalar la plataforma Rust y sincronizar packaging/install.sh
    export PATH="/root/.cargo/bin:$PATH"
    if [ "${EUID:-$(id -u)}" -eq 0 ] && [ -f "$PROJECT_ROOT/Cargo.toml" ]; then
        local upd_jobs="${CARGO_BUILD_JOBS:-}"
        if [ -z "$upd_jobs" ]; then
            local upd_cpus upd_avail upd_mem_jobs upd_cpu_jobs
            upd_cpus="$(nproc 2>/dev/null || echo 1)"
            upd_avail="$(awk '/MemAvailable:/ {printf "%d", $2/1024; found=1} END {if (!found) print 2048}' /proc/meminfo 2>/dev/null || echo 2048)"
            upd_mem_jobs=$(( upd_avail / 1536 ))
            [ "$upd_mem_jobs" -lt 1 ] && upd_mem_jobs=1
            if [ "$upd_cpus" -gt 2 ]; then
                upd_cpu_jobs=$(( upd_cpus - 1 ))
            else
                upd_cpu_jobs=1
            fi
            upd_jobs="$upd_cpu_jobs"
            [ "$upd_mem_jobs" -lt "$upd_jobs" ] && upd_jobs="$upd_mem_jobs"
            [ "$upd_jobs" -lt 1 ] && upd_jobs=1
        fi
        local upd_target_dir="${CARGO_TARGET_DIR:-}"
        if [ -z "$upd_target_dir" ]; then
            if command -v mountpoint >/dev/null 2>&1 && mountpoint -q /srv/nas 2>/dev/null; then
                upd_target_dir="/srv/nas/.nas_staging/cargo-target"
            else
                upd_target_dir="/var/tmp/nas-cargo-target"
            fi
        fi
        local upd_tmp_dir="$upd_target_dir/tmp"
        install -d -m 0755 "$upd_target_dir" "$upd_tmp_dir" 2>/dev/null || true
        local repo_owner build_ok=0
        repo_owner="$(stat -c '%U' "$PROJECT_ROOT/Cargo.toml" 2>/dev/null || echo root)"
        if [ "$repo_owner" != "root" ] && [ -n "$repo_owner" ] && id -u "$repo_owner" >/dev/null 2>&1; then
            chown -R "$repo_owner" "$upd_target_dir" 2>/dev/null || true
            local owner_path="/home/$repo_owner/.cargo/bin:/usr/local/cargo/bin:$PATH"
            if command -v ionice >/dev/null 2>&1; then
                ( cd "$PROJECT_ROOT" && sudo -u "$repo_owner" -H env PATH="$owner_path" CARGO_TARGET_DIR="$upd_target_dir" TMPDIR="$upd_tmp_dir" CARGO_BUILD_JOBS="$upd_jobs" nice -n 10 ionice -c 2 -n 7 cargo build --release --locked --workspace >/dev/null 2>&1 ) && build_ok=1
            else
                ( cd "$PROJECT_ROOT" && sudo -u "$repo_owner" -H env PATH="$owner_path" CARGO_TARGET_DIR="$upd_target_dir" TMPDIR="$upd_tmp_dir" CARGO_BUILD_JOBS="$upd_jobs" nice -n 10 cargo build --release --locked --workspace >/dev/null 2>&1 ) && build_ok=1
            fi
        elif command -v cargo >/dev/null 2>&1; then
            if command -v ionice >/dev/null 2>&1; then
                ( cd "$PROJECT_ROOT" && CARGO_TARGET_DIR="$upd_target_dir" TMPDIR="$upd_tmp_dir" CARGO_BUILD_JOBS="$upd_jobs" nice -n 10 ionice -c 2 -n 7 cargo build --release --locked --workspace >/dev/null 2>&1 ) && build_ok=1
            else
                ( cd "$PROJECT_ROOT" && CARGO_TARGET_DIR="$upd_target_dir" TMPDIR="$upd_tmp_dir" CARGO_BUILD_JOBS="$upd_jobs" nice -n 10 cargo build --release --locked --workspace >/dev/null 2>&1 ) && build_ok=1
            fi
        fi
        if [ "$build_ok" -eq 1 ]; then
            if [ -f "$PROJECT_ROOT/packaging/install.sh" ]; then
                BUILD_DIR="$upd_target_dir/release" bash "$PROJECT_ROOT/packaging/install.sh" --no-nginx >/dev/null 2>&1 || true
            else
                for bin in nas nas-web nas-tui nasctl nas-dev; do
                    if [ -f "$upd_target_dir/release/$bin" ]; then
                        install -m 0755 "$upd_target_dir/release/$bin" "/usr/local/bin/$bin" 2>/dev/null || true
                    fi
                done
            fi
            systemctl restart nas-web 2>/dev/null || true
            echo "[updater] plataforma Rust recompilada e instalada"
        else
            echo "[updater] aviso: la compilación Rust falló; se conserva la versión anterior" >&2
        fi
    fi

    # 5. Sincronizar configuración Nginx de proxy inverso Rust si procede
    local nginx_sites="${NAS_NGINX_SITES:-/etc/nginx/sites-available}"
    local nginx_dest="${NAS_NGINX_DEST:-$nginx_sites/nas-web}"
    if [ "${EUID:-$(id -u)}" -eq 0 ] && [ -f "$PROJECT_ROOT/packaging/nginx-nas-web.conf" ] && [ -d "$nginx_sites" ]; then
        if [ ! -f "$nginx_dest" ] || ! cmp -s "$PROJECT_ROOT/packaging/nginx-nas-web.conf" "$nginx_dest" 2>/dev/null; then
            cp -f "$PROJECT_ROOT/packaging/nginx-nas-web.conf" "$nginx_dest" 2>/dev/null || true
            chmod 0644 "$nginx_dest" 2>/dev/null || true
            if command -v nginx >/dev/null 2>&1 && nginx -t >/dev/null 2>&1; then
                systemctl reload nginx 2>/dev/null || true
            fi
        fi
    fi

    # 6. Sincronizar directivas de notificación, leasing y seguridad de Samba si faltan
    local smb_conf="${SMB_CONF_PATH:-/etc/samba/smb.conf}"
    if [ -f "$smb_conf" ] && { [ "${EUID:-$(id -u)}" -eq 0 ] || [ -w "$smb_conf" ]; }; then
        if ! grep -qi "smb3 directory leases" "$smb_conf"; then
            sed -i '/\[global\]/a \   smb3 directory leases = no\n   kernel change notify = yes\n   change notify = yes' "$smb_conf" 2>/dev/null || true
        fi
        if grep -qiE '^[[:space:]]*server signing[[:space:]]*=' "$smb_conf"; then
            sed -i -E 's|^[[:space:]]*server signing[[:space:]]*=.*|   server signing = mandatory|I' "$smb_conf" 2>/dev/null || true
        else
            sed -i '/\[global\]/a \   server signing = mandatory' "$smb_conf" 2>/dev/null || true
        fi
        if command -v testparm >/dev/null 2>&1 && ! testparm -s "$smb_conf" >/dev/null 2>&1; then
            echo "[!] smb.conf no supera testparm; se omite la recarga de Samba." >&2
        elif command -v systemctl >/dev/null 2>&1 && [ "${EUID:-$(id -u)}" -eq 0 ]; then
            systemctl reload smbd 2>/dev/null || systemctl restart smbd 2>/dev/null || true
        fi
    fi

    # 7. Sincronizar desactivación de IPv6 en sysctl y UFW
    local sysctl_conf="/etc/sysctl.d/99-nas-tuning.conf"
    if [ -f "$sysctl_conf" ] && { [ "${EUID:-$(id -u)}" -eq 0 ] || [ -w "$sysctl_conf" ]; }; then
        if ! grep -q "disable_ipv6 = 1" "$sysctl_conf"; then
            cat << 'SYSCTL_IPV6_EOF' >> "$sysctl_conf"

# Desactivacion total de IPv6 en el entorno
net.ipv6.conf.all.disable_ipv6 = 1
net.ipv6.conf.default.disable_ipv6 = 1
net.ipv6.conf.lo.disable_ipv6 = 1
SYSCTL_IPV6_EOF
            if [ "${EUID:-$(id -u)}" -eq 0 ]; then
                sysctl -p "$sysctl_conf" >/dev/null 2>&1 || true
            fi
        fi
    fi
    if [ -f /etc/default/ufw ] && { [ "${EUID:-$(id -u)}" -eq 0 ] || [ -w /etc/default/ufw ]; }; then
        sed -i 's/^IPV6=.*/IPV6=no/' /etc/default/ufw 2>/dev/null || true
        if command -v ufw >/dev/null 2>&1 && [ "${EUID:-$(id -u)}" -eq 0 ]; then
            ufw reload >/dev/null 2>&1 || true
        fi
    fi

    # 8. Sincronizar servicio de hora (NTP) y reloj de hardware en UTC
    if command -v timedatectl >/dev/null 2>&1 && [ "${EUID:-$(id -u)}" -eq 0 ]; then
        timedatectl set-local-rtc 0 2>/dev/null || true
        timedatectl set-ntp true 2>/dev/null || true
    fi
    if systemctl is-active --quiet chrony 2>/dev/null || systemctl is-active --quiet chronyd 2>/dev/null; then
        if command -v chronyc >/dev/null 2>&1; then
            chronyc makestep 2>/dev/null || true
        fi
    elif [ -d /etc/systemd ] && { [ "${EUID:-$(id -u)}" -eq 0 ] || [ -w /etc/systemd ]; }; then
        mkdir -p /etc/systemd/timesyncd.conf.d 2>/dev/null || true
        cat << 'NTP_CONF' > /etc/systemd/timesyncd.conf.d/10-nas-ntp.conf
[Time]
NTP=0.debian.pool.ntp.org 1.debian.pool.ntp.org 2.debian.pool.ntp.org pool.ntp.org time.google.com
FallbackNTP=0.pool.ntp.org 1.pool.ntp.org time.cloudflare.com
NTP_CONF
        if command -v systemctl >/dev/null 2>&1 && [ "${EUID:-$(id -u)}" -eq 0 ]; then
            systemctl unmask systemd-timesyncd 2>/dev/null || true
            systemctl enable systemd-timesyncd 2>/dev/null || true
            systemctl restart systemd-timesyncd 2>/dev/null || true
        fi
    fi

    # 10. Normalización auto-reparable de marcas de tiempo históricas en UTC
    if [ -f "/var/lib/nas/nas.sqlite" ] && command -v sqlite3 >/dev/null 2>&1; then
        local tz_offset_sec diff_hours
        tz_offset_sec=$(date +%z 2>/dev/null | awk '{printf "%s%d", substr($0,1,1), substr($0,2,2)*3600 + substr($0,4,2)*60}' || echo "-21600")
        if [ "${tz_offset_sec:-0}" -lt 0 ] 2>/dev/null; then
            diff_hours=$(( (-tz_offset_sec) / 3600 ))
            sqlite3 /var/lib/nas/nas.sqlite "UPDATE audit_logs SET timestamp = datetime(timestamp, '-${diff_hours} hours') WHERE timestamp > datetime('now', 'localtime', '+5 minutes');" 2>/dev/null || true
            sqlite3 /var/lib/nas/nas.sqlite "UPDATE terminal_history SET executed_at = datetime(executed_at, '-${diff_hours} hours') WHERE executed_at > datetime('now', 'localtime', '+5 minutes');" 2>/dev/null || true
        fi
    fi
    if [ -f "/var/log/nas-admin.log" ] && command -v python3 >/dev/null 2>&1; then
        python3 -c '
import re
from datetime import datetime, timedelta
log = "/var/log/nas-admin.log"
try:
    with open(log, "r", encoding="utf-8", errors="ignore") as f:
        lines = f.readlines()
    changed = False
    new_lines = []
    now = datetime.now()
    offset = now.astimezone().utcoffset()
    if offset is not None and offset.total_seconds() < 0:
        diff = timedelta(seconds=abs(offset.total_seconds()))
        for l in lines:
            m = re.match(r"^\[(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})\](.*)$", l)
            if m:
                dt = datetime.strptime(m.group(1), "%Y-%m-%d %H:%M:%S")
                if dt > now + timedelta(minutes=5):
                    dt_corr = dt - diff
                    new_lines.append(f"[{dt_corr.strftime(\"%Y-%m-%d %H:%M:%S\")}]{m.group(2)}\n")
                    changed = True
                else:
                    new_lines.append(l)
            else:
                new_lines.append(l)
        if changed:
            with open(log, "w", encoding="utf-8") as f:
                f.writelines(new_lines)
except Exception:
    pass
' 2>/dev/null || true
    fi
}

actualizar_desde_git() {
    local FORCE_FLAG RAMA_ACTUAL REMOTO_ACTUAL REMOTO_NORM
    local CAMBIOS_LOCALES CURRENT_REV REMOTE_REV changelog BACKUP_DIR fallos
    FORCE_FLAG=""
    if [ "$1" == "--yes" ]; then
        FORCE_FLAG="1"
    fi

    clear 2>/dev/null || true
    echo -e "${C_CYAN}"
    echo "  ╭──────────────────────────────────────────────────────────────────────────╮"
    echo "  │             BUSCANDO ACTUALIZACIONES DEL PROYECTO EN GITHUB              │"
    printf "  ╰──────────────────────────────────────────────────────────────────────────╯%b\n\n" "${C_RESET}"

    git config --system --add safe.directory "$PROJECT_ROOT" 2>/dev/null || git config --global --add safe.directory "$PROJECT_ROOT" 2>/dev/null || true

    if [ ! -d "$PROJECT_ROOT/.git" ]; then
        echo -e "${C_CYAN}[i] Entorno de release oficial detectado (sin repositorio Git).${C_RESET}"
        local current_ver=""
        if command -v nas >/dev/null 2>&1; then
            current_ver=$(nas --version 2>/dev/null | awk '{print $2}' || true)
        elif [ -x "$PROJECT_ROOT/bin/nas" ]; then
            current_ver=$("$PROJECT_ROOT/bin/nas" --version 2>/dev/null | awk '{print $2}' || true)
        fi

        local latest_tag="" effective_url api_resp latest_ver
        effective_url=$(curl -fsSLI -o /dev/null -w "%{url_effective}" --connect-timeout 10 "https://github.com/ftole/nas_debian/releases/latest" 2>/dev/null || true)
        if [[ "$effective_url" =~ /releases/tag/(v[0-9]+\.[0-9]+\.[0-9]+.*)$ ]]; then
            latest_tag="${BASH_REMATCH[1]}"
        fi
        if [ -z "$latest_tag" ]; then
            api_resp=$(curl -sSL -H "Accept: application/vnd.github.v3+json" --connect-timeout 10 "https://api.github.com/repos/ftole/nas_debian/releases/latest" 2>/dev/null || true)
            latest_tag=$(echo "$api_resp" | grep -o '"tag_name": *"[^"]*"' | head -n 1 | cut -d'"' -f4 || true)
        fi

        latest_ver="${latest_tag#v}"
        if [ -n "$current_ver" ] && [ -n "$latest_ver" ] && [ "$current_ver" = "$latest_ver" ]; then
            if [ "$FORCE_FLAG" == "1" ]; then
                echo -e " [•] La versión coincide con el último release ($current_ver); ejecutando sincronizaciones de seguridad..."
                _hook_post_actualizacion
            fi
            echo -e "${C_GREEN}✔ Ya tienes la última versión oficial instalada ($current_ver).${C_RESET}"
            return 0
        fi

        echo -e "${C_CYAN}[i] Delegando actualización a install.sh...${C_RESET}"
        if [ -f "$PROJECT_ROOT/install.sh" ]; then
            bash "$PROJECT_ROOT/install.sh"
            return $?
        fi
        echo -e "${C_YELLOW}[!] No se encontró un install.sh local verificado; usa 'nas update apply --yes' o el repositorio local firmado.${C_RESET}"
        return 1
    fi
    cd "$PROJECT_ROOT" || return 1

    # 1. Verificar la rama activa y el remoto esperados.
    RAMA_ACTUAL=$(git symbolic-ref --short HEAD 2>/dev/null || echo "")
    if [ "$RAMA_ACTUAL" != "$EXPECTED_BRANCH" ]; then
        _aviso "La rama activa ($RAMA_ACTUAL) no coincide con la esperada ($EXPECTED_BRANCH). Actualización cancelada."
        return 1
    fi
    REMOTO_ACTUAL=$(git remote get-url origin 2>/dev/null || echo "")
    if [ -z "$REMOTO_ACTUAL" ]; then
        _aviso "No se detectó el remoto 'origin'. Actualización cancelada."
        return 1
    fi
    REMOTO_NORM=$(_normalizar_remoto "$REMOTO_ACTUAL" 2>/dev/null || echo "")
    if [ "$REMOTO_NORM" != "$EXPECTED_REPO" ]; then
        _aviso "El remoto 'origin' ($REMOTO_NORM) no coincide con el esperado ($EXPECTED_REPO). Actualización cancelada."
        return 1
    fi

    # 2. Detectar cambios locales sin confirmar para no sobrescribir trabajo.
    CAMBIOS_LOCALES=$(git status --porcelain 2>/dev/null || echo "")
    if [ -n "$CAMBIOS_LOCALES" ]; then
        local detalle
        detalle=$(git status --short 2>/dev/null)
        if [ -t 0 ] && command -v whiptail &>/dev/null; then
            whiptail --title "${APP_TITLE:-Actualizador NAS}" --ok-button "< Aceptar >" \
                --msgbox "Existen cambios locales sin confirmar:\n\n$detalle\n\nLa actualización se canceló para no sobrescribir tu trabajo. Confirma o descarta esos cambios y vuelve a intentarlo." 16 70
        else
            echo -e "${C_YELLOW}[!] Existen cambios locales sin confirmar:${C_RESET}"
            echo "$detalle"
            echo -e "${C_YELLOW}[!] La actualización se canceló para no sobrescribir tu trabajo.${C_RESET}"
        fi
        return 1
    fi

    # 3. Obtener la rama remota sin ocultar errores de git.
    echo -e " [•] Conectando con GitHub..."
    if ! git fetch origin "$EXPECTED_BRANCH"; then
        if [ -t 0 ] && command -v whiptail &>/dev/null; then
            whiptail --title "Sin conexión" --ok-button "< Aceptar >" \
                --msgbox "No se pudo contactar con GitHub. Verifica tu conexión e inténtalo de nuevo." 9 68
        else
            echo -e "${C_YELLOW}[!] No se pudo contactar con GitHub (sin conexión).${C_RESET}"
        fi
        return 1
    fi

    CURRENT_REV=$(git rev-parse HEAD 2>/dev/null || echo "")
    REMOTE_REV=$(git rev-parse "origin/$EXPECTED_BRANCH" 2>/dev/null || echo "")
    if [ -z "$CURRENT_REV" ] || [ -z "$REMOTE_REV" ]; then
        _aviso "No se pudo determinar la versión instalada o la candidata. Actualización cancelada."
        return 1
    fi

    # Preferir el último tag firmado y verificado como candidato.
    git fetch origin --tags 2>/dev/null || true
    local LATEST_TAG CANDIDATE_TAG VERIFICADO
    CANDIDATE_TAG=""
    VERIFICADO="no"
    LATEST_TAG=""
    if LATEST_TAG=$(seleccionar_tag_firmada "$NAS_UPDATE_SIGNER" "origin/$EXPECTED_BRANCH"); then
        CANDIDATE_TAG="$LATEST_TAG"
        REMOTE_REV=$(git rev-list -n 1 "$LATEST_TAG" 2>/dev/null || echo "$REMOTE_REV")
        VERIFICADO="sí ($LATEST_TAG)"
    elif [ -n "$NAS_UPDATE_SIGNER" ] || [ "$NAS_REQUIRE_SIGNED_TAGS" = "true" ]; then
        _aviso "No se encontró una versión firmada válida. Actualización cancelada por seguridad."
        return 1
    fi

    # Evitar degradar si la rama local está por delante del tag firmado.
    if [ -n "$CANDIDATE_TAG" ] && [ "$CURRENT_REV" != "$REMOTE_REV" ]; then
        if ! git merge-base --is-ancestor "$CURRENT_REV" "$REMOTE_REV" 2>/dev/null; then
            if [ -t 0 ] && command -v whiptail &>/dev/null; then
                whiptail --title "${APP_TITLE:-Actualizador NAS}" --ok-button "< Aceptar >" \
                    --msgbox "✔ Ya estás en una versión posterior al último tag firmado ($CANDIDATE_TAG).\n\nNo hay actualización firmada pendiente." 9 70
            else
                echo -e "${C_GREEN}✔ Ya estás en una versión posterior al último tag firmado ($CANDIDATE_TAG).${C_RESET}"
            fi
            return 0
        fi
    fi

    if [ "$CURRENT_REV" == "$REMOTE_REV" ]; then
        if [ "$FORCE_FLAG" != "1" ]; then
            if [ -t 0 ] && command -v whiptail &>/dev/null; then
                whiptail --title "${APP_TITLE:-Actualizador NAS}" --ok-button "< Aceptar >" \
                    --msgbox "✔ Tu versión ya está completamente actualizada a la última versión de GitHub.\n\nCommit: $(git log -1 --format='%h - %s (%cd)' --date=short)" 10 70
            else
                echo -e "${C_GREEN}✔ Ya tienes la última versión instalada ($(git log -1 --format='%h - %s (%cd)' --date=short)).${C_RESET}"
            fi
            return 0
        fi
        echo -e " [•] La versión coincide con el repositorio; ejecutando sincronizaciones de seguridad..."
        _hook_post_actualizacion
        echo -e "${C_GREEN}✔ Sincronizaciones aplicadas correctamente sobre la versión $(git log -1 --format='%h - %s').${C_RESET}"
        return 0
    fi

    # 4. Mostrar versión instalada, candidata y cambios principales.
    changelog=$(git log "$CURRENT_REV..$REMOTE_REV" --oneline -n 5 2>/dev/null || echo "Nuevas mejoras disponibles.")

    if [ -t 0 ] && command -v whiptail &>/dev/null; then
        if ! (whiptail --title "Actualización Disponible" \
            --yes-button "< Actualizar Ahora >" --no-button "< Cancelar >" \
            --yesno "Hay una nueva versión disponible en GitHub.\n\nVersión instalada: $(git log -1 --format='%h - %s' "$CURRENT_REV")\nVersión candidata : $(git log -1 --format='%h - %s' "$REMOTE_REV")\nVerificación GPG : $VERIFICADO\n\nCambios principales:\n$changelog\n\n¿Deseas descargar e instalar la actualización ahora?" 19 74); then
            return 0
        fi
    elif [ "$FORCE_FLAG" == "1" ]; then
        echo -e "${C_CYAN}Versión instalada: $(git log -1 --format='%h - %s' "$CURRENT_REV")${C_RESET}"
        echo -e "${C_CYAN}Versión candidata : $(git log -1 --format='%h - %s' "$REMOTE_REV")${C_RESET}"
        echo -e "${C_CYAN}Verificación GPG : $VERIFICADO${C_RESET}"
        echo -e "${C_CYAN}Cambios principales:${C_RESET}"
        echo "$changelog"
        echo ""
    else
        echo -e "${C_YELLOW}[!] Hay una actualización disponible, pero se requiere confirmación interactiva.${C_RESET}"
        echo -e "${C_YELLOW}    Ejecuta 'sudo nas update --yes' para aplicarla, o abre el asistente.${C_RESET}"
        echo ""
        echo -e "${C_CYAN}Versión instalada: $(git log -1 --format='%h - %s' "$CURRENT_REV")${C_RESET}"
        echo -e "${C_CYAN}Versión candidata : $(git log -1 --format='%h - %s' "$REMOTE_REV")${C_RESET}"
        echo -e "${C_CYAN}Verificación GPG : $VERIFICADO${C_RESET}"
        echo "$changelog"
        return 1
    fi

    # 5. Copia de seguridad del estado actual antes de actualizar.
    BACKUP_DIR=$(mktemp -d "${PROJECT_ROOT}.update_backup_XXXXXX")
    if ! cp -a "$PROJECT_ROOT/." "$BACKUP_DIR" 2>/dev/null; then
        _aviso "No se pudo crear la copia de seguridad local. Actualización cancelada."
        return 1
    fi
    echo -e " [•] Copia de seguridad creada en $BACKUP_DIR"

    # 6. Actualizar únicamente con avance rápido (fast-forward). No se usa
    #    `git reset --hard` para evitar sobrescribir cambios sin control.
    #    Si hay un tag firmado verificado, se fusiona el tag exacto, no la rama.
    local TARGET_REF
    TARGET_REF="origin/$EXPECTED_BRANCH"
    if [ -n "$CANDIDATE_TAG" ]; then
        TARGET_REF="$CANDIDATE_TAG"
    fi
    if ! git merge --ff-only "$TARGET_REF"; then
        echo -e "${C_RED}[X] No se pudo aplicar la actualización (la historia no es de avance rápido).${C_RESET}"
        echo -e "${C_RED}    El estado previo se conserva en: $BACKUP_DIR${C_RESET}"
        return 1
    fi
    find "$PROJECT_ROOT" -type f -name "*.sh" -exec chmod +x {} + 2>/dev/null || true
    chmod -R go-w "$PROJECT_ROOT" 2>/dev/null || true

    # 7. Validaciones posteriores a la actualización.
    fallos=0
    if ! git fsck --no-progress >/dev/null 2>&1; then
        fallos=$((fallos + 1))
    fi
    if ! _validar_sintaxis; then
        fallos=$((fallos + 1))
    fi

    if [ "$fallos" -ne 0 ]; then
        echo -e "${C_RED}[X] La actualización introdujo errores; restaurando la versión anterior...${C_RESET}"
        git reset --hard "$CURRENT_REV" >/dev/null 2>&1
        find "$PROJECT_ROOT" -type f -name "*.sh" -exec chmod +x {} + 2>/dev/null || true
        chmod -R go-w "$PROJECT_ROOT" 2>/dev/null || true
        _aviso "La actualización falló la validación y se restauró la versión anterior.\n\nRollback manual: git reset --hard $CURRENT_REV\nCopia de seguridad: $BACKUP_DIR"
        return 1
    fi

    # 8. Rutina de post-actualización no destructiva.
    echo -e " [•] Ejecutando sincronizaciones posteriores a la actualización..."
    _hook_post_actualizacion

    if [ -t 0 ] && command -v whiptail &>/dev/null; then
        if [[ "${BASH_SOURCE[0]}" != "${0}" ]]; then
            # Invocado desde el asistente: reiniciar para cargar el código nuevo.
            whiptail --title "${APP_TITLE:-Actualizador NAS}" --ok-button "< Reiniciar Asistente >" \
                --msgbox "✔ ¡Actualización instalada con éxito!\n\nEl asistente se reiniciará con las nuevas mejoras.\n\n(Respaldo conservado en $BACKUP_DIR)" 11 68
            exec bash "$PROJECT_ROOT/src/asistente.sh"
        else
            whiptail --title "${APP_TITLE:-Actualizador NAS}" --ok-button "< Aceptar >" \
                --msgbox "✔ ¡Actualización instalada con éxito!\n\n(Respaldo conservado en $BACKUP_DIR)" 11 68
        fi
    else
        echo -e "${C_GREEN}✔ ¡Actualización completada con éxito a la versión $(git log -1 --format='%h - %s')!${C_RESET}"
        echo -e "${C_GREEN}   Respaldo conservado en: $BACKUP_DIR${C_RESET}"
    fi
    return 0
}

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
    NAS_BIN="${NAS_BIN:-/usr/local/bin/nas}"
    if ! command -v "$NAS_BIN" >/dev/null 2>&1 && command -v nas >/dev/null 2>&1; then
        NAS_BIN="nas"
    fi

    if command -v "$NAS_BIN" >/dev/null 2>&1; then
        case "${1:-}" in
            status|verify|apply|sign|pubkey|plan)
                exec "$NAS_BIN" update "$@"
                ;;
            --yes|-y)
                "$NAS_BIN" update status 2>/dev/null || true
                actualizar_desde_git "$@"
                ;;
            *)
                if [ $# -eq 0 ]; then
                    exec "$NAS_BIN" update status
                else
                    actualizar_desde_git "$@"
                fi
                ;;
        esac
    else
        actualizar_desde_git "$@"
    fi
fi
