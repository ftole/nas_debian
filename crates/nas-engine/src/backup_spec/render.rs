//! Generación de runners Bash, archivos cron, credenciales y claves SSH para tareas de respaldo.

use super::{BackupSpec, Proto};

impl BackupSpec {
    /// Runner bash listo para instalar, compatible con `BackupTask::parse`.
    pub fn render_runner(&self, proto: Proto) -> String {
        let id = self.id.trim();
        let dest_root = self.destination_root();
        let perm_root = self.permanent_root();
        let q_perm_root = shell_single_quote(&perm_root);
        let dest = self.destination();
        let cred = match proto {
            Proto::Cifs | Proto::Ssh => format!("/etc/backup-credentials/{id}.cred"),
            Proto::Local => String::new(),
        };
        let key_file = match proto {
            Proto::Ssh => {
                if let Some(k) = self.ssh_key.as_deref().filter(|s| !s.trim().is_empty()) {
                    let k = k.trim();
                    if k.starts_with("-----BEGIN") {
                        format!("/etc/backup-credentials/{id}.id_ed25519")
                    } else {
                        k.to_string()
                    }
                } else {
                    String::new()
                }
            }
            _ => String::new(),
        };
        let port = self.port.unwrap_or(22);

        let (src_type, src_ip, src_share, src_path, src_user) = match proto {
            Proto::Cifs => (
                "cifs",
                self.ip.trim(),
                self.share.trim(),
                "",
                self.user.trim(),
            ),
            Proto::Ssh => (
                "ssh",
                self.ip.trim(),
                "",
                self.path.trim().trim_end_matches('/'),
                self.user.trim(),
            ),
            Proto::Local => ("local", "", "", self.path.trim().trim_end_matches('/'), ""),
        };

        let source_setup = match proto {
            Proto::Cifs => {
                "mkdir -p \"$MOUNT\"\nif mountpoint -q \"$MOUNT\" 2>/dev/null; then umount -f \"$MOUNT\" 2>/dev/null || umount -l \"$MOUNT\" 2>/dev/null || true; fi\nmount -t cifs \"//$SRC_IP/$SRC_SHARE\" \"$MOUNT\" -o \"credentials=$CRED,ro,iocharset=utf8,vers=3.1.1,noserverino,cache=none,soft,nobrl,file_mode=0777,dir_mode=0777\" 2>> \"$LOG\"\nSRC=\"$MOUNT/\"".to_string()
            }
            Proto::Ssh => "SRC=\"$SRC_USER@$SRC_IP:${SRC_PATH:-/}/\"".to_string(),
            Proto::Local => "SRC=\"${SRC_PATH:-/}/\"".to_string(),
        };

        let extra_rsync_flags = match proto {
            Proto::Cifs => "--no-o --no-g ",
            Proto::Ssh | Proto::Local => "",
        };

        let rsync = match proto {
            Proto::Ssh => {
                "mkdir -p /root/.ssh\nchmod 0700 /root/.ssh\nRSYNC_RC=0\nSTDBUF_CMD=()\nif command -v stdbuf >/dev/null 2>&1; then STDBUF_CMD=(stdbuf -oL); fi\nif [ -n \"$KEY_FILE\" ] && [ -f \"$KEY_FILE\" ]; then\n    nice -n 10 ionice -c 2 -n 7 \"${STDBUF_CMD[@]}\" rsync -aAXH -s --info=progress2 --numeric-ids --safe-links --timeout=300 \"${LINK_ARGS[@]}\" -e \"ssh -i '$KEY_FILE' -p $SRC_PORT -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile=/root/.ssh/known_hosts_backup\" -- \"$SRC\" \"$STAGE\" 2>> \"$LOG\" | \"${STDBUF_CMD[@]}\" tr '\\r' '\\n' | update_progress || RSYNC_RC=${PIPESTATUS[0]}\nelif [ -f \"/etc/backup-credentials/$TASK.id_ed25519\" ]; then\n    nice -n 10 ionice -c 2 -n 7 \"${STDBUF_CMD[@]}\" rsync -aAXH -s --info=progress2 --numeric-ids --safe-links --timeout=300 \"${LINK_ARGS[@]}\" -e \"ssh -i /etc/backup-credentials/$TASK.id_ed25519 -p $SRC_PORT -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile=/root/.ssh/known_hosts_backup\" -- \"$SRC\" \"$STAGE\" 2>> \"$LOG\" | \"${STDBUF_CMD[@]}\" tr '\\r' '\\n' | update_progress || RSYNC_RC=${PIPESTATUS[0]}\nelse\n    SSHPASS=\"\"\n    if [ -f \"$CRED\" ]; then\n        IFS= read -r SSHPASS < \"$CRED\" || true\n    fi\n    export SSHPASS\n    nice -n 10 ionice -c 2 -n 7 \"${STDBUF_CMD[@]}\" sshpass -e rsync -aAXH -s --info=progress2 --numeric-ids --safe-links --timeout=300 \"${LINK_ARGS[@]}\" -e \"ssh -p $SRC_PORT -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile=/root/.ssh/known_hosts_backup\" -- \"$SRC\" \"$STAGE\" 2>> \"$LOG\" | \"${STDBUF_CMD[@]}\" tr '\\r' '\\n' | update_progress || RSYNC_RC=${PIPESTATUS[0]}\n    unset SSHPASS\nfi".to_string()
            }
            _ => {
                format!("RSYNC_RC=0\nSTDBUF_CMD=()\nif command -v stdbuf >/dev/null 2>&1; then STDBUF_CMD=(stdbuf -oL); fi\nnice -n 10 ionice -c 2 -n 7 \"${{STDBUF_CMD[@]}}\" rsync -aAXH {extra_rsync_flags}--info=progress2 --numeric-ids --safe-links --timeout=300 \"${{LINK_ARGS[@]}}\" -- \"$SRC\" \"$STAGE\" 2>> \"$LOG\" | \"${{STDBUF_CMD[@]}}\" tr '\\r' '\\n' | update_progress || RSYNC_RC=${{PIPESTATUS[0]}}")
            }
        };

        format!(
            r#"#!/bin/bash
set -euo pipefail
export PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
TASK={q_id}
SOURCE_TYPE={q_type}
SRC_IP={q_ip}
SRC_SHARE={q_share}
SRC_PATH={q_path}
SRC_USER={q_user}
SRC_PORT={port}
RETENTION={retention}
AUTO_PERMANENT={auto_permanent}
DEST_ROOT={q_dest_root}
PERM_ROOT={q_perm_root}
LOG_DIR="${{LOG_DIR:-/srv/nas/LOGS_BACKUP}}"
CRED_FILE={q_cred}
KEY_FILE={q_key}
MODE="$SOURCE_TYPE"
CRED="$CRED_FILE"
# Destino: {dest}
BKP_DIR="${{BKP_DIR:-$DEST_ROOT/$TASK}}"
PERM_DIR="${{PERM_DIR:-$PERM_ROOT/$TASK}}"
LOG="${{LOG_FILE:-$LOG_DIR/backup_${{TASK}}.log}}"
MOUNT="${{MOUNT_ROOT:-/mnt/backup_sources}}/$TASK"
PROG_FILE="${{PROG_FILE:-/run/nas-backup-$TASK.progress}}"
DATE_STR=$(date +%Y-%m-%d_%H%M%S)
START_TIME="${{START_TIME:-$(date +%s)}}"
STAGE="$BKP_DIR/.inprogress_$DATE_STR"
FINAL="$BKP_DIR/snapshot_$DATE_STR"
SPACE_ABORT_FLAG="$BKP_DIR/.space_abort_$DATE_STR"
SPACE_WATCHDOG_PID=""
SNAPSHOT_OK=false

log() {{ printf '[%s] [%s] %s\n' "$(date '+%F %T')" "$TASK" "$*" >> "$LOG"; }}
cleanup() {{
    local status=$?
    if [ -n "${{SPACE_WATCHDOG_PID:-}}" ]; then
        kill "$SPACE_WATCHDOG_PID" 2>/dev/null || true
        wait "$SPACE_WATCHDOG_PID" 2>/dev/null || true
        SPACE_WATCHDOG_PID=""
    fi
    rm -f "$PROG_FILE" "${{PROG_FILE}}.tmp."* "$SPACE_ABORT_FLAG" 2>/dev/null || true
    if [ -n "${{PERM_DIR:-}}" ] && [ -d "$PERM_DIR" ]; then
        rm -rf -- "$PERM_DIR"/.freezing_* 2>/dev/null || true
    fi
    if mountpoint -q "$MOUNT" 2>/dev/null; then
        umount "$MOUNT" 2>/dev/null || umount -f "$MOUNT" 2>/dev/null || umount -l "$MOUNT" 2>/dev/null || true
    fi
    if [ "$status" -eq 143 ] || [ "$status" -eq 130 ]; then
        log "=== RESPALDO CANCELADO: la ejecucion fue detenida manualmente por el usuario (codigo de salida $status) ==="
        if [ "$SNAPSHOT_OK" = "true" ]; then
            rm -rf -- "$STAGE"
        else
            rm -rf -- "$STAGE" "$FINAL"
        fi
    elif [ "$SNAPSHOT_OK" != "true" ] && [ "$status" -ne 0 ]; then
        log "ERROR: se descarta el snapshot parcial (codigo de salida $status)"
        rm -rf -- "$STAGE" "$FINAL"
    elif [ -d "$STAGE" ]; then
        rm -rf -- "$STAGE"
    fi
    exit "$status"
}}
trap cleanup EXIT
trap 'exit 143' TERM
trap 'exit 130' INT

write_prog() {{
    local pct="$1" spd="$2" elap="$3" rem="$4" bytes="$5" tmp_file
    tmp_file="${{PROG_FILE}}.tmp.$$"
    printf '{{"percent":%d,"speed":"%s","elapsed":"%s","remaining":"%s","bytes":"%s","started_at":%d}}\n' \
        "$pct" "$spd" "$elap" "$rem" "$bytes" "$START_TIME" > "$tmp_file" 2>/dev/null || true
    chmod 0644 "$tmp_file" 2>/dev/null || true
    mv -f "$tmp_file" "$PROG_FILE" 2>/dev/null || true
}}

update_progress() {{
    local b pct spd rsync_elap rest num_pct eff_pct file_pct diff elap rem rem_secs chk_pair chk_rem chk_tot now_sec last_sec=-1 last_pct=-1
    while read -r b pct spd rsync_elap rest; do
        [ -z "$pct" ] && continue
        num_pct="${{pct%%%}}"
        num_pct="${{num_pct//[^0-9]/}}"
        [ -z "$num_pct" ] && continue

        file_pct=0
        chk_pair=""
        if [[ "$rest" =~ (to-chk|ir-chk)=([0-9]+)/([0-9]+) ]]; then
            chk_rem="${{BASH_REMATCH[2]}}"
            chk_tot="${{BASH_REMATCH[3]}}"
            if [ "$chk_tot" -gt 0 ] 2>/dev/null; then
                if [ "$chk_rem" -eq 0 ]; then
                    file_pct=100
                else
                    file_pct=$(( (chk_tot - chk_rem) * 100 / chk_tot ))
                    [ "$file_pct" -gt 99 ] && file_pct=99
                fi
                chk_pair="$((chk_tot - chk_rem))/$chk_tot"
            fi
        fi

        eff_pct="$num_pct"
        if [ "$eff_pct" -eq 0 ] && [ "$file_pct" -gt 0 ]; then
            eff_pct="$file_pct"
        fi
        if [ "$eff_pct" -gt 100 ]; then eff_pct=100; fi

        printf -v now_sec '%(%s)T' -1
        if [ "$now_sec" = "$last_sec" ] && [ "$eff_pct" = "$last_pct" ]; then
            continue
        fi
        last_sec="$now_sec"
        last_pct="$eff_pct"

        diff=$((now_sec - START_TIME))
        [ "$diff" -lt 0 ] && diff=0
        elap=$(printf '%02d:%02d:%02d' $((diff/3600)) $(((diff%3600)/60)) $((diff%60)))

        if [ "$eff_pct" -ge 100 ]; then
            rem="00:00:00"
        elif [ "$eff_pct" -ge 1 ] && [ "$diff" -ge 2 ]; then
            rem_secs=$(( diff * (100 - eff_pct) / eff_pct ))
            rem=$(printf '%02d:%02d:%02d' $((rem_secs/3600)) $(((rem_secs%3600)/60)) $((rem_secs%60)))
        else
            rem="--:--:--"
        fi

        if [ "$num_pct" -eq 0 ] && [ "$spd" = "0.00kB/s" ] && [ -n "$chk_pair" ]; then
            spd="Enlazando ($chk_pair archivos)"
        fi
        write_prog "$eff_pct" "${{spd:-0.00kB/s}}" "$elap" "$rem" "${{b//,/}}"
    done
}}

ensure_unit_mounted() {{
    local root="$1" unit_dir
    case "$root" in
        /srv/nas/unidades/*)
            unit_dir="${{root#/srv/nas/unidades/}}"
            unit_dir="/srv/nas/unidades/${{unit_dir%%/*}}"
            if ! mountpoint -q "$unit_dir" 2>/dev/null; then
                log "=== ABORTADO: la unidad destino '$unit_dir' no esta montada ($root) ==="
                exit 1
            fi
            ;;
    esac
}}
ensure_unit_mounted "$DEST_ROOT"
ensure_unit_mounted "$PERM_ROOT"

mkdir -p "$BKP_DIR" "$LOG_DIR" "$PERM_DIR"
chown root:grp_samba "$PERM_DIR" 2>/dev/null || true
chmod 2770 "$PERM_DIR" 2>/dev/null || true
exec 9>"${{LOCK_DIR:-/var/lock}}/backup_$TASK.lock"
flock -n 9 || {{ log "=== BACKUP OMITIDO: ya hay una ejecucion en curso ($DATE_STR) ==="; exit 0; }}
find "$BKP_DIR" -maxdepth 1 -type d -name '.inprogress_*' -exec rm -rf -- {{}} + 2>/dev/null || true

POOL_SRC=$(df -Pk "$BKP_DIR" 2>/dev/null | awk 'NR==2 {{print $1}}' || true)
POOL_DEV="${{POOL_SRC%%\[*}}"
POOL_KEY=$(printf '%s' "${{POOL_DEV:-$DEST_ROOT}}" | tr -c 'A-Za-z0-9_-' '_')
POOL_SLOTS="${{NAS_BACKUP_POOL_SLOTS:-}}"
if [ -z "$POOL_SLOTS" ]; then
    POOL_SLOTS=1
    if [ -n "$POOL_DEV" ] && [ "${{POOL_DEV#/dev/}}" != "$POOL_DEV" ]; then
        ROTA_OUT=$(lsblk -nso ROTA "$POOL_DEV" 2>/dev/null | tr -d ' ' || true)
        if [ -n "$ROTA_OUT" ] && ! printf '%s\n' "$ROTA_OUT" | grep -qx '1'; then
            POOL_SLOTS=2
        fi
    fi
fi
if [ "$POOL_SLOTS" -lt 1 ] 2>/dev/null; then POOL_SLOTS=1; fi
POOL_LOCKED=false
for ((slot = 1; slot <= POOL_SLOTS; slot++)); do
    exec 8>"${{LOCK_DIR:-/var/lock}}/nas-pool-${{POOL_KEY}}_slot_${{slot}}.lock"
    if flock -n 8; then
        POOL_LOCKED=true
        break
    fi
done
if [ "$POOL_LOCKED" != "true" ]; then
    HASH_NUM=$(printf '%s' "$TASK" | cksum | awk '{{print $1}}')
    WAIT_SLOT=$(( (HASH_NUM % POOL_SLOTS) + 1 ))
    exec 8>"${{LOCK_DIR:-/var/lock}}/nas-pool-${{POOL_KEY}}_slot_${{WAIT_SLOT}}.lock"
    write_prog 0 "En cola de volumen" "00:00:00" "--:--:--" "0"
    log "esperando turno de escritura en el volumen $POOL_KEY (maximo $POOL_SLOTS simultaneos)"
    if ! flock -w 21600 8; then
        log "=== ABORTADO: tiempo de espera agotado en cola de volumen $POOL_KEY ==="
        exit 1
    fi
fi

LAST_AVAIL_KB=0
LAST_USED_PCT=0
check_volume_space() {{
    local total_kb avail_kb pct min_kb abort_pct warn_pct target_dir="${{2:-$BKP_DIR}}"
    read -r total_kb avail_kb pct < <(df -Pk "$target_dir" 2>/dev/null | awk 'NR==2 {{gsub("%","",$5); print $2, $4, $5}}')
    if [ -z "${{avail_kb:-}}" ] || [ -z "${{pct:-}}" ]; then
        return 0
    fi
    total_kb="${{total_kb:-0}}"
    min_kb=$(( total_kb / 50 ))
    [ "$min_kb" -lt 2097152 ] && min_kb=2097152
    [ "$min_kb" -gt 33554432 ] && min_kb=33554432
    abort_pct=95
    [ "$total_kb" -ge 536870912 ] && abort_pct=97
    [ "$total_kb" -ge 2147483648 ] && abort_pct=98
    warn_pct=$(( abort_pct - 8 ))
    [ "$warn_pct" -lt 85 ] && warn_pct=85
    LAST_AVAIL_KB="$avail_kb"
    LAST_USED_PCT="$pct"
    if [ "$avail_kb" -lt "$min_kb" ] || [ "$pct" -gt "$abort_pct" ]; then
        return 1
    fi
    if [ "${{1:-}}" = "warn" ] && [ "$pct" -gt "$warn_pct" ]; then
        log "alerta preventiva: ocupación del volumen en $pct%"
    fi
    return 0
}}
if ! check_volume_space warn; then
    log "=== ABORTADO: espacio libre insuficiente en $BKP_DIR ($LAST_AVAIL_KB KB, $LAST_USED_PCT%) ==="
    exit 1
fi

mapfile -t PREV_SNAPS < <(find "$BKP_DIR" -maxdepth 1 -type d -name 'snapshot_*' | LC_ALL=C sort)
LINK_ARGS=()
if [ "${{#PREV_SNAPS[@]}}" -gt 0 ]; then
    LAST="${{PREV_SNAPS[$((${{#PREV_SNAPS[@]}} - 1))]}}"
    LINK_ARGS=("--link-dest=$LAST")
elif [ -d "$PERM_DIR" ]; then
    mapfile -t PREV_PERMS < <(find "$PERM_DIR" -maxdepth 1 -type d -name 'FULL_*' | LC_ALL=C sort)
    if [ "${{#PREV_PERMS[@]}}" -gt 0 ]; then
        LAST_PERM="${{PREV_PERMS[$((${{#PREV_PERMS[@]}} - 1))]}}"
        bkp_dev=$(stat -c %d "$BKP_DIR" 2>/dev/null || true)
        perm_dev=$(stat -c %d "$LAST_PERM" 2>/dev/null || true)
        if [ -n "$bkp_dev" ] && [ "$bkp_dev" = "$perm_dev" ]; then
            LINK_ARGS=("--link-dest=$LAST_PERM")
        fi
    fi
fi

mkdir -p "$STAGE"
write_prog 0 "Montando origen..." "00:00:00" "--:--:--" "0"
{source_setup}

log "inicio ($MODE): $SRC"
write_prog 0 "Escaneando origen..." "00:00:00" "--:--:--" "0"
rm -f "$SPACE_ABORT_FLAG" 2>/dev/null || true
SPACE_CHECK_INTERVAL="${{NAS_BACKUP_SPACE_CHECK_SECS:-15}}"
if [ "$SPACE_CHECK_INTERVAL" -lt 1 ] 2>/dev/null; then SPACE_CHECK_INTERVAL=15; fi
(
    exec 8>&- 9>&-
    trap 'exit 0' TERM INT
    while [ -d "$STAGE" ]; do
        for ((_i = 0; _i < SPACE_CHECK_INTERVAL; _i++)); do
            sleep 1 || exit 0
            [ -d "$STAGE" ] || exit 0
        done
        if ! check_volume_space; then
            printf '1\n' > "$SPACE_ABORT_FLAG" 2>/dev/null || true
            log "=== ABORTADO EN CURSO: espacio libre insuficiente durante la copia ($LAST_AVAIL_KB KB, $LAST_USED_PCT%) ==="
            pkill -TERM -f "$STAGE" 2>/dev/null || true
            sleep 2 || true
            pkill -KILL -f "$STAGE" 2>/dev/null || true
            exit 0
        fi
    done
) &
SPACE_WATCHDOG_PID=$!
{rsync}
if [ -n "${{SPACE_WATCHDOG_PID:-}}" ]; then
    kill "$SPACE_WATCHDOG_PID" 2>/dev/null || true
    wait "$SPACE_WATCHDOG_PID" 2>/dev/null || true
    SPACE_WATCHDOG_PID=""
fi
if [ -f "$SPACE_ABORT_FLAG" ]; then
    rm -f "$SPACE_ABORT_FLAG" 2>/dev/null || true
    exit 1
fi
if [ "$RSYNC_RC" -eq 0 ]; then
    log "replicacion rsync completada con exito (codigo 0)"
elif [ "$RSYNC_RC" -eq 24 ]; then
    log "ADVERTENCIA: algunos archivos desaparecieron del origen durante la copia (codigo 24: ficheros temporales o eliminados mientras se ejecutaba)"
elif [ "$RSYNC_RC" -eq 23 ]; then
    log "ADVERTENCIA: algunos ficheros en uso o bloqueados por usuarios no se pudieron leer (codigo 23: el resto de ficheros se respaldo con exito)"
elif [ "$RSYNC_RC" -ne 0 ]; then
    log "ERROR: en replicación rsync (código $RSYNC_RC)"
    exit "$RSYNC_RC"
fi

if [ -d "$STAGE" ]; then
    mv "$STAGE" "$FINAL"
    SNAPSHOT_OK=true
fi
if btrfs subvolume show "$FINAL" >/dev/null 2>&1; then btrfs property set "$FINAL" ro true 2>/dev/null || true; fi

freeze_auto_permanent() {{
    local tag="$1" label="$2" perm_dest="$3" perm_stage="$4" perm_size perm_files prev_perm=""
    rm -rf -- "$perm_stage" 2>/dev/null || true
    local copied=false
    if cp -al "$FINAL" "$perm_stage" 2>/dev/null || cp -a --reflink=always "$FINAL" "$perm_stage" 2>/dev/null; then
        copied=true
    else
        rm -rf -- "$perm_stage" 2>/dev/null || true
        if ! check_volume_space warn "$PERM_DIR"; then
            log "ADVERTENCIA: espacio libre insuficiente en $PERM_DIR ($LAST_AVAIL_KB KB, $LAST_USED_PCT%); se omite congelacion $label"
            return 0
        fi
        mkdir -p "$perm_stage" 2>/dev/null || true
        local perm_link_args=()
        prev_perm=$(find "$PERM_DIR" -mindepth 1 -maxdepth 1 -type d -name 'FULL_*' 2>/dev/null | LC_ALL=C sort | tail -n 1 || true)
        if [ -n "$prev_perm" ] && [ -d "$prev_perm" ]; then
            perm_link_args=(--link-dest="$prev_perm")
        fi
        if nice -n 10 ionice -c 2 -n 7 rsync -aAXH --numeric-ids --safe-links "${{perm_link_args[@]}}" -- "$FINAL/" "$perm_stage/" 2>> "$LOG"; then
            copied=true
        fi
    fi
    if [ "$copied" = "true" ]; then
        perm_size=$(du -sb "$perm_stage" 2>/dev/null | awk 'NR==1{{print $1}}' || true)
        perm_files=$(find "$perm_stage" -type f 2>/dev/null | wc -l || true)
        printf '{{"task":"%s","name":"%s","path":"%s","date":"%s","tag":"%s","size_bytes":%s,"files_count":%s}}\n' \
            "$TASK" "$(basename "$perm_dest")" "$perm_dest" "$DATE_STR" "$tag" "${{perm_size:-0}}" "${{perm_files:-0}}" > "$perm_stage/.freeze_meta.json" 2>/dev/null || true
        if mv "$perm_stage" "$perm_dest"; then
            chattr +i "$perm_dest" 2>/dev/null || true
            log "congelación $label automática: $(basename "$perm_dest")"
        else
            rm -rf -- "$perm_stage" 2>/dev/null || true
        fi
    else
        rm -rf -- "$perm_stage" 2>/dev/null || true
    fi
}}

if [ "$AUTO_PERMANENT" = "true" ]; then
    [ -d "$PERM_DIR" ] && rm -rf -- "$PERM_DIR"/.freezing_* 2>/dev/null || true
    HAS_PERM=false
    if [ -d "$PERM_DIR" ] && find "$PERM_DIR" -mindepth 1 -maxdepth 1 -type d -name "FULL_*" 2>/dev/null | grep -q .; then
        HAS_PERM=true
    fi

    if [ "$HAS_PERM" != "true" ]; then
        freeze_auto_permanent "INICIAL" "inicial" "$PERM_DIR/FULL_${{DATE_STR}}_INICIAL" "$PERM_DIR/.freezing_${{DATE_STR}}_INICIAL"
    else
        DAY_OF_MONTH=$(date +%d)
        if [ "$DAY_OF_MONTH" = "01" ]; then
            MONTH_TAG=$(date +%Y-%m)
            if ! find "$PERM_DIR" -maxdepth 1 -type d -name "FULL_${{MONTH_TAG}}*" 2>/dev/null | grep -q .; then
                freeze_auto_permanent "MENSUAL" "mensual" "$PERM_DIR/FULL_${{DATE_STR}}_MENSUAL" "$PERM_DIR/.freezing_${{DATE_STR}}_MENSUAL"
            fi
        fi
    fi
fi

chattr +i "$FINAL" 2>/dev/null || true
log "snapshot completado: $FINAL"

mapfile -t ALL_SNAPS < <(find "$BKP_DIR" -maxdepth 1 -type d -name 'snapshot_*' | LC_ALL=C sort)
TOTAL_SNAPS="${{#ALL_SNAPS[@]}}"
if [ "$TOTAL_SNAPS" -gt "$RETENTION" ]; then
    TO_REMOVE=$((TOTAL_SNAPS - RETENTION))
    for ((i = 0; i < TO_REMOVE; i++)); do
        OLD="${{ALL_SNAPS[$i]}}"
        chattr -i "$OLD" 2>/dev/null || true
        if btrfs subvolume show "$OLD" >/dev/null 2>&1; then
            btrfs property set "$OLD" ro false 2>/dev/null || true
            btrfs subvolume delete "$OLD" 2>/dev/null || true
        fi
        if [ -e "$OLD" ] && ! rm -rf -- "$OLD" 2>/dev/null; then
            chattr -R -i "$OLD" 2>/dev/null || true
            find "$OLD" -type d -exec chmod u+w {{}} + 2>/dev/null || true
            rm -rf -- "$OLD" 2>/dev/null || true
        fi
        if [ ! -e "$OLD" ]; then
            log "retención: eliminado $(basename "$OLD")"
        fi
    done
    if [ -d "$PERM_DIR" ]; then
        find "$PERM_DIR" -mindepth 1 -maxdepth 1 -type d -name 'FULL_*' -exec chattr +i {{}} + 2>/dev/null || true
    fi
fi
"#,
            q_id = shell_single_quote(id),
            q_type = shell_single_quote(src_type),
            q_ip = shell_single_quote(src_ip),
            q_share = shell_single_quote(src_share),
            q_path = shell_single_quote(src_path),
            q_user = shell_single_quote(src_user),
            port = port,
            retention = self.retention,
            auto_permanent = self.auto_permanent,
            q_dest_root = shell_single_quote(&dest_root),
            q_perm_root = q_perm_root,
            q_cred = shell_single_quote(&cred),
            q_key = shell_single_quote(&key_file),
            dest = dest,
        )
    }

    /// Entrada de cron.d lista para instalar.
    pub fn render_cron(&self) -> String {
        format!(
            "SHELL=/bin/bash\nPATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin\nMAILTO=\"\"\n{} root /usr/local/bin/backup_{}.sh\n",
            self.cron.trim(),
            self.id.trim()
        )
    }

    /// Archivo de credenciales 0600 (CIFS: clave=valor con soporte de dominio; SSH: clave literal sin evaluación shell).
    pub fn render_cred(&self, proto: Proto) -> String {
        match proto {
            Proto::Cifs => {
                let user = self.user.trim();
                let password = &self.password;
                if let Some((domain, account)) = split_domain_user(user) {
                    format!("domain={domain}\nusername={account}\npassword={password}\n")
                } else {
                    format!("username={user}\npassword={password}\n")
                }
            }
            Proto::Ssh => {
                if self.password.is_empty() {
                    String::new()
                } else {
                    format!("{}\n", self.password)
                }
            }
            Proto::Local => String::new(),
        }
    }

    /// Contenido de la clave privada SSH para guardar en `/etc/backup-credentials/<id>.id_ed25519` (0600 root:root).
    pub fn render_key(&self, proto: Proto) -> Option<String> {
        if proto != Proto::Ssh {
            return None;
        }
        let key = self.ssh_key.as_deref()?.trim();
        if key.starts_with("-----BEGIN") {
            let mut content = key.to_string();
            if !content.ends_with('\n') {
                content.push('\n');
            }
            Some(content)
        } else {
            None
        }
    }
}

fn split_domain_user(user: &str) -> Option<(&str, &str)> {
    user.split_once('\\')
        .or_else(|| user.split_once('/'))
        .filter(|(domain, account)| !domain.is_empty() && !account.is_empty())
}

fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
