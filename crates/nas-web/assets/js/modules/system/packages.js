let _packagesOverviewCache = null;
let _packagesPollTimer = null;
let _packagesRunning = false;

function schedulePackagesPoll(delayMs = 2500) {
  if (_packagesPollTimer) {
    clearTimeout(_packagesPollTimer);
    _packagesPollTimer = null;
  }
  if (
    _packagesRunning &&
    !document.hidden &&
    (AppState.activeView === 'applications' || AppState.activeView === 'updates')
  ) {
    _packagesPollTimer = setTimeout(loadSystemPackages, delayMs);
  }
}

document.addEventListener('visibilitychange', () => {
  if (
    !document.hidden &&
    _packagesRunning &&
    (AppState.activeView === 'applications' || AppState.activeView === 'updates')
  ) {
    loadSystemPackages();
  }
});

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
  if (AppState.activeView !== 'applications' && AppState.activeView !== 'updates') {
    return;
  }
  try {
    const res = await apiFetch('/api/system/packages', { silentToast: true });
    const ov = res.data || res;
    _packagesRunning = Boolean(ov && ov.running);
    renderPackagesOverview(ov);
    schedulePackagesPoll(2500);
  } catch (e) {
    // Tolerante
  }
}

async function checkSystemPackages() {
  setPackageActionButtonsDisabled(true);
  try {
    const res = await apiFetch('/api/system/packages/check', { method: 'POST' });
    const ov = res.data || res;
    _packagesRunning = Boolean(ov && ov.running);
    renderPackagesOverview(ov);
    showToast(res.message || 'Comprobando actualizaciones de paquetes...', 'info', { title: 'Programas' });
    schedulePackagesPoll(2000);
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
    _packagesRunning = Boolean(ov && ov.running);
    renderPackagesOverview(ov);
    showToast(res.message || `Actualizando '${pkgName}'...`, 'info', { title: 'Programas' });
    schedulePackagesPoll(2500);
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
    _packagesRunning = Boolean(ov && ov.running);
    renderPackagesOverview(ov);
    showToast(res.message || 'Actualización segura de paquetes iniciada.', 'info', { title: 'Programas' });
    schedulePackagesPoll(2500);
  } catch (e) {
    setPackageActionButtonsDisabled(false);
  }
}

window.loadSystemPackages = loadSystemPackages;
window.checkSystemPackages = checkSystemPackages;
window.upgradeSingleSystemPackage = upgradeSingleSystemPackage;
window.upgradeAllSystemPackages = upgradeAllSystemPackages;
window.renderPackagesTable = renderPackagesTable;
