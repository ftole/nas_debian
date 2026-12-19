// 6. Módulo: Central de Respaldos (Backups)
// ==============================================================================
let _backupRefreshTimer = null;
let _backupPollFailures = 0;
let _backupLoadInFlight = false;
let _backupPendingResumeOnShow = false;

document.addEventListener('visibilitychange', () => {
  if (!document.hidden && _backupPendingResumeOnShow && AppState.activeView === 'backups') {
    _backupPendingResumeOnShow = false;
    loadBackups();
  }
});

let _backupsData = [];
let _permanentBackupsData = [];
let _backupSearchQuery = '';
let _prevPermMigrationStates = {};
let _pendingPermMigrate = null;

function filterBackups(val) {
  _backupSearchQuery = typeof val === 'string' ? val : (document.getElementById('backups-search-input')?.value || '');
  renderBackupsTable();
  renderPermanentBackupsTable();
}

function renderBackupsTable() {
  const tbody = document.getElementById('backups-table-body');
  if (!tbody) return;

  if (!_backupsData || _backupsData.length === 0) {
    tbody.innerHTML = '<tr><td colspan="8" style="text-align:center;">No hay tareas de backup programadas actualmente.</td></tr>';
    return;
  }

  const q = (_backupSearchQuery || '').trim().toLowerCase();
  const tasks = q
    ? _backupsData.filter(t => {
        const id = String(t.id || '').toLowerCase();
        const src = String(t.source || '').toLowerCase();
        const dst = String(t.destination || '').toLowerCase();
        const ip = String(t.source_ip || '').toLowerCase();
        const share = String(t.share || '').toLowerCase();
        const path = String(t.path || '').toLowerCase();
        const proto = String(t.protocol || '').toLowerCase();
        return id.includes(q) || src.includes(q) || dst.includes(q) || ip.includes(q) || share.includes(q) || path.includes(q) || proto.includes(q);
      })
    : _backupsData;

  if (tasks.length === 0) {
    tbody.innerHTML = `<tr><td colspan="8" style="text-align:center; color:var(--text-muted); padding:24px 12px;">No se encontraron tareas de respaldo que coincidan con "<strong>${escapeHtml(_backupSearchQuery)}</strong>".</td></tr>`;
    return;
  }

  tbody.innerHTML = tasks.map(t => {
    const isErr = t.last_status === 'Error' || t.last_status === 'FAILED';
    const isCancelled = t.last_status === 'Cancelada' || t.last_status === 'Cancelado';
    const isRunning = Boolean(t.running || t.last_status === 'En curso');
    const statusBadge = t.last_status === 'OK' ? 'badge-ok'
      : (isCancelled ? 'badge-warn'
        : (isErr ? 'badge-err'
          : (isRunning ? 'badge-blue' : 'badge-gray')));
    const pct = Math.max(0, Math.min(100, Number(t.percent || 0)));
    const fillColor = isCancelled ? 'var(--accent-warning)'
      : (isErr ? 'var(--accent-danger)'
        : (isRunning ? 'var(--accent-primary)' : 'var(--accent-success)'));
    const progressSubtitle = isRunning
      ? `${pct}% · ${escapeHtml(t.elapsed || '00:00:00')} / ${escapeHtml(t.remaining || '--:--:--')}${t.speed ? ' · ' + escapeHtml(t.speed) : ''}`
      : (t.last_status === 'OK'
        ? '100% · Completado'
        : (isCancelled
          ? 'Cancelada · Lista para ejecutar'
          : (isErr ? 'Error · Reintentar' : 'Pendiente')));

    const taskSize = t.full_size_formatted || t.size_formatted || t.task_size_formatted || '0 B';
    const mig = t.perm_migration;
    let migBadge = '';
    if (mig && mig.state === 'running') {
      const done = Number(mig.completed_items || 0);
      const tot = Number(mig.total_items || 0);
      migBadge = `<div style="margin-top:4px;"><span class="badge badge-blue" title="${escapeHtml(mig.message || '')}">Migrando permanentes (${done}/${tot})...</span></div>`;
    } else if (mig && mig.state === 'failed') {
      migBadge = `<div style="margin-top:4px;"><span class="badge badge-err" title="${escapeHtml(mig.message || '')}">Error en migración</span></div>`;
    }
    const diskUsage = (t.disk_usage_formatted && t.disk_usage_formatted !== '0 B' && t.disk_usage_formatted !== 'Calculando...')
      ? `Ocupación en disco: ${escapeHtml(t.disk_usage_formatted)}`
      : null;
    const diskText = (t.disk_total_formatted && t.disk_total_formatted !== '')
      ? `Volumen: ${escapeHtml(t.disk_used_formatted)} / ${escapeHtml(t.disk_total_formatted)} (${Math.round(t.disk_used_percent || 0)}%)`
      : (t.disk_summary ? escapeHtml(t.disk_summary) : 'Volumen: N/A');

    return `
    <tr>
      <td><strong>${escapeHtml(t.id)}</strong>${migBadge}</td>
      <td><span class="tag-pill">${escapeHtml(t.protocol)}</span></td>
      <td><code>${escapeHtml(t.source || t.destination || 'N/A')}</code></td>
      <td>${escapeHtml(t.cron_desc)}</td>
      <td>${t.retention} snapshots</td>
      <td>
        <div><strong>${escapeHtml(taskSize)}</strong> <span style="font-size:11px; color:var(--text-muted);">(Respaldo)</span></div>
        ${diskUsage ? `<div style="font-size:11px; color:var(--text-muted); margin-top:2px;">${diskUsage}</div>` : ''}
        <div style="font-size:11px; color:var(--text-muted); margin-top:2px;">
          ${diskText}
        </div>
      </td>
      <td>
        <span class="badge ${statusBadge}">${escapeHtml(t.last_status)}</span>
        <div class="progress-bar-wrap" style="margin-top:5px; height:6px;">
          <div class="progress-bar-fill" style="width:${pct}%; background:${fillColor};"></div>
        </div>
        <div style="font-size:11px; color:var(--text-muted); margin-top:3px;">
          ${progressSubtitle}
        </div>
      </td>
      <td style="text-align:right; white-space:nowrap;">
        ${t.running ? `
          <button class="btn btn-secondary btn-sm" title="Detener respaldo en curso" style="color:var(--accent-danger);" data-task-id="${escapeHtml(t.id)}" onclick="stopBackupTask(this.dataset.taskId)">
            <svg class="icon icon-sm" style="color:var(--accent-danger);"><use href="#icon-stop"></use></svg>
          </button>
        ` : `
          <button class="btn btn-secondary btn-sm" title="Ejecutar ahora" data-task-id="${escapeHtml(t.id)}" onclick="runBackupTask(this.dataset.taskId)">
            <svg class="icon icon-sm" style="color:var(--accent-success);"><use href="#icon-play"></use></svg>
          </button>
        `}
        <button class="btn btn-secondary btn-sm" title="Congelar como permanente (Golden Snapshot)" style="color:var(--accent-warning);" data-task-id="${escapeHtml(t.id)}" onclick="openFreezeModal(this.dataset.taskId)">
          <svg class="icon icon-sm" style="color:var(--accent-warning);"><use href="#icon-shield"></use></svg>
        </button>
        <button class="btn btn-secondary btn-sm" title="Editar tarea" data-task-id="${escapeHtml(t.id)}" onclick="openEditBackup(this.dataset.taskId)">
          <svg class="icon icon-sm"><use href="#icon-edit"></use></svg>
        </button>
        <button class="btn btn-secondary btn-sm" title="Ver bitácora" data-task-id="${escapeHtml(t.id)}" onclick="viewBackupLogs(this.dataset.taskId)">
          <svg class="icon icon-sm"><use href="#icon-file"></use></svg>
        </button>
        <button class="btn btn-secondary btn-sm" title="Eliminar tarea" style="color:var(--accent-danger);" data-task-id="${escapeHtml(t.id)}" onclick="deleteBackupTask(this.dataset.taskId)">
          <svg class="icon icon-sm"><use href="#icon-trash"></use></svg>
        </button>
      </td>
    </tr>
  `;
  }).join('');
}

