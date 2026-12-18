// 4. Módulo: Dashboard & Métricas
// ==============================================================================
async function refreshDashboardMetrics() {
  const icon = document.getElementById('icon-refresh-metrics');
  if (icon) icon.classList.add('spin');

  try {
    const [res, unitsRes] = await Promise.all([
      apiFetch('/api/metrics'),
      apiFetch('/api/storage/units', { silentToast: true }).catch(() => null),
    ]);
    const d = res.data || res;

    if (d.system) {
      if (d.system.server_timestamp) {
        _serverClock.timeDiffMs = (d.system.server_timestamp * 1000) - Date.now();
        if (d.system.timezone && d.system.timezone !== _serverClock.tzIana) {
          _serverClock.tzIana = d.system.timezone;
          try {
            _serverClock.formatter = new Intl.DateTimeFormat('en-GB', {
              timeZone: _serverClock.tzIana,
              hour: '2-digit',
              minute: '2-digit',
              second: '2-digit',
              hour12: false
            });
          } catch (e) {
            _serverClock.formatter = null;
          }
        }
        if (typeof d.system.timezone_offset === 'number') {
          _serverClock.tzOffsetSec = d.system.timezone_offset;
        }
        updateServerClockDisplay(d.system.timezone_abbr);
      }
      const ramVal = document.getElementById('kpi-ram-val');
      const ramBar = document.getElementById('kpi-ram-bar');
      if (ramVal) ramVal.innerHTML = `${escapeHtml(String(d.system.ram_used_gb))} GB <small style="font-size:12px; color:var(--text-secondary);">/ ${escapeHtml(String(d.system.ram_total_gb))} GB</small>`;
      if (ramBar) ramBar.style.width = `${d.system.ram_usage_pct}%`;
      const cpuText = document.getElementById('kpi-cpu-text');
      if (cpuText) {
        const cpuPct = (d.system.cpu_usage_pct !== undefined && d.system.cpu_usage_pct !== null) ? d.system.cpu_usage_pct : 0;
        const cpuModel = d.system.cpu_model || 'x86_64';
        cpuText.textContent = `CPU: ${cpuPct}% • ${cpuModel}`;
      }
    }

    if (d.storage) {
      const sVal = document.getElementById('kpi-storage-val');
      const sBar = document.getElementById('kpi-storage-bar');
      const sBadge = document.getElementById('kpi-storage-badge');
      const sAlert = document.getElementById('kpi-storage-alert');
      const sAlertText = document.getElementById('kpi-storage-alert-text');
      const sCard = document.getElementById('kpi-card-storage');

      if (sVal) sVal.innerHTML = `${escapeHtml(String(d.storage.used_gb))} GB <small style="font-size:12px; color:var(--text-secondary);">/ ${escapeHtml(String(d.storage.total_gb))} GB</small>`;
      const pct = Number(d.storage.usage_percent || 0);
      if (sBar) {
        sBar.style.width = `${Math.min(100, Math.max(0, pct))}%`;
      }

      if (pct >= 90) {
        if (sBar) sBar.style.background = 'var(--accent-danger)';
        if (sBadge) {
          sBadge.className = 'badge badge-err';
          sBadge.style.display = 'inline-block';
          sBadge.textContent = `Crítico (${pct}%)`;
        }
        if (sAlert && sAlertText) {
          sAlert.className = 'alert-box alert-box-danger';
          sAlert.style.display = 'flex';
          sAlertText.textContent = `Capacidad crítica superada (${pct}% en uso). A partir del 95% de uso las tareas de respaldo se cancelarán.`;
        }
        if (sCard) sCard.style.borderColor = 'var(--accent-danger)';
      } else if (pct >= 80) {
        if (sBar) sBar.style.background = 'var(--accent-warning)';
        if (sBadge) {
          sBadge.className = 'badge badge-warn';
          sBadge.style.display = 'inline-block';
          sBadge.textContent = `Alerta preventiva (${pct}%)`;
        }
        if (sAlert && sAlertText) {
          sAlert.className = 'alert-box alert-box-warning';
          sAlert.style.display = 'flex';
          sAlertText.textContent = `Umbral preventivo superado (${pct}% en /srv/nas). Al superar el 85%, el sistema generará alertas operativas.`;
        }
        if (sCard) sCard.style.borderColor = 'var(--accent-warning)';
      } else {
        if (sBar) sBar.style.background = 'var(--accent-primary)';
        if (sBadge) {
          sBadge.style.display = 'none';
        }
        if (sAlert) {
          sAlert.style.display = 'none';
        }
        if (sCard) sCard.style.borderColor = '';
      }
    }

    if (d.counts) {
      const bShares = document.getElementById('badge-shares');
      const bBackups = document.getElementById('badge-backups');
      const bUsers = document.getElementById('badge-users');
      if (bShares) bShares.textContent = d.counts.shares;
      if (bBackups) bBackups.textContent = d.counts.backups;
      if (bUsers) bUsers.textContent = d.counts.users;
    }

    if (d.services && Array.isArray(d.services)) {
      const netBadges = document.getElementById('kpi-network-badges');
      if (netBadges) {
        netBadges.innerHTML = d.services
          .filter(s => ['smbd', 'wsdd2', 'nginx', 'nas-web'].includes(s.service))
          .map(s => {
            const label = s.service === 'nas-web' ? 'nas-web (Rust)' : s.service;
            const cls = s.active ? 'badge-ok' : 'badge-danger';
            const statusTxt = s.active ? 'OK' : 'OFF';
            return `<span class="badge ${cls}">${escapeHtml(label)} ${statusTxt}</span>`;
          })
          .join(' ');
      }
    }

    if (unitsRes) {
      const unitsPayload = unitsRes.data || unitsRes;
      renderDashboardExtraUnits(Array.isArray(unitsPayload.units) ? unitsPayload.units : []);
    }

    loadDashboardActivity();
    return true;
  } catch (e) {
    console.error('Error actualizando métricas:', e);
    return false;
  } finally {
    if (icon) setTimeout(() => icon.classList.remove('spin'), 500);
  }
}

