
/**
 * Carga y actualiza dinámicamente las 6 tarjetas de tecnologías y aplicaciones.
 */
async function loadApplications() {
  try {
    const res = await apiFetch('/api/system/applications');
    const a = res.data || res;
    if (!a || !a.samba) return;

    window.LAST_SAMBA_SESSIONS = a.samba.sessions_list || [];
    renderSambaSessionsTable(window.LAST_SAMBA_SESSIONS);
    const sambaCountSpan = document.getElementById('app-samba-session-count');
    if (sambaCountSpan) {
      sambaCountSpan.textContent = a.samba.sessions || 0;
    }

    // 1. Servicio de Archivos (SMB)
    const badgeSamba = document.getElementById('app-badge-samba');
    const bodySamba = document.getElementById('app-body-samba');
    if (badgeSamba) {
      badgeSamba.className = a.samba.active ? 'badge badge-ok' : 'badge badge-err';
      badgeSamba.textContent = a.samba.active
        ? `● En ejecución (${a.samba.sessions} ${a.samba.sessions === 1 ? 'sesión' : 'sesiones'})`
        : '○ Detenido';
    }
    if (bodySamba) {
      bodySamba.innerHTML = `
        <div style="display:flex; flex-direction:column; gap:6px;">
          <div><strong>Estado:</strong> ${a.samba.active ? '<span class="badge badge-ok">En ejecución</span>' : '<span class="badge badge-err">Detenido</span>'} (Protocolo SMB 3.1.1)</div>
          <div><strong>Sesiones activas:</strong> <span class="badge badge-blue">${a.samba.sessions} conectadas</span></div>
          <div><strong>Compatibilidad:</strong> Red corporativa optimizada para Windows, Mac y Linux sin bloqueos</div>
        </div>
      `;
    }

    // 2. File Station & Portal Web
    const badgeWeb = document.getElementById('app-badge-web');
    const bodyWeb = document.getElementById('app-body-web');
    if (badgeWeb) {
      badgeWeb.className = a.web.active ? 'badge badge-ok' : 'badge badge-err';
      badgeWeb.textContent = a.web.active ? '● En ejecución' : '○ Detenido';
    }
    if (bodyWeb) {
      bodyWeb.innerHTML = `
        <div style="display:flex; flex-direction:column; gap:6px;">
          <div><strong>Servicio:</strong> ${a.web.active ? '<span class="badge badge-ok">En ejecución</span>' : '<span class="badge badge-err">Detenido</span>'} (Portal HTTPS + Nginx)</div>
          <div><strong>Motor asíncrono:</strong> <code>${escapeHtml(a.web.rust_version || '')}</code> (${escapeHtml(a.web.pool_mode)})</div>
          <div><strong>Consumo de memoria:</strong> <span class="badge badge-teal">${a.web.memory_mb} MB RAM</span> (Ultraligero)</div>
        </div>
      `;
    }

    // 3. Administrador de Almacenamiento
    const badgeBtrfs = document.getElementById('app-badge-btrfs');
    const bodyBtrfs = document.getElementById('app-body-btrfs');
    if (badgeBtrfs) {
      badgeBtrfs.className = a.btrfs.active ? 'badge badge-ok' : 'badge badge-gray';
      badgeBtrfs.textContent = a.btrfs.active ? '● Saludable' : '○ ' + (a.btrfs.filesystem || '');
    }
    if (bodyBtrfs) {
      bodyBtrfs.innerHTML = `
        <div style="display:flex; flex-direction:column; gap:6px;">
          <div><strong>Estado de volumen:</strong> <span class="badge ${a.btrfs.active ? 'badge-ok' : 'badge-gray'}">${a.btrfs.active ? 'Saludable (Btrfs)' : escapeHtml(a.btrfs.filesystem)}</span></div>
          <div><strong>Compresión transparente:</strong> <code>${escapeHtml(a.btrfs.compression)}</code> ${a.btrfs.active ? '(Ahorro 20-40% en disco)' : ''}</div>
          <div><strong>Protección Bit Rot:</strong> ${escapeHtml(a.btrfs.scrub_status)} (${escapeHtml(a.btrfs.scrub_errors)})</div>
        </div>
      `;
    }
    const scrubBtn = document.getElementById('btn-scrub-btrfs');
    if (scrubBtn) {
      scrubBtn.disabled = !a.btrfs.active;
      scrubBtn.classList.toggle('disabled', !a.btrfs.active);
      scrubBtn.title = a.btrfs.active
        ? 'Comprobar integridad de datos Btrfs'
        : `No disponible: el volumen principal usa ${a.btrfs.filesystem || 'otro sistema de archivos'}`;
    }

    // 4. Active Backup & Replicación
    const badgeRsync = document.getElementById('app-badge-rsync');
    const bodyRsync = document.getElementById('app-body-rsync');
    if (badgeRsync) {
      badgeRsync.className = a.rsync.tasks_count > 0 ? 'badge badge-ok' : 'badge badge-blue';
      badgeRsync.textContent = `● Listo (${a.rsync.tasks_count} ${a.rsync.tasks_count === 1 ? 'tarea' : 'tareas'})`;
    }
    if (bodyRsync) {
      const protoList = (a.rsync.protocols || ['CIFS 3.1.1', 'SSH']).join(', ');
      bodyRsync.innerHTML = `
        <div style="display:flex; flex-direction:column; gap:6px;">
          <div><strong>Estado:</strong> <span class="badge badge-ok">Listo</span> (${a.rsync.tasks_count} tareas configuradas)</div>
          <div><strong>Deduplicación histórica:</strong> ${escapeHtml(a.rsync.deduplication)}</div>
          <div><strong>Conectores remotos:</strong> ${escapeHtml(protoList)}</div>
        </div>
      `;
    }

    // 5. Descubrimiento de Red (WSD)
    const badgeWsdd2 = document.getElementById('app-badge-wsdd2');
    const bodyWsdd2 = document.getElementById('app-body-wsdd2');
    if (badgeWsdd2) {
      badgeWsdd2.className = a.wsdd2.active ? 'badge badge-ok' : 'badge badge-err';
      badgeWsdd2.textContent = a.wsdd2.active ? '● En ejecución' : '○ Detenido';
    }
    if (bodyWsdd2) {
      bodyWsdd2.innerHTML = `
        <div style="display:flex; flex-direction:column; gap:6px;">
          <div><strong>Estado de red:</strong> ${a.wsdd2.active ? '<span class="badge badge-ok">Visible en red</span>' : '<span class="badge badge-err">No visible</span>'} (WSD / LLMNR)</div>
          <div><strong>Demonios:</strong> WSDD2 ${a.wsdd2.wsdd_active ? '<span class="badge badge-ok">Activo</span>' : '<span class="badge badge-err">Inactivo</span>'} | nmbd ${a.wsdd2.nmbd_active ? '<span class="badge badge-ok">Activo</span>' : '<span class="badge badge-err">Inactivo</span>'}</div>
          <div><strong>Compatibilidad:</strong> Detección instantánea en explorador de Windows 10/11</div>
        </div>
      `;
    }

    // 6. Consejero de Seguridad
    const badgeSecurity = document.getElementById('app-badge-security');
    const bodySecurity = document.getElementById('app-body-security');
    if (badgeSecurity) {
      badgeSecurity.className = a.security.active ? 'badge badge-ok' : 'badge badge-warn';
      badgeSecurity.textContent = a.security.active ? '● Protegido' : '● Parcial';
    }
    if (bodySecurity) {
      bodySecurity.innerHTML = `
        <div style="display:flex; flex-direction:column; gap:6px;">
          <div><strong>Estado del sistema:</strong> ${a.security.active ? '<span class="badge badge-ok">Protegido</span>' : '<span class="badge badge-warn">Parcial</span>'} (Auditoría en tiempo real)</div>
          <div><strong>Auditoría del Kernel:</strong> ${escapeHtml(a.security.audit_rules)}</div>
          <div><strong>Monitoreo de accesos:</strong> Vigilancia de <code>sudoers</code>, <code>smb.conf</code> y credenciales</div>
        </div>
      `;
    }
    loadSecurityStatus();
    if (typeof loadSystemPackages === 'function') {
      loadSystemPackages();
    }
  } catch (e) {
    // Silencioso ante errores menores de red
  }
}