async function loadBackups() {
  const tbody = document.getElementById('backups-table-body');
  if (!tbody || _backupLoadInFlight) return;
  _backupLoadInFlight = true;

  try {
    const res = await apiFetch('/api/backups');
    const tasks = res.data || [];
    for (const t of tasks) {
      const m = t.perm_migration;
      if (m && _prevPermMigrationStates[t.id] === 'running' && m.state !== 'running') {
        showToast(
          m.message || `Migración permanente de «${t.id}» finalizada.`,
          m.state === 'completed' ? (m.skipped_conflicts > 0 ? 'warning' : 'success') : 'error',
          { title: 'Respaldos permanentes' }
        );
        if (typeof loadPermanentBackups === 'function') loadPermanentBackups();
        if (typeof pollNotifications === 'function') pollNotifications();
      }
      if (m) _prevPermMigrationStates[t.id] = m.state;
    }
    _backupsData = tasks;
    _backupPollFailures = 0;

    renderBackupsTable();

    const anyRunning = tasks.some(t => Boolean(t.running || t.last_status === 'En curso' || t.perm_migration?.state === 'running'));
    const anyCalculating = tasks.some(t => Boolean(t.size_calculating));
    scheduleBackupRefresh(anyRunning, anyCalculating);
  } catch (e) {
    _backupPollFailures = Math.min(_backupPollFailures + 1, 4);
    tbody.innerHTML = `<tr><td colspan="8" style="text-align:center; color:var(--accent-danger);">Error al cargar tareas de backup: ${escapeHtml(e.message)}</td></tr>`;
    const wasRunning = _backupsData.some(t => Boolean(t.running || t.last_status === 'En curso'));
    const wasCalculating = _backupsData.some(t => Boolean(t.size_calculating));
    scheduleBackupRefresh(wasRunning, wasCalculating);
  } finally {
    _backupLoadInFlight = false;
  }
}