async function loadDashboardActivity() {
  const feed = document.getElementById('dashboard-activity-feed');
  if (!feed) return;

  try {
    const res = await apiFetch('/api/logs?limit=5');
    const logs = res.data || [];
    if (logs.length === 0) {
      feed.innerHTML = '<p style="color:var(--text-secondary);">Sin actividad reciente registrada.</p>';
      return;
    }

    feed.innerHTML = logs.map(l => {
      const label = l.action_label || l.event_label || l.action || l.event || l.unit || 'Evento';
      const detail = l.message || (l.target ? `${l.target}` : '');
      const rawBadge = String(l.badge || 'blue');
      const badge = ['ok', 'warn', 'err', 'blue', 'gray'].includes(rawBadge) ? rawBadge : 'blue';
      const tsShort = (l.timestamp || '').substring(11, 19) || l.timestamp || '';
      return `
        <div style="font-size:12px; border-bottom:1px solid var(--border-color); padding:4px 0; display:flex; justify-content:space-between; align-items:center; gap:8px;">
          <div style="display:flex; align-items:center; gap:6px; overflow:hidden; text-overflow:ellipsis; white-space:nowrap;">
            <span class="badge badge-${badge}">${escapeHtml(label)}</span>
            <span style="color:var(--text-secondary);">${escapeHtml(detail)}</span>
          </div>
          <span style="font-size:10.5px; color:var(--text-muted); font-family:monospace; white-space:nowrap;">${escapeHtml(tsShort)}</span>
        </div>
      `;
    }).join('');
  } catch (e) {
    feed.innerHTML = '<p style="color:var(--accent-danger);">No se pudo cargar la actividad reciente.</p>';
  }
}

