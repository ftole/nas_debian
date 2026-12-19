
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