async function loadSecurityStatus() {
  try {
    const res = await apiFetch('/api/security/status', { silentToast: true });
    const d = res.data || res;
    if (!d || !d.status) return;
    const st = d.status;
    const sys = d.sysctl || {};

    const sysBadge = document.getElementById('sec-sysctl-badge');
    const sysList = document.getElementById('sec-sysctl-list');
    if (sysBadge) {
      const okCount = [
        sys.rp_filter === '2',
        sys.tcp_syncookies === '1',
        sys.kptr_restrict === '2',
        sys.dmesg_restrict === '1',
        sys.yama_ptrace_scope === '2',
      ].filter(Boolean).length;
      sysBadge.className = okCount >= 4 ? 'badge badge-ok' : 'badge badge-warn';
      sysBadge.textContent = `${okCount}/5 controles activos`;
    }
    if (sysList) {
      const row = (label, val, cls, note) => `
        <div class="info-row" style="padding:6px 10px; background:var(--bg-surface); border-radius:6px; border:1px solid var(--border-color); display:flex; justify-content:space-between;">
          <span><code>${escapeHtml(label)}</code></span>
          <span class="badge ${cls}">${escapeHtml(String(val ?? 'n/d'))}${note ? ' (' + escapeHtml(note) + ')' : ''}</span>
        </div>`;
      sysList.innerHTML = [
        row('fs.inotify.max_user_watches', sys.inotify_max_watches, 'badge-ok', 'watches'),
        row('net.ipv4.tcp_keepalive_time', sys.tcp_keepalive_time ? sys.tcp_keepalive_time + 's' : 'n/d', 'badge-blue', ''),
        row('vm.dirty_bytes', sys.vm_dirty_bytes, 'badge-teal', ''),
        row('net.ipv4.conf.all.rp_filter', sys.rp_filter, sys.rp_filter === '2' ? 'badge-ok' : 'badge-warn', sys.rp_filter === '2' ? 'Loose RFC 3704' : ''),
        row('net.ipv4.tcp_syncookies', sys.tcp_syncookies, sys.tcp_syncookies === '1' ? 'badge-ok' : 'badge-warn', sys.tcp_syncookies === '1' ? 'Anti SYN-Flood' : ''),
        row('kernel.kptr_restrict / dmesg', `${sys.kptr_restrict ?? '?'} / ${sys.dmesg_restrict ?? '?'}`, sys.kptr_restrict === '2' ? 'badge-purple' : 'badge-warn', ''),
        row('kernel.yama.ptrace_scope', sys.yama_ptrace_scope, sys.yama_ptrace_scope === '2' ? 'badge-ok' : 'badge-warn', ''),
        row('net.ipv6.conf.all.disable_ipv6', sys.disable_ipv6, sys.disable_ipv6 === '1' ? 'badge-ok' : 'badge-gray', sys.disable_ipv6 === '1' ? 'IPv6 Desactivado' : 'Activo'),
      ].join('');
    }

    const auditBadge = document.getElementById('sec-auditd-badge');
    const auditBody = document.getElementById('sec-auditd-body');
    if (auditBadge) {
      auditBadge.className = st.auditd_active ? 'badge badge-ok' : 'badge badge-warn';
      auditBadge.textContent = st.auditd_active ? 'Activo' : 'Inactivo';
    }
    const privKnown = d.privileged_check !== false;
    const unprivBadge = '<span class="badge badge-gray">No verificable sin privilegios</span>';
    if (auditBody) {
      const auditRulesBadge = !privKnown
        ? unprivBadge
        : (st.audit_rules_present ? '<span class="badge badge-ok">Presentes</span>' : '<span class="badge badge-warn">Pendientes</span>');
      const sudoersBadge = !privKnown
        ? unprivBadge
        : (st.sudoers_synced ? '<span class="badge badge-ok">Sincronizado</span>' : '<span class="badge badge-warn">Revisar</span>');
      auditBody.innerHTML = `
        <p style="margin-bottom:8px; color:var(--text-secondary);">Reglas <code>/etc/audit/rules.d/nas.rules</code>: ${auditRulesBadge}</p>
        <ul style="margin:0; padding-left:18px; color:var(--text-secondary); line-height:1.6;">
          <li>Vigilancia de <code>/etc/sudoers*</code> y <code>/etc/samba/smb.conf</code></li>
          <li>Auditoría de credenciales <code>/etc/backup-credentials/</code></li>
          <li>Sudoers acotado: ${sudoersBadge} · systemd sin AmbientCapabilities: ${st.systemd_hardened ? '<span class="badge badge-ok">OK</span>' : '<span class="badge badge-warn">Revisar</span>'}</li>
        </ul>
      `;
    }

    const aideBadge = document.getElementById('sec-aide-badge');
    const aideBody = document.getElementById('sec-aide-body');
    if (aideBadge) {
      if (!privKnown) {
        aideBadge.className = st.aide_rules_present ? 'badge badge-gray' : 'badge badge-warn';
        aideBadge.textContent = st.aide_rules_present ? 'Reglas listas (BD sin verificar)' : 'No verificable';
      } else {
        aideBadge.className = (st.aide_rules_present && st.fail2ban_active) ? 'badge badge-ok' : 'badge badge-warn';
        aideBadge.textContent = st.aide_db_initialized ? 'AIDE listo' : (st.aide_rules_present ? 'Reglas listas' : 'Revisar');
      }
    }
    if (aideBody) {
      const chip = (ok, label) => `<span class="badge ${ok ? 'badge-ok' : 'badge-gray'}">${escapeHtml(label)}: ${ok ? 'Activo' : 'Inactivo'}</span>`;
      const aideDbLabel = !privKnown
        ? unprivBadge
        : (st.aide_db_initialized ? 'Inicializada' : 'Sin inicializar');
      const aideRulesLabel = !privKnown
        ? (st.aide_rules_present ? 'OK' : 'Sin verificar')
        : (st.aide_rules_present ? 'OK' : 'Falta');
      aideBody.innerHTML = `
        <div style="display:flex; flex-wrap:wrap; gap:6px; margin-bottom:8px;">
          ${chip(st.fail2ban_active, 'Fail2ban')}
          ${chip(st.unattended_upgrades_configured, 'Parches OS')}
          ${chip(st.sleep_masked, 'Anti-suspensión ACPI')}
          ${chip(st.firewall_active, `Firewall (${st.firewall_backend || 'ufw'})`)}
          ${chip(st.ssh_hardened, 'SSH llave obligatoria')}
        </div>
        <div class="text-muted">Base AIDE <code>/var/lib/aide/aide.db</code>: ${aideDbLabel} · Exclusiones <code>75_aide_nas</code>: ${aideRulesLabel}</div>
      `;
    }
  } catch (e) {
    // Silencioso si no hay permisos o red
  }
}