function scheduleBackupRefresh(anyRunning, anyCalculating = false) {
  if (_backupRefreshTimer) {
    clearTimeout(_backupRefreshTimer);
    _backupRefreshTimer = null;
  }
  if ((anyRunning || anyCalculating) && AppState.activeView === 'backups') {
    if (document.hidden) {
      _backupPendingResumeOnShow = true;
      return;
    }
    _backupPendingResumeOnShow = false;
    const baseDelay = anyRunning ? 2000 : 4000;
    const delay = Math.min(15000, baseDelay * Math.pow(2, _backupPollFailures));
    _backupRefreshTimer = setTimeout(() => {
      if (AppState.activeView === 'backups' && !document.hidden) loadBackups();
    }, delay);
  } else {
    _backupPendingResumeOnShow = false;
  }
}

async function testBackupConnection() {
  const btn = document.getElementById('btn-test-backup');
  const payload = {
    proto: document.getElementById('bkp-proto').value,
    ip: document.getElementById('bkp-ip').value,
    share: document.getElementById('bkp-share').value,
    path: document.getElementById('bkp-path').value,
    port: 22,
    user: document.getElementById('bkp-user').value,
    password: document.getElementById('bkp-pass').value,
  };
  if (btn) { btn.disabled = true; btn.classList.add('is-loading'); }
  try {
    const res = await apiFetch('/api/backups/test', { method: 'POST', body: JSON.stringify(payload) });
    showToast(res.message || 'Conexión de prueba correcta.', 'success');
  } catch (e) {
    // Ya mostrado por apiFetch
  } finally {
    if (btn) { btn.disabled = false; btn.classList.remove('is-loading'); }
  }
}

function toggleBackupPermanentDest() {
  const checked = document.getElementById('bkp-auto-permanent')?.checked === true;
  const field = document.getElementById('field-bkp-perm-dest-unit');
  if (field) field.style.display = checked ? 'block' : 'none';
}

function toggleEditBackupPermanentDest() {
  const checked = document.getElementById('edit-bkp-auto-permanent')?.checked === true;
  const field = document.getElementById('field-edit-bkp-perm-dest-unit');
  if (field) field.style.display = checked ? 'block' : 'none';
}

