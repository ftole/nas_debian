#!/bin/bash
# ==============================================================================
# Verificaciones estáticas del empaquetado (se ejecutan en CI).
# ==============================================================================
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FAILED=0

check() {
    local file="$1" needle="$2" label="$3"
    if grep -qF -- "$needle" "$file"; then
        echo "[OK]    $label"
    else
        echo "[FALLO] $label (falta '$needle' en $file)"
        FAILED=1
    fi
}

for script in "$SCRIPT_DIR"/*.sh; do
    if bash -n "$script"; then
        echo "[OK]    sintaxis $(basename "$script")"
    else
        echo "[FALLO] sintaxis $(basename "$script")"
        FAILED=1
    fi
done

UNIT="$SCRIPT_DIR/nas-web.service"
check "$UNIT" "ProtectSystem=yes" "unit: ProtectSystem"
check "$UNIT" "PrivateTmp=yes" "unit: PrivateTmp"
check "$UNIT" "RestrictAddressFamilies=" "unit: RestrictAddressFamilies"
check "$UNIT" "EnvironmentFile=/etc/nas-web.env" "unit: EnvironmentFile"
check "$UNIT" "ReadWritePaths=/var/lib/nas /srv/nas" "unit: ReadWritePaths"
check "$UNIT" "MemoryHigh=" "unit: MemoryHigh"
check "$UNIT" "MemoryMax=" "unit: MemoryMax"
check "$UNIT" "CPUQuota=" "unit: CPUQuota"
check "$UNIT" "TasksMax=" "unit: TasksMax"

NGINX="$SCRIPT_DIR/nginx-nas-web.conf"
check "$NGINX" "proxy_pass http://127.0.0.1:8080" "nginx: proxy_pass"
check "$NGINX" "ssl_certificate" "nginx: TLS"
check "$NGINX" "Strict-Transport-Security" "nginx: HSTS"
check "$NGINX" "client_max_body_size 50G" "nginx: límite de subida"
check "$NGINX" "listen 443 ssl" "nginx: HTTPS"

INSTALL="$SCRIPT_DIR/install.sh"
check "$INSTALL" "visudo -cf" "install: valida sudoers"
check "$INSTALL" "/usr/bin/btrfs subvolume list /srv/nas" "sudoers: subvolúmenes btrfs"
check "$INSTALL" "/usr/bin/systemctl restart cron" "sudoers: ciclo cron"
check "$INSTALL" "/usr/bin/systemctl enable sssd" "sudoers: ciclo sssd"
check "$INSTALL" "/usr/local/sbin/nas-terminal *" "sudoers: helper de terminal"
check "$INSTALL" "/usr/local/sbin/nas-storage-apply *" "sudoers: helper de almacenamiento"
check "$INSTALL" "/usr/local/sbin/nas-backup-manage *" "sudoers: helper de respaldos"
check "$INSTALL" "nas-system-rollback" "sudoers: rollback controlado A/B"
check "$UNIT" "NoNewPrivileges=no" "unit: NoNewPrivileges documentado"
if grep -qE '^AmbientCapabilities=.*CAP_' "$UNIT"; then
    echo "[FALLO] unit: AmbientCapabilities debe estar vacío en $UNIT"
    FAILED=1
else
    echo "[OK]    unit: AmbientCapabilities vacío"
fi
check "$UNIT" "srv-nas.mount" "unit: ordena arranque tras srv-nas.mount"

check "$INSTALL" "nginx -t" "install: valida nginx"
check "$INSTALL" "systemctl enable --now nas-web.service" "install: habilita servicio"
check "$INSTALL" "75_aide_nas" "install: exclusiones AIDE NAS"
check "$INSTALL" "-name BACKUPS_HISTORICOS" "install: nas-recycle-purge poda respaldos"
check "$SCRIPT_DIR/75_aide_nas" "-/srv/nas\$" "aide: excluye /srv/nas"

if [ "$FAILED" -ne 0 ]; then
    echo
    echo "Empaquetado incompleto."
    exit 1
fi

echo
echo "Empaquetado verificado."