/**
 * Alterna entre las pestañas de Aplicaciones y Actualizaciones:
 * 'components' | 'packages' | 'updates' | 'security'
 */
function switchApplicationsTab(tabName) {
  const tabs = ['components', 'packages', 'updates', 'security'];
  tabs.forEach(t => {
    const btn = document.getElementById(`apps-tab-btn-${t}`);
    const panel = document.getElementById(`apps-panel-${t}`);
    if (btn) {
      btn.classList.toggle('active', t === tabName);
    }
    if (panel) {
      panel.style.display = (t === tabName) ? 'block' : 'none';
    }
  });
  if (tabName === 'packages') {
    loadSystemPackages();
  } else if (tabName === 'security' && typeof loadSecurityStatus === 'function') {
    loadSecurityStatus();
    if (typeof loadSystemPackages === 'function') {
      loadSystemPackages();
    }
    if (typeof loadSecurityAuditState === 'function') {
      loadSecurityAuditState();
    }
  }
}

/**
 * Comprueba de forma interactiva las actualizaciones y el estado de componentes,
 * con feedback visual en el botón y notificación toast.
 */
async function triggerSystemUpdatesCheck(btn) {
  const targetBtn = btn || document.getElementById('btn-refresh-applications');
  if (targetBtn) {
    targetBtn.disabled = true;
    targetBtn.classList.add('is-loading');
  }
  try {
    await Promise.all([loadUpdates(), loadApplications()]);
    showToast('Estado de componentes y repositorio actualizado.', 'info');
  } catch (e) {
    showToast('Error al comprobar versiones: ' + (e?.message || e), 'error');
  } finally {
    if (targetBtn) {
      targetBtn.disabled = false;
      targetBtn.classList.remove('is-loading');
    }
  }
}