function toggleBackupFields() {
  const proto = document.getElementById('bkp-proto').value;
  const shareFld = document.getElementById('field-bkp-share');
  const pathFld = document.getElementById('field-bkp-path');

  if (proto === 'cifs') {
    shareFld.style.display = 'block';
    pathFld.style.display = 'none';
  } else {
    shareFld.style.display = 'none';
    pathFld.style.display = 'block';
  }
}

async function submitNewBackup(event) {
  event.preventDefault();
  const id = document.getElementById('bkp-id').value;
  const proto = document.getElementById('bkp-proto').value;
  const ip = document.getElementById('bkp-ip').value;
  const share = document.getElementById('bkp-share').value;
  const path = document.getElementById('bkp-path').value;
  const user = document.getElementById('bkp-user').value;
  const password = document.getElementById('bkp-pass').value;
  const cron = document.getElementById('bkp-cron').value;
  const retention = parseInt(document.getElementById('bkp-retention').value, 10);
  const dest_unit = document.getElementById('bkp-dest-unit')?.value || 'principal';
  const auto_permanent = document.getElementById('bkp-auto-permanent')?.checked ?? true;
  const perm_dest_unit = auto_permanent ? (document.getElementById('bkp-perm-dest-unit')?.value || '') : '';

  const btn = document.getElementById('btn-submit-new-backup') || event.target.querySelector('button[type="submit"]');
  if (btn) {
    btn.disabled = true;
    btn.classList.add('is-loading');
  }

  try {
    await apiFetch('/api/backups', {
      method: 'POST',
      body: JSON.stringify({
        id,
        proto,
        ip,
        share,
        path,
        user,
        password,
        cron,
        retention,
        dest_unit,
        perm_dest_unit,
        auto_permanent,
      }),
    });

    showToast(`Respaldo «${id}» programado correctamente.`, 'success', { title: 'Respaldos' });
    closeModal('modal-new-backup');
    document.getElementById('form-new-backup').reset();
    toggleBackupPermanentDest();
    loadBackups();
  } catch (e) {
    // Ya mostrado
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.classList.remove('is-loading');
    }
  }
}

let _editBkpPort = 22;
let _editPrevPermUnit = 'principal';