function renderDashboardExtraUnits(units) {
  const section = document.getElementById('dashboard-extra-units-section');
  const grid = document.getElementById('dashboard-extra-units-grid');
  const countBadge = document.getElementById('dashboard-extra-units-count');
  if (!section || !grid) return;

  const extra = (units || []).filter(u => u && !u.is_main && u.id !== 'principal');
  if (extra.length === 0) {
    section.style.display = 'none';
    grid.innerHTML = '';
    if (countBadge) countBadge.textContent = '0 unidades';
    return;
  }

  section.style.display = '';
  if (countBadge) {
    countBadge.textContent = `${extra.length} ${extra.length === 1 ? 'unidad' : 'unidades'}`;
  }

  const canOpenStorage = Boolean(document.querySelector('.nav-item[data-view="storage"]'));

  grid.innerHTML = extra.map(u => {
    const pct = Math.min(100, Math.max(0, Number(u.usage_percent || 0)));
    const usedGb = escapeHtml(String(u.used_gb ?? 0));
    const totalGb = escapeHtml(String(u.total_gb ?? 0));
    const fsLabel = escapeHtml(String(u.filesystem || 'N/A').toUpperCase());
    const mediaLabel = escapeHtml(String(u.device_type || 'Disco'));
    const unitId = escapeHtml(String(u.id || ''));
    const unitPath = escapeHtml(String(u.path || ''));

    let barColor = 'var(--accent-primary)';
    let borderStyle = '';
    let badgeClass = 'badge badge-ok';
    let badgeText = `Montada (${pct}%)`;

    if (u.is_readonly) {
      barColor = 'var(--accent-danger)';
      borderStyle = 'border-color: var(--accent-danger);';
      badgeClass = 'badge badge-err';
      badgeText = 'Solo lectura';
    } else if (pct >= 90) {
      barColor = 'var(--accent-danger)';
      borderStyle = 'border-color: var(--accent-danger);';
      badgeClass = 'badge badge-err';
      badgeText = `Crítico (${pct}%)`;
    } else if (pct >= 80) {
      barColor = 'var(--accent-warning)';
      borderStyle = 'border-color: var(--accent-warning);';
      badgeClass = 'badge badge-warn';
      badgeText = `Alerta (${pct}%)`;
    }

    const trimMeta = u.supports_trim ? ' • TRIM' : '';
    const extraAlert = u.is_readonly
      ? `<div class="alert-box alert-box-danger" style="margin-top:8px;">
           <svg class="icon icon-sm" style="flex-shrink:0;"><use href="#icon-alert-triangle"></use></svg>
           <span style="font-size:12px;">Unidad montada en solo lectura. Revisa la salud del disco en Almacenamiento.</span>
         </div>`
      : (pct >= 90
          ? `<div class="alert-box alert-box-danger" style="margin-top:8px;">
               <svg class="icon icon-sm" style="flex-shrink:0;"><use href="#icon-alert-triangle"></use></svg>
               <span style="font-size:12px;">Capacidad crítica superada (${pct}%). Libera espacio o migra respaldos.</span>
             </div>`
          : '');

    const cardAttrs = canOpenStorage
      ? 'data-extra-unit-card="1" role="button" tabindex="0" title="Abrir administración de almacenamiento" style="cursor:pointer; ' + borderStyle + '"'
      : `style="${borderStyle}"`;

    return `
      <div class="kpi-card" ${cardAttrs}>
        <div class="kpi-header">
          <span>${unitId} <small style="color:var(--text-muted); font-weight:400;">(${unitPath})</small></span>
          <div style="display:flex; align-items:center; gap:6px;">
            <span class="${badgeClass}" style="font-size:11px;">${escapeHtml(badgeText)}</span>
            <div class="kpi-icon-wrap"><svg class="icon"><use href="#icon-hard-drive"></use></svg></div>
          </div>
        </div>
        <div class="kpi-val">${usedGb} GB <small style="font-size:12px; color:var(--text-secondary);">/ ${totalGb} GB</small></div>
        <div class="progress-bar-wrap">
          <div class="progress-bar-fill" style="width:${pct}%; background:${barColor};"></div>
        </div>
        <div class="kpi-sub">
          <span>Sistema: <strong>${fsLabel}</strong> • ${mediaLabel}${trimMeta}</span>
        </div>
        ${extraAlert}
      </div>
    `;
  }).join('');

  if (canOpenStorage) {
    grid.querySelectorAll('.kpi-card[data-extra-unit-card="1"]').forEach(card => {
      card.addEventListener('click', () => {
        if (typeof switchView === 'function') switchView('storage');
      });
      card.addEventListener('keydown', evt => {
        if ((evt.key === 'Enter' || evt.key === ' ') && typeof switchView === 'function') {
          evt.preventDefault();
          switchView('storage');
        }
      });
    });
  }
}

// ==============================================================================