/**
 * Renderiza la tabla de sesiones SMB concurrentes en el modal.
 */
function renderSambaSessionsTable(sessions) {
  const tbody = document.getElementById('tbody-samba-sessions');
  if (!tbody) return;
  if (!sessions || sessions.length === 0) {
    tbody.innerHTML = `
      <tr>
        <td colspan="7" style="text-align:center; padding:24px; color:var(--text-muted);">
          No hay sesiones SMB activas en este momento.
        </td>
      </tr>
    `;
    return;
  }
  tbody.innerHTML = sessions.map(s => `
    <tr>
      <td><code>${escapeHtml(String(s.pid || '-'))}</code></td>
      <td><strong>${escapeHtml(String(s.username || '-'))}</strong></td>
      <td><code>${escapeHtml(String(s.group || '-'))}</code></td>
      <td><span style="font-family:monospace; font-size:12px;">${escapeHtml(String(s.machine || '-'))}</span></td>
      <td><span class="badge badge-blue">${escapeHtml(String(s.protocol || 'SMB3'))}</span></td>
      <td>${s.encryption && s.encryption !== '-' ? `<span class="badge badge-ok">${escapeHtml(String(s.encryption))}</span>` : '<span style="color:var(--text-muted);">-</span>'}</td>
      <td>${s.signing && s.signing !== '-' ? `<span class="badge badge-teal">${escapeHtml(String(s.signing))}</span>` : '<span style="color:var(--text-muted);">-</span>'}</td>
    </tr>
  `).join('');
}

/**
 * Abre el modal de sesiones SMB concurrentes y refresca la información.
 */
function openSambaSessionsModal() {
  if (window.LAST_SAMBA_SESSIONS) {
    renderSambaSessionsTable(window.LAST_SAMBA_SESSIONS);
  } else {
    loadApplications();
  }
  openModal('modal-samba-sessions');
}

/**
 * Recarga de forma rápida y segura el servicio Samba smbd sin interrumpir conexiones.
 */
async function reloadSambaService(btn) {
  const targetBtn = btn || document.getElementById('btn-reload-samba');
  if (targetBtn) {
    targetBtn.disabled = true;
    targetBtn.classList.add('is-loading');
  }
  try {
    await manageServiceAction('smbd', 'reload');
    await loadApplications();
  } finally {
    if (targetBtn) {
      targetBtn.disabled = false;
      targetBtn.classList.remove('is-loading');
    }
  }
}

/**
 * Recarga el servicio web nativo nas-web para aplicar cambios de configuración.
 */
async function reloadWebService(btn) {
  const targetBtn = btn || document.getElementById('btn-reload-web');
  if (targetBtn) {
    targetBtn.disabled = true;
    targetBtn.classList.add('is-loading');
  }
  try {
    await manageServiceAction('nas-web', 'restart');
    await loadApplications();
  } finally {
    if (targetBtn) {
      targetBtn.disabled = false;
      targetBtn.classList.remove('is-loading');
    }
  }
}

/**
 * Reinicia el servicio de descubrimiento de red WSDD2 en clientes Windows 10/11.
 */
async function restartWsddService(btn) {
  const targetBtn = btn || document.getElementById('btn-restart-wsdd');
  if (targetBtn) {
    targetBtn.disabled = true;
    targetBtn.classList.add('is-loading');
  }
  try {
    await manageServiceAction('wsdd2', 'restart');
    await loadApplications();
  } finally {
    if (targetBtn) {
      targetBtn.disabled = false;
      targetBtn.classList.remove('is-loading');
    }
  }
}

/**
 * Inicia o audita el proceso de BTRFS Scrub contra Bit Rot directamente desde la tarjeta.
 */
async function triggerBtrfsScrub(btn) {
  const targetBtn = btn || document.getElementById('btn-scrub-btrfs');
  if (targetBtn) {
    targetBtn.disabled = true;
    targetBtn.classList.add('is-loading');
  }
  try {
    if (typeof runStorageScrub === 'function') {
      await runStorageScrub();
    }
    await loadApplications();
  } finally {
    if (targetBtn) {
      targetBtn.disabled = false;
      targetBtn.classList.remove('is-loading');
    }
  }
}