function openEditBackup(id) {
  const t = (_backupsData || []).find(x => x.id === id);
  if (!t) {
    showToast(`No se encontró la tarea de respaldo «${id}».`, 'error', { title: 'Respaldos' });
    return;
  }

  const idEl = document.getElementById('edit-bkp-id');
  if (idEl) idEl.value = t.id;

  const protoStr = (t.protocol || '').toLowerCase();
  const isSsh = protoStr.includes('ssh') || protoStr.includes('linux');
  const proto = isSsh ? 'ssh' : 'cifs';
  const protoEl = document.getElementById('edit-bkp-proto');
  if (protoEl) protoEl.value = proto;

  let ip = t.ip || '';
  let share = t.share || '';
  let path = t.path || '';
  let user = t.user || (isSsh ? 'root' : 'Administrador');
  _editBkpPort = t.port || 22;

  const src = t.source || t.destination || '';
  if (!isSsh) {
    const m = src.match(/^[\/\\]+([^/\\]+)[\/\\]+(.+)$/);
    if (m) {
      if (!ip) ip = m[1];
      if (!share) share = m[2];
    }
  } else {
    const m = src.match(/^([^@]+)@([^:]+)(?::(\d+))?:(.*)$/);
    if (m) {
      if (!t.user) user = m[1];
      if (!ip) ip = m[2];
      if (m[3]) _editBkpPort = parseInt(m[3], 10);
      if (!path) path = m[4];
    }
  }

  const ipEl = document.getElementById('edit-bkp-ip');
  if (ipEl) ipEl.value = ip;
  const shareEl = document.getElementById('edit-bkp-share');
  if (shareEl) shareEl.value = share;
  const pathEl = document.getElementById('edit-bkp-path');
  if (pathEl) pathEl.value = path;
  const userEl = document.getElementById('edit-bkp-user');
  if (userEl) userEl.value = user;
  const passEl = document.getElementById('edit-bkp-pass');
  if (passEl) passEl.value = '';

  const cronEl = document.getElementById('edit-bkp-cron');
  if (cronEl && t.cron) {
    if (cronEl.querySelector(`option[value="${t.cron}"]`)) {
      cronEl.value = t.cron;
    } else {
      let customOpt = cronEl.querySelector('option[data-custom="1"]');
      if (!customOpt) {
        customOpt = document.createElement('option');
        customOpt.setAttribute('data-custom', '1');
        cronEl.appendChild(customOpt);
      }
      customOpt.value = t.cron;
      customOpt.textContent = `Personalizado (${t.cron})`;
      cronEl.value = t.cron;
    }
  }

  const retEl = document.getElementById('edit-bkp-retention');
  if (retEl) retEl.value = t.retention || 30;

  const unitEl = document.getElementById('edit-bkp-dest-unit');
  if (unitEl) {
    const curr = t.dest_unit || 'principal';
    if (_storageUnitsData && _storageUnitsData.length > 0) {
      unitEl.innerHTML = _storageUnitsData.map(u => {
        const label = typeof formatUnitOptionLabel === 'function'
          ? formatUnitOptionLabel(u)
          : `${escapeHtml(u.name)} (${escapeHtml(u.path)})`;
        return `<option value="${escapeHtml(u.id)}" ${u.id === curr ? 'selected' : ''}>${label}</option>`;
      }).join('');
    }
    if (curr && !Array.from(unitEl.options).some(opt => opt.value === curr)) {
      const opt = document.createElement('option');
      opt.value = curr;
      opt.textContent = `Unidad no montada (${curr})`;
      unitEl.appendChild(opt);
    }
    unitEl.value = curr;
  }

  const autoPermEl = document.getElementById('edit-bkp-auto-permanent');
  if (autoPermEl) {
    autoPermEl.checked = t.auto_permanent !== false;
  }

  const permUnitEl = document.getElementById('edit-bkp-perm-dest-unit');
  if (permUnitEl) {
    const histUnit = t.dest_unit || 'principal';
    const rawPerm = t.perm_dest_unit || histUnit;
    _editPrevPermUnit = rawPerm;
    const selectedPerm = rawPerm === histUnit ? '' : rawPerm;
    if (typeof buildPermanentUnitOptionsHtml === 'function' && Array.isArray(_storageUnitsData) && _storageUnitsData.length > 0) {
      permUnitEl.innerHTML = buildPermanentUnitOptionsHtml(_storageUnitsData, selectedPerm);
    }
    if (selectedPerm && !Array.from(permUnitEl.options).some(opt => opt.value === selectedPerm)) {
      const opt = document.createElement('option');
      opt.value = selectedPerm;
      opt.textContent = `Unidad no montada (${selectedPerm})`;
      permUnitEl.appendChild(opt);
    }
    permUnitEl.value = selectedPerm;
  }

  toggleEditBackupFields();
  toggleEditBackupPermanentDest();
  openModal('modal-edit-backup');
}
window.editBackup = openEditBackup;
window.openEditBackup = openEditBackup;

function toggleEditBackupFields() {
  const proto = document.getElementById('edit-bkp-proto')?.value || 'cifs';
  const fShare = document.getElementById('field-edit-bkp-share');
  const fPath = document.getElementById('field-edit-bkp-path');
  if (fShare) fShare.style.display = (proto === 'cifs') ? 'block' : 'none';
  if (fPath) fPath.style.display = (proto === 'ssh') ? 'block' : 'none';
}

function openPermMigrateModal(context) {
  _pendingPermMigrate = context;
  const taskEl = document.getElementById('perm-mig-task-name');
  const sumEl = document.getElementById('perm-mig-summary');
  const warnEl = document.getElementById('perm-mig-warning');
  const skipBtn = document.getElementById('btn-perm-migrate-skip');
  const confirmBtn = document.getElementById('btn-confirm-perm-migrate');

  const taskId = context.id || '';
  const candidates = Array.isArray(context.candidates) ? context.candidates : [];
  if (taskEl) taskEl.textContent = taskId;
  if (skipBtn) skipBtn.style.display = context.mode === 'edit' ? '' : 'none';

  let allSpaceOk = true;
  const warnings = [];
  if (sumEl) {
    sumEl.innerHTML = candidates.map(c => {
      if (!c.has_sufficient_space) allSpaceOk = false;
      if (c.warning) warnings.push(c.warning);
      return `<div style="margin-bottom:6px;">
        <div><strong>Origen:</strong> <code>${escapeHtml(c.source_unit)}</code> (${c.items_count} copia(s) · <strong>${escapeHtml(c.physical_formatted)}</strong>)</div>
        <div><strong>Destino:</strong> <code>${escapeHtml(c.target_unit)}</code> (Libre: <strong>${escapeHtml(c.dest_free_formatted)}</strong>)</div>
      </div>`;
    }).join('');
  }

  if (warnEl) {
    if (warnings.length > 0) {
      warnEl.textContent = warnings.join(' ');
      warnEl.style.display = 'block';
    } else {
      warnEl.textContent = '';
      warnEl.style.display = 'none';
    }
  }
  if (confirmBtn) {
    confirmBtn.disabled = !allSpaceOk;
    confirmBtn.title = allSpaceOk
      ? 'Iniciar migración en segundo plano'
      : 'Espacio insuficiente en la unidad destino';
  }
  openModal('modal-perm-migrate');
}

async function applyBackupUpdateAndMigrate(payload, candidates, targetUnit, shouldMigrate) {
  if (payload) {
    const updatePayload = shouldMigrate
      ? { ...payload, skip_initial_freeze: true }
      : payload;
    const res = await apiFetch('/api/backups/update', {
      method: 'POST',
      body: JSON.stringify(updatePayload),
    });
    if (!shouldMigrate) {
      showToast(res.message || `Respaldo «${payload.id}» actualizado correctamente.`, 'success', { title: 'Respaldos' });
    }
  }

  if (shouldMigrate && Array.isArray(candidates) && candidates.length > 0) {
    const taskId = payload ? payload.id : _pendingPermMigrate?.id;
    let started = 0;
    for (const c of candidates) {
      const mRes = await apiFetch('/api/backups/migrate-permanent', {
        method: 'POST',
        body: JSON.stringify({
          id: taskId,
          source_unit: c.source_unit,
          target_unit: targetUnit || c.target_unit,
        }),
      });
      started += 1;
      showToast(
        mRes.message || `Migración permanente de «${taskId}» iniciada en segundo plano.`,
        'info',
        { title: 'Respaldos permanentes' }
      );
    }
    if (started > 0) {
      _prevPermMigrationStates[taskId] = 'running';
    }
  }

  closeModal('modal-perm-migrate');
  closeModal('modal-edit-backup');
  loadBackups();
  if (typeof loadPermanentBackups === 'function') loadPermanentBackups();
  if (typeof pollNotifications === 'function') pollNotifications();
}

async function confirmPermanentMigrationDecision(shouldMigrate) {
  const ctx = _pendingPermMigrate;
  if (!ctx) {
    closeModal('modal-perm-migrate');
    return;
  }
  const btn = shouldMigrate
    ? document.getElementById('btn-confirm-perm-migrate')
    : document.getElementById('btn-perm-migrate-skip');
  if (btn) { btn.disabled = true; btn.classList.add('is-loading'); }
  try {
    await applyBackupUpdateAndMigrate(ctx.payload || null, ctx.candidates, ctx.targetUnit, shouldMigrate);
    _pendingPermMigrate = null;
  } catch (e) {
    // apiFetch ya muestra el mensaje amigable
  } finally {
    if (btn) { btn.disabled = false; btn.classList.remove('is-loading'); }
  }
}