let _secAuditPollTimer = null;
let _secQuickChecksCache = [];
let _secLynisWarningsCache = [];
let _secLynisSuggestionsCache = [];

function openSecFindingModal(source, idx) {
  const titleEl = document.getElementById('sec-finding-modal-title');
  const badgeEl = document.getElementById('sec-finding-modal-badge');
  const detailEl = document.getElementById('sec-finding-modal-detail');
  const expEl = document.getElementById('sec-finding-modal-explanation');
  const remEl = document.getElementById('sec-finding-modal-remediation');

  let title = 'Detalle de seguridad';
  let badgeCls = 'badge-gray';
  let badgeTxt = 'Info';
  let detail = '';
  let explanation = '';
  let remediation = 'Sin acción adicional requerida.';

  if (source === 'quick') {
    const c = _secQuickChecksCache[idx];
    if (!c) return;
    title = c.title || 'Control de seguridad';
    badgeCls = c.status === 'ok' ? 'badge-ok' : (c.status === 'warn' ? 'badge-warn' : 'badge-err');
    badgeTxt = c.status === 'ok' ? 'Correcto' : (c.status === 'warn' ? 'Revisar' : 'Fallo');
    detail = c.detail || '';
    explanation = c.explanation || 'Evaluación directa sobre la configuración actual del sistema.';
    remediation = c.remediation || 'Mantén monitoreado este control periódicamente.';
  } else if (source === 'lynis_warn' || source === 'lynis_sug') {
    const list = source === 'lynis_warn' ? _secLynisWarningsCache : _secLynisSuggestionsCache;
    const item = list[idx];
    if (!item) return;
    title = `${item.test_id || 'LYNIS'} · ${item.message || ''}`;
    badgeCls = source === 'lynis_warn' ? 'badge-warn' : 'badge-blue';
    badgeTxt = source === 'lynis_warn' ? 'Advertencia Lynis' : 'Mejora sugerida';
    detail = item.message || '';
    explanation = item.explanation || 'Hallazgo detectado durante el análisis integral del sistema con Lynis.';
    remediation = item.detail || 'Evalúa si aplica al rol de este servidor NAS antes de modificar archivos del sistema.';
  } else {
    return;
  }

  if (titleEl) titleEl.textContent = title;
  if (badgeEl) {
    badgeEl.className = `badge ${badgeCls}`;
    badgeEl.textContent = badgeTxt;
  }
  if (detailEl) detailEl.textContent = detail;
  if (expEl) expEl.textContent = explanation;
  if (remEl) remEl.textContent = remediation;
  openModal('modal-sec-finding-detail');
}

function setSecurityAuditButtonsDisabled(disabled) {
  ['btn-sec-audit-quick', 'btn-sec-audit-lynis', 'btn-sec-audit-aide', 'btn-sec-audit-aide-init'].forEach(id => {
    const b = document.getElementById(id);
    if (b) b.disabled = Boolean(disabled);
  });
}

function renderSecurityAuditState(st) {
  if (!st || typeof st !== 'object') return;
  const runBadge = document.getElementById('sec-audit-running-badge');
  const progBox = document.getElementById('sec-audit-progress-box');
  const progText = document.getElementById('sec-audit-progress-text');
  const errBox = document.getElementById('sec-audit-error-box');
  const errText = document.getElementById('sec-audit-error-text');
  const quickScoreEl = document.getElementById('sec-audit-quick-score');
  const quickListEl = document.getElementById('sec-audit-quick-list');
  const aideSumEl = document.getElementById('sec-audit-aide-summary');
  const lynisScoreEl = document.getElementById('sec-audit-lynis-score');
  const lynisBodyEl = document.getElementById('sec-audit-lynis-body');

  const running = Boolean(st.running);
  setSecurityAuditButtonsDisabled(running);

  if (runBadge) {
    runBadge.className = running ? 'badge badge-blue' : 'badge badge-ok';
    runBadge.textContent = running ? `Ejecutando (${st.active_mode || 'audit'})` : 'Listo';
  }
  if (progBox && progText) {
    progBox.style.display = running ? 'flex' : 'none';
    progText.textContent = running
      ? `Auditoría «${st.active_mode || 'lynis'}» ejecutándose en segundo plano con prioridad baja...`
      : '';
  }
  if (errBox && errText) {
    if (st.last_error) {
      errBox.style.display = 'flex';
      errText.textContent = st.last_error;
    } else {
      errBox.style.display = 'none';
      errText.textContent = '';
    }
  }

  if (st.quick && quickScoreEl && quickListEl) {
    const score = Number(st.quick.score || 0);
    quickScoreEl.className = `badge ${score >= 85 ? 'badge-ok' : (score >= 60 ? 'badge-warn' : 'badge-err')}`;
    quickScoreEl.textContent = `${score}/100`;
    const checks = Array.isArray(st.quick.checks) ? st.quick.checks : [];
    _secQuickChecksCache = checks;
    quickListEl.innerHTML = checks.map((c, idx) => {
      const cls = c.status === 'ok' ? 'badge-ok' : (c.status === 'warn' ? 'badge-warn' : 'badge-err');
      const lbl = c.status === 'ok' ? 'OK' : (c.status === 'warn' ? 'Revisar · ¿Por qué?' : 'Fallo · ¿Por qué?');
      return `<div data-sec-source="quick" data-sec-idx="${idx}" style="cursor:pointer; display:flex; justify-content:space-between; align-items:center; gap:8px; border-bottom:1px solid var(--border-color); padding:5px 4px; border-radius:4px;" title="Haz clic para ver la explicación en español">
        <div><strong>${escapeHtml(c.title)}</strong><div class="text-muted" style="font-size:11px;">${escapeHtml(c.detail)}</div></div>
        <button type="button" class="badge ${cls}" style="flex-shrink:0; border:none; cursor:pointer;">${lbl}</button>
      </div>`;
    }).join('');

    quickListEl.querySelectorAll('[data-sec-source="quick"]').forEach(row => {
      row.addEventListener('click', () => {
        openSecFindingModal('quick', Number(row.dataset.secIdx));
      });
    });
  }

  if (aideSumEl) {
    const tools = st.tools || {};
    if (st.aide) {
      const a = st.aide;
      const badgeCls = a.status === 'clean' ? 'badge-ok' : (a.status === 'changes' ? 'badge-warn' : 'badge-err');
      const samples = Array.isArray(a.sample_entries) && a.sample_entries.length > 0
        ? `<div style="margin-top:6px; font-family:monospace; font-size:11px; max-height:90px; overflow:auto;">${a.sample_entries.map(s => escapeHtml(s)).join('<br>')}</div>`
        : '';
      aideSumEl.innerHTML = `<span class="badge ${badgeCls}">AIDE: ${escapeHtml(a.status === 'clean' ? 'Sin cambios' : a.status)}</span> ${escapeHtml(a.summary || '')}${samples}`;
    } else {
      const dbTxt = tools.aide_db_initialized ? 'Base inicializada' : 'Base sin inicializar (pulsa «Inicializar BD AIDE»)';
      aideSumEl.textContent = `Estado AIDE: ${tools.aide_installed ? dbTxt : 'Binario AIDE pendiente'}`;
    }
  }

  if (lynisScoreEl && lynisBodyEl) {
    if (st.lynis) {
      const l = st.lynis;
      const idx = l.hardening_index;
      if (idx !== null && idx !== undefined) {
        lynisScoreEl.className = `badge ${idx >= 75 ? 'badge-ok' : (idx >= 55 ? 'badge-warn' : 'badge-err')}`;
        lynisScoreEl.textContent = `${idx}/100`;
      } else {
        lynisScoreEl.className = 'badge badge-blue';
        lynisScoreEl.textContent = 'Completado';
      }
      const warnings = Array.isArray(l.warnings) ? l.warnings : [];
      const suggestions = Array.isArray(l.suggestions) ? l.suggestions : [];
      _secLynisWarningsCache = warnings;
      _secLynisSuggestionsCache = suggestions;
      const warnHtml = warnings.length > 0
        ? `<div style="margin-top:6px;"><strong style="color:var(--accent-danger);">Advertencias (${l.warnings_count || warnings.length}):</strong><ul style="margin:4px 0 0 0; padding:0; list-style:none; display:flex; flex-direction:column; gap:4px;">${warnings.slice(0, 8).map((w, i) => `<li data-sec-source="lynis_warn" data-sec-idx="${i}" style="cursor:pointer; padding:4px 6px; border-radius:4px; border:1px solid var(--border-subtle); display:flex; justify-content:space-between; gap:6px; align-items:center;"><span><code>${escapeHtml(w.test_id)}</code> ${escapeHtml(w.message)}</span><span class="badge badge-warn" style="flex-shrink:0;">Ver por qué</span></li>`).join('')}</ul></div>`
        : '<div style="margin-top:6px; color:var(--accent-success-text);">Sin advertencias críticas reportadas por Lynis.</div>';
      const sugHtml = suggestions.length > 0
        ? `<div style="margin-top:6px;"><strong>Mejoras recomendadas (${l.suggestions_count || suggestions.length}):</strong><ul style="margin:4px 0 0 0; padding:0; list-style:none; color:var(--text-secondary); display:flex; flex-direction:column; gap:4px;">${suggestions.slice(0, 6).map((s, i) => `<li data-sec-source="lynis_sug" data-sec-idx="${i}" style="cursor:pointer; padding:4px 6px; border-radius:4px; border:1px solid var(--border-subtle); display:flex; justify-content:space-between; gap:6px; align-items:center;"><span><code>${escapeHtml(s.test_id)}</code> ${escapeHtml(s.message)}</span><span class="badge badge-gray" style="flex-shrink:0;">Explicación</span></li>`).join('')}</ul></div>`
        : '';
      lynisBodyEl.innerHTML = `<div>${escapeHtml(l.summary || '')}</div>${warnHtml}${sugHtml}`;

      lynisBodyEl.querySelectorAll('[data-sec-source]').forEach(el => {
        el.addEventListener('click', () => {
          openSecFindingModal(el.dataset.secSource, Number(el.dataset.secIdx));
        });
      });
    } else {
      const tools = st.tools || {};
      lynisScoreEl.className = 'badge badge-gray';
      lynisScoreEl.textContent = tools.lynis_installed ? 'Lynis listo' : 'Auto-instalable';
    }
  }
}