async function promptMigrateExistingPermanent(taskId) {
  const t = (_backupsData || []).find(x => x.id === taskId);
  const destUnit = t?.dest_unit || 'principal';
  const permUnit = t?.perm_dest_unit || destUnit;
  try {
    const prev = await apiFetch('/api/backups/migrate-permanent/preview', {
      method: 'POST',
      body: JSON.stringify({
        id: taskId,
        dest_unit: destUnit,
        perm_dest_unit: permUnit === destUnit ? '' : permUnit,
        auto_permanent: true,
      }),
    });
    const d = prev.data || prev;
    if (!d.needs_prompt || !Array.isArray(d.candidates) || d.candidates.length === 0) {
      showToast(`No hay respaldos permanentes pendientes por migrar para «${taskId}».`, 'info', { title: 'Respaldos permanentes' });
      return;
    }
    openPermMigrateModal({
      mode: 'migrate-only',
      id: taskId,
      targetUnit: d.target_unit,
      candidates: d.candidates,
    });
  } catch (e) {
    // apiFetch ya muestra el error
  }
}

async function submitEditBackup(event) {
  event.preventDefault();
  const id = document.getElementById('edit-bkp-id').value;
  const proto = document.getElementById('edit-bkp-proto').value;
  const ip = document.getElementById('edit-bkp-ip').value;
  const share = document.getElementById('edit-bkp-share')?.value || '';
  const path = document.getElementById('edit-bkp-path')?.value || '';
  const user = document.getElementById('edit-bkp-user').value;
  const password = document.getElementById('edit-bkp-pass').value;
  const cron = document.getElementById('edit-bkp-cron').value;
  const retention = parseInt(document.getElementById('edit-bkp-retention').value, 10) || 30;
  const dest_unit = document.getElementById('edit-bkp-dest-unit')?.value || 'principal';
  const auto_permanent = document.getElementById('edit-bkp-auto-permanent')?.checked ?? true;
  const perm_dest_unit = auto_permanent ? (document.getElementById('edit-bkp-perm-dest-unit')?.value || '') : '';

  const btn = document.getElementById('btn-submit-edit-backup') || event.target.querySelector('button[type="submit"]');
  if (btn) { btn.disabled = true; btn.classList.add('is-loading'); }

  try {
    const payload = {
      id,
      proto,
      ip,
      share,
      path,
      user,
      password,
      cron,
      retention,
      dest_unit,
      perm_dest_unit,
      auto_permanent,
    };
    if (proto === 'ssh' && _editBkpPort) {
      payload.port = _editBkpPort;
    }

    const effectiveNewPerm = auto_permanent ? (perm_dest_unit || dest_unit || 'principal') : '';
    if (auto_permanent && effectiveNewPerm && effectiveNewPerm !== _editPrevPermUnit) {
      const prev = await apiFetch('/api/backups/migrate-permanent/preview', {
        method: 'POST',
        body: JSON.stringify({
          id,
          dest_unit,
          perm_dest_unit,
          auto_permanent,
        }),
      });
      const d = prev.data || prev;
      if (d.needs_prompt && Array.isArray(d.candidates) && d.candidates.length > 0) {
        openPermMigrateModal({
          mode: 'edit',
          id,
          payload,
          targetUnit: d.target_unit,
          candidates: d.candidates,
        });
        return;
      }
    }

    await applyBackupUpdateAndMigrate(payload, [], effectiveNewPerm, false);
  } catch (e) {
    // Ya mostrado por apiFetch
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.classList.remove('is-loading');
    }
  }
}

async function testEditBackupConnection() {
  const btn = document.getElementById('btn-test-edit-backup');
  const payload = {
    id: document.getElementById('edit-bkp-id').value,
    task_id: document.getElementById('edit-bkp-id').value,
    proto: document.getElementById('edit-bkp-proto').value,
    ip: document.getElementById('edit-bkp-ip').value,
    share: document.getElementById('edit-bkp-share')?.value || '',
    path: document.getElementById('edit-bkp-path')?.value || '',
    port: _editBkpPort || 22,
    user: document.getElementById('edit-bkp-user').value,
    password: document.getElementById('edit-bkp-pass').value,
  };
  if (btn) { btn.disabled = true; btn.classList.add('is-loading'); }
  try {
    const res = await apiFetch('/api/backups/test', {
      method: 'POST',
      body: JSON.stringify(payload),
    });
    showToast(res.message || 'Conexión exitosa con el origen de respaldo.', 'success');
  } catch (e) {
    // Ya mostrado por apiFetch
  } finally {
    if (btn) { btn.disabled = false; btn.classList.remove('is-loading'); }
  }
}