async function loadSecurityAuditState() {
  if (_secAuditPollTimer) {
    clearTimeout(_secAuditPollTimer);
    _secAuditPollTimer = null;
  }
  try {
    const res = await apiFetch('/api/security/audit', { silentToast: true });
    const st = res.data || res;
    renderSecurityAuditState(st);
    if (st && st.running && (AppState.activeView === 'applications' || AppState.activeView === 'updates')) {
      _secAuditPollTimer = setTimeout(loadSecurityAuditState, 3000);
    }
  } catch (e) {
    // Tolerante
  }
}

async function runSecurityAudit(mode) {
  setSecurityAuditButtonsDisabled(true);
  try {
    const res = await apiFetch('/api/security/audit/run', {
      method: 'POST',
      body: JSON.stringify({ mode }),
    });
    const st = res.data || res;
    renderSecurityAuditState(st);
    showToast(res.message || 'Auditoría ejecutada.', mode === 'quick' ? 'success' : 'info', { title: 'Seguridad' });
    if (st && st.running) {
      _secAuditPollTimer = setTimeout(loadSecurityAuditState, 3000);
    }
    if (typeof pollSystemNotifications === 'function') {
      setTimeout(pollSystemNotifications, 1500);
    }
  } catch (e) {
    setSecurityAuditButtonsDisabled(false);
  }
}

window.runSecurityAudit = runSecurityAudit;
window.loadSecurityAuditState = loadSecurityAuditState;

let _packagesOverviewCache = null;
let _packagesPollTimer = null;

function setPackageActionButtonsDisabled(disabled) {
  const btnCheck = document.getElementById('btn-pkg-check');
  const btnAll = document.getElementById('btn-pkg-upgrade-all');
  if (btnCheck) {
    btnCheck.disabled = disabled;
    btnCheck.classList.toggle('is-loading', disabled);
  }
  if (btnAll) {
    const pending = Number(_packagesOverviewCache?.upgradable_count || 0);
    btnAll.disabled = disabled || pending === 0;
  }
}

function renderPackagesTable() {
  const tbody = document.getElementById('pkg-table-body');
  const visEl = document.getElementById('pkg-visible-count');
  if (!tbody) return;
  const overview = _packagesOverviewCache;
  if (!overview || !Array.isArray(overview.packages)) {
    tbody.innerHTML = '<tr><td colspan="4" style="text-align:center;" class="text-muted">Consultando paquetes...</td></tr>';
    return;
  }

  const q = (document.getElementById('pkg-search-input')?.value || '').trim().toLowerCase();
  const mode = document.getElementById('pkg-filter-mode')?.value || 'featured';
  const running = Boolean(overview.running);

  let items = overview.packages.filter(p => {
    if (mode === 'upgradable' && !p.upgradable) return false;
    if (mode === 'featured' && !p.upgradable && !p.is_core) return false;
    if (q) {
      const hay = `${p.name} ${p.summary || ''}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

  if (visEl) {
    visEl.textContent = `Mostrando ${items.length} de ${overview.total_installed || overview.packages.length} paquete(s)`;
  }

  if (items.length === 0) {
    const emptyMsg = mode === 'upgradable'
      ? 'No hay actualizaciones de paquetes pendientes.'
      : 'No se encontraron paquetes con ese filtro.';
    tbody.innerHTML = `<tr><td colspan="4" style="text-align:center;" class="text-muted">${emptyMsg}</td></tr>`;
    return;
  }

  const capped = items.slice(0, 200);
  tbody.innerHTML = capped.map(p => {
    const coreBadge = p.is_core ? '<span class="badge badge-blue" style="font-size:10px; margin-left:6px;">NAS</span>' : '';
    const secBadge = p.security_update ? '<span class="badge badge-err" style="font-size:10px; margin-left:4px;">Seguridad</span>' : '';
    const statusCell = p.upgradable
      ? `<span class="badge badge-warn">Disponible: ${escapeHtml(p.candidate_version || 'nueva')}</span>${secBadge}`
      : '<span class="badge badge-ok">Al día</span>';
    const actionCell = p.upgradable
      ? `<button type="button" class="btn btn-primary btn-sm" data-pkg-upgrade="${escapeHtml(p.name)}" ${running ? 'disabled' : ''}>Actualizar</button>`
      : '<span class="text-muted" style="font-size:11.5px;">-</span>';
    return `<tr>
      <td>
        <div><strong><code>${escapeHtml(p.name)}</code></strong>${coreBadge} <small class="text-muted">(${escapeHtml(p.arch || 'amd64')})</small></div>
        <div class="text-muted" style="font-size:11.5px;">${escapeHtml(p.summary || '')}</div>
      </td>
      <td><code>${escapeHtml(p.installed_version || '-')}</code></td>
      <td>${statusCell}</td>
      <td style="text-align:right;">${actionCell}</td>
    </tr>`;
  }).join('');

  tbody.querySelectorAll('button[data-pkg-upgrade]').forEach(btn => {
    btn.addEventListener('click', () => {
      upgradeSingleSystemPackage(btn.dataset.pkgUpgrade);
    });
  });
}

function renderPackagesOverview(ov) {
  _packagesOverviewCache = ov || null;
  const instEl = document.getElementById('pkg-stat-installed');
  const upgEl = document.getElementById('pkg-stat-upgradable');
  const secEl = document.getElementById('pkg-stat-security');
  const tabBadge = document.getElementById('apps-pkg-pending-badge');
  const banner = document.getElementById('pkg-status-banner');

  const total = Number(ov?.total_installed || 0);
  const upg = Number(ov?.upgradable_count || 0);
  const sec = Number(ov?.security_updates_count || 0);

  if (instEl) instEl.textContent = String(total);
  if (upgEl) {
    upgEl.textContent = String(upg);
    upgEl.style.color = upg > 0 ? 'var(--accent-warn-text)' : 'var(--accent-success-text)';
  }
  if (secEl) {
    secEl.textContent = String(sec);
    secEl.style.color = sec > 0 ? 'var(--accent-danger)' : 'var(--accent-success-text)';
  }
  if (tabBadge) {
    tabBadge.textContent = String(upg);
    tabBadge.className = `badge ${sec > 0 ? 'badge-err' : (upg > 0 ? 'badge-warn' : 'badge-ok')}`;
  }

  setPackageActionButtonsDisabled(Boolean(ov?.running));

  if (banner) {
    if (ov?.running) {
      const m = ov.active_mode === 'check'
        ? 'Sincronizando repositorios APT (apt-get update)...'
        : (ov.active_mode === 'upgrade_one'
            ? `Actualizando paquete '${ov.target_package || ''}' preservando configuración NAS...`
            : 'Actualizando paquetes pendientes en segundo plano (sin autoremove)...');
      banner.innerHTML = `<span class="badge badge-info">En ejecución</span> ${escapeHtml(m)}`;
    } else if (ov?.last_error) {
      banner.innerHTML = `<span class="badge badge-err">Error</span> ${escapeHtml(ov.last_error)}`;
    } else if (ov?.last_summary) {
      const tsTxt = ov.last_checked_at && typeof formatServerTimeMs === 'function'
        ? ` · Última comprobación: ${formatServerTimeMs(ov.last_checked_at * 1000, true)}`
        : '';
      banner.innerHTML = `<span class="badge badge-ok">Listo</span> ${escapeHtml(ov.last_summary)}${escapeHtml(tsTxt)}`;
    }
  }

  renderPackagesTable();
}

async function loadSystemPackages() {
  if (_packagesPollTimer) {
    clearTimeout(_packagesPollTimer);
    _packagesPollTimer = null;
  }
  try {
    const res = await apiFetch('/api/system/packages', { silentToast: true });
    const ov = res.data || res;
    renderPackagesOverview(ov);
    if (ov && ov.running && (AppState.activeView === 'applications' || AppState.activeView === 'updates')) {
      _packagesPollTimer = setTimeout(loadSystemPackages, 2500);
    }
  } catch (e) {
    // Tolerante
  }
}

async function checkSystemPackages() {
  setPackageActionButtonsDisabled(true);
  try {
    const res = await apiFetch('/api/system/packages/check', { method: 'POST' });
    const ov = res.data || res;
    renderPackagesOverview(ov);
    showToast(res.message || 'Comprobando actualizaciones de paquetes...', 'info', { title: 'Programas' });
    if (ov && ov.running) {
      _packagesPollTimer = setTimeout(loadSystemPackages, 2000);
    }
  } catch (e) {
    setPackageActionButtonsDisabled(false);
  }
}

async function upgradeSingleSystemPackage(pkgName) {
  if (!pkgName) return;
  setPackageActionButtonsDisabled(true);
  try {
    const res = await apiFetch('/api/system/packages/upgrade', {
      method: 'POST',
      body: JSON.stringify({ mode: 'one', package: pkgName }),
    });
    const ov = res.data || res;
    renderPackagesOverview(ov);
    showToast(res.message || `Actualizando '${pkgName}'...`, 'info', { title: 'Programas' });
    if (ov && ov.running) {
      _packagesPollTimer = setTimeout(loadSystemPackages, 2500);
    }
  } catch (e) {
    setPackageActionButtonsDisabled(false);
  }
}

async function upgradeAllSystemPackages() {
  setPackageActionButtonsDisabled(true);
  try {
    const res = await apiFetch('/api/system/packages/upgrade', {
      method: 'POST',
      body: JSON.stringify({ mode: 'all' }),
    });
    const ov = res.data || res;
    renderPackagesOverview(ov);
    showToast(res.message || 'Actualización segura de paquetes iniciada.', 'info', { title: 'Programas' });
    if (ov && ov.running) {
      _packagesPollTimer = setTimeout(loadSystemPackages, 2500);
    }
  } catch (e) {
    setPackageActionButtonsDisabled(false);
  }
}

window.loadSystemPackages = loadSystemPackages;
window.checkSystemPackages = checkSystemPackages;
window.upgradeSingleSystemPackage = upgradeSingleSystemPackage;
window.upgradeAllSystemPackages = upgradeAllSystemPackages;
window.renderPackagesTable = renderPackagesTable;

async function confirmRebootServer() {
  const btn = document.getElementById('btn-confirm-reboot');
  if (btn) {
    btn.disabled = true;
    btn.classList.add('is-loading');
  }

  try {
    await apiFetch('/api/system/reboot', { method: 'POST' });
    closeModal('modal-reboot-server');
    showToast('Reinicio del servidor ordenado. La conexión se reanudará en 1-2 minutos.', 'warning');
  } catch (e) {
    // Ya mostrado
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.classList.remove('is-loading');
    }
  }
}

// ==============================================================================
