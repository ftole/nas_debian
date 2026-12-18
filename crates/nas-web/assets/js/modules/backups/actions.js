
let _pendingRunBackupTaskId = null;
let _pendingStopBackupTaskId = null;

function runBackupTask(taskId) {
  openRunBackupModal(taskId);
}

function openRunBackupModal(taskId) {
  _pendingRunBackupTaskId = taskId;
  const t = (_backupsData || []).find(x => x.id === taskId);

  const idEl = document.getElementById('confirm-run-backup-id');
  const protoEl = document.getElementById('confirm-run-backup-proto');
  const srcEl = document.getElementById('confirm-run-backup-source');
  const destEl = document.getElementById('confirm-run-backup-dest');
  const cronEl = document.getElementById('confirm-run-backup-cron');

  if (idEl) idEl.textContent = taskId;
  if (protoEl) protoEl.textContent = t ? (t.protocol || 'CIFS (Windows)') : 'CIFS (Windows)';
  if (srcEl) srcEl.textContent = t ? (t.source || t.destination || 'N/A') : 'N/A';
  if (destEl) destEl.textContent = t ? (t.dest_path || `/srv/nas/BACKUPS_HISTORICOS/${taskId}`) : `/srv/nas/BACKUPS_HISTORICOS/${taskId}`;
  if (cronEl) cronEl.textContent = t ? (t.cron_desc || t.cron || 'Programado') : 'Programado';

  const btn = document.getElementById('btn-confirm-run-backup');
  if (btn) {
    btn.disabled = false;
    btn.classList.remove('is-loading');
  }

  openModal('modal-run-backup-confirm');
}

async function executeRunBackupConfirm() {
  const taskId = _pendingRunBackupTaskId;
  if (!taskId) return;

  const btn = document.getElementById('btn-confirm-run-backup');
  if (btn) {
    btn.disabled = true;
    btn.classList.add('is-loading');
  }

  try {
    await apiFetch(`/api/backups/${encodeURIComponent(taskId)}/run`, { method: 'POST' });
    showToast(`Se inició el respaldo «${taskId}» en segundo plano.`, 'info', { title: 'Respaldos' });
    closeModal('modal-run-backup-confirm');
    setTimeout(loadBackups, 1200);
    if (typeof pollNotifications === 'function') {
      setTimeout(pollNotifications, 1500);
    }
  } catch (e) {
    // Ya mostrado por apiFetch
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.classList.remove('is-loading');
    }
  }
}

function stopBackupTask(taskId) {
  openStopBackupModal(taskId);
}

function openStopBackupModal(taskId) {
  _pendingStopBackupTaskId = taskId;
  const t = (_backupsData || []).find(x => x.id === taskId);

  const idEl = document.getElementById('confirm-stop-backup-id');
  const progEl = document.getElementById('confirm-stop-backup-progress');
  const elapsedEl = document.getElementById('confirm-stop-backup-elapsed');
  const speedEl = document.getElementById('confirm-stop-backup-speed');

  if (idEl) idEl.textContent = taskId;
  if (progEl) progEl.textContent = t ? `${Math.round(t.percent || 0)}% completado` : 'En ejecución';
  if (elapsedEl) elapsedEl.textContent = t ? (t.elapsed || '00:00:00') : '00:00:00';
  if (speedEl) speedEl.textContent = t ? (t.speed || 'Calculando tasa...') : 'Calculando tasa...';

  const btn = document.getElementById('btn-confirm-stop-backup');
  if (btn) {
    btn.disabled = false;
    btn.classList.remove('is-loading');
  }

  openModal('modal-stop-backup-confirm');
}

async function executeStopBackupConfirm() {
  const taskId = _pendingStopBackupTaskId;
  if (!taskId) return;

  const btn = document.getElementById('btn-confirm-stop-backup');
  if (btn) {
    btn.disabled = true;
    btn.classList.add('is-loading');
  }

  try {
    const res = await apiFetch(`/api/backups/${encodeURIComponent(taskId)}/stop`, { method: 'POST' });
    showToast(`Se canceló el respaldo «${taskId}».`, 'warning', { title: 'Respaldos' });
    closeModal('modal-stop-backup-confirm');
    const task = (_backupsData || []).find(x => x.id === taskId);
    if (task) {
      task.running = false;
      task.last_status = 'Cancelada';
    }
    loadBackups();
    setTimeout(loadBackups, 1200);
    if (typeof pollNotifications === 'function') {
      setTimeout(pollNotifications, 1500);
    }
  } catch (e) {
    // Ya mostrado por apiFetch
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.classList.remove('is-loading');
    }
  }
}

async function viewBackupLogs(taskId) {
  const title = document.getElementById('modal-backup-logs-title');
  const content = document.getElementById('modal-backup-logs-content');
  if (title) title.textContent = `Bitácora de respaldo: ${taskId}`;
  if (content) content.textContent = 'Cargando registro...';

  openModal('modal-backup-logs');

  try {
    const res = await apiFetch(`/api/backups/${encodeURIComponent(taskId)}/logs`);
    if (content) content.textContent = res.data?.logs ?? res.logs ?? 'Sin contenido registrado aún.';
  } catch (e) {
    if (content) content.textContent = 'Error al leer la bitácora: ' + e.message;
  }
}

async function deleteBackupTask(taskId) {
  const confirmed = await confirmModal({
    title: 'Eliminar tarea de backup',
    message: `¿Deseas eliminar la tarea de backup [${taskId}]?`,
    note: 'Los snapshots históricos ya creados se preservarán.',
    confirmLabel: 'Eliminar tarea',
    danger: true,
  });
  if (!confirmed) return;

  try {
    await apiFetch('/api/backups/delete', {
      method: 'POST',
      body: JSON.stringify({ id: taskId }),
    });

    showToast(`Tarea [${taskId}] eliminada.`, 'success');
    loadBackups();
  } catch (e) {
    // Ya mostrado
  }
}

// ==============================================================================
// Respaldos Permanentes (Golden Snapshots) y Restauración
// ==============================================================================
let _activeBackupTab = 'rotative';
let _permDetailTaskId = null;

function extractPermanentUnitLabel(path) {
  const m = String(path || '').match(/\/unidades\/([^/]+)\//);
  return m ? m[1] : 'principal';
}

function isPermanentOnDifferentUnit(actualPath, taskCfg) {
  const configuredDir = taskCfg?.perm_dest_path ? String(taskCfg.perm_dest_path).replace(/\/+$/, '') : '';
  const pathStr = String(actualPath || '');
  return Boolean(configuredDir && pathStr && !pathStr.startsWith(configuredDir + '/'));
}

function groupPermanentBackupsByTask(list) {
  const groups = new Map();
  for (const p of (list || [])) {
    const taskName = p.task || p.task_id || '';
    if (!groups.has(taskName)) {
      groups.set(taskName, []);
    }
    groups.get(taskName).push(p);
  }

  return Array.from(groups.entries())
    .sort((a, b) => a[0].localeCompare(b[0]))
    .map(([taskName, rawItems]) => {
      const items = [...rawItems].sort((a, b) => String(b.name || '').localeCompare(String(a.name || '')));
      const taskCfg = (_backupsData || []).find(t => t.id === taskName) || null;
      const seenTags = new Set();
      const uniqueTags = [];
      const seenUnits = new Set();
      const unitsFound = [];
      let totalFiles = 0;
      let totalBytes = 0;
      let mismatchedCount = 0;

      for (const item of items) {
        if (item.tag) {
          const norm = String(item.tag).trim();
          if (norm && !seenTags.has(norm)) {
            seenTags.add(norm);
            uniqueTags.push(norm);
          }
        }
        const unitLabel = extractPermanentUnitLabel(item.path);
        if (!seenUnits.has(unitLabel)) {
          seenUnits.add(unitLabel);
          unitsFound.push(unitLabel);
        }
        totalFiles += Number(item.files_count || 0);
        totalBytes += Number(item.size_bytes || 0);
        if (isPermanentOnDifferentUnit(item.path, taskCfg)) {
          mismatchedCount += 1;
        }
      }

      return {
        taskName,
        taskCfg,
        items,
        latest: items[0],
        uniqueTags,
        unitsFound,
        totalFiles,
        totalBytes,
        mismatchedCount,
      };
    });
}

function switchBackupTab(tab) {
  _activeBackupTab = tab;
  const btnRot = document.getElementById('tab-btn-rotative');
  const btnPerm = document.getElementById('tab-btn-permanent');
  const rotContainer = document.getElementById('backups-rotative-container');
  const permContainer = document.getElementById('backups-permanent-container');
  const searchInput = document.getElementById('backups-search-input');

  if (searchInput) {
    searchInput.placeholder = tab === 'permanent'
      ? 'Buscar por tarea, nombre o etiqueta...'
      : 'Buscar por identificador u origen remoto...';
  }

  if (tab === 'permanent') {
    if (btnRot) btnRot.classList.remove('active');
    if (btnPerm) btnPerm.classList.add('active');
    if (rotContainer) rotContainer.style.display = 'none';
    if (permContainer) permContainer.style.display = '';
    loadPermanentBackups();
  } else {
    if (btnRot) btnRot.classList.add('active');
    if (btnPerm) btnPerm.classList.remove('active');
    if (rotContainer) rotContainer.style.display = '';
    if (permContainer) permContainer.style.display = 'none';
    loadBackups();
  }
}

function renderPermanentBackupsTable() {
  const tbody = document.getElementById('backups-permanent-table-body');
  if (!tbody) return;

  if (!_permanentBackupsData || _permanentBackupsData.length === 0) {
    tbody.innerHTML = '<tr><td colspan="6" style="text-align:center;">No hay respaldos permanentes consolidados actualmente.</td></tr>';
    return;
  }

  const allGroups = groupPermanentBackupsByTask(_permanentBackupsData);
  const q = (_backupSearchQuery || '').trim().toLowerCase();
  const groups = q
    ? allGroups.filter(g => {
        if (g.taskName.toLowerCase().includes(q)) return true;
        if (String(g.taskCfg?.source || '').toLowerCase().includes(q)) return true;
        return g.items.some(p => {
          const name = String(p.name || '').toLowerCase();
          const tag = String(p.tag || '').toLowerCase();
          const path = String(p.path || '').toLowerCase();
          return name.includes(q) || tag.includes(q) || path.includes(q);
        });
      })
    : allGroups;

  if (groups.length === 0) {
    tbody.innerHTML = `<tr><td colspan="6" style="text-align:center; color:var(--text-muted); padding:24px 12px;">No se encontraron respaldos permanentes que coincidan con "<strong>${escapeHtml(_backupSearchQuery)}</strong>".</td></tr>`;
    return;
  }

  tbody.innerHTML = groups.map(g => {
    const taskName = g.taskName;
    const taskCfg = g.taskCfg;
    const latestDate = g.latest?.date || g.latest?.created_at || g.latest?.name || '-';
    const countLabel = `${g.items.length} ${g.items.length === 1 ? 'copia inmutable' : 'copias inmutables'}`;
    const sourceSub = taskCfg?.source
      ? `<div style="font-size:11px; color:var(--text-muted); margin-top:2px;"><code>${escapeHtml(taskCfg.source)}</code></div>`
      : '';

    const mig = taskCfg?.perm_migration;
    let migBadge = '';
    if (mig && mig.state === 'running') {
      const done = Number(mig.completed_items || 0);
      const tot = Number(mig.total_items || 0);
      migBadge = `<div style="margin-top:4px;"><span class="badge badge-blue" title="${escapeHtml(mig.message || '')}">Migrando (${done}/${tot})...</span></div>`;
    } else if (mig && mig.state === 'failed') {
      migBadge = `<div style="margin-top:4px;"><span class="badge badge-err" title="${escapeHtml(mig.message || '')}">Error en migración</span></div>`;
    }

    const tagsHtml = g.uniqueTags.length > 0
      ? g.uniqueTags.map(t => `<span class="tag-pill">${escapeHtml(t)}</span>`).join(' ')
      : '<span class="text-muted">-</span>';

    const configuredUnit = taskCfg
      ? (taskCfg.perm_dest_unit || taskCfg.dest_unit || 'principal')
      : null;
    const unitSummary = configuredUnit
      ? `<div><strong>${escapeHtml(configuredUnit)}</strong></div><small style="color:var(--text-muted); font-size:11px;"><code>${escapeHtml(taskCfg.perm_dest_path || '')}</code></small>`
      : `<div><strong>${escapeHtml(g.unitsFound.join(', '))}</strong></div><small style="color:var(--text-muted); font-size:11px;">Tarea eliminada (solo historial)</small>`;
    const unitMismatchBadge = g.mismatchedCount > 0
      ? `<div style="margin-top:4px;"><span class="badge badge-warn" title="${g.mismatchedCount} copia(s) están en una unidad distinta al destino actual">Otra unidad (${g.mismatchedCount})</span></div>`
      : '';

    const sizeStr = formatBytesLocal(g.totalBytes);
    const filesStr = `${g.totalFiles} archivos`;
    const migrateBtn = g.mismatchedCount > 0
      ? `<button type="button" class="btn btn-secondary btn-sm" title="Migrar respaldos permanentes a la unidad configurada" data-task="${escapeHtml(taskName)}" onclick="promptMigrateExistingPermanent(this.dataset.task)">
          <svg class="icon icon-sm"><use href="#icon-hard-drive"></use></svg> Migrar
        </button>`
      : '';

    return `
    <tr data-perm-task="${escapeHtml(taskName)}" style="cursor:pointer;" title="Haz clic para ver todas las copias permanentes de esta tarea">
      <td>
        <strong>${escapeHtml(taskName)}</strong>
        ${sourceSub}
        ${migBadge}
      </td>
      <td>
        <div style="font-weight:600;">${escapeHtml(countLabel)}</div>
        <small style="color:var(--text-muted); font-size:11px;">Último: ${escapeHtml(latestDate)}</small>
      </td>
      <td><div style="display:flex; flex-wrap:wrap; gap:4px;">${tagsHtml}</div></td>
      <td>
        ${unitSummary}
        ${unitMismatchBadge}
      </td>
      <td>
        <div><strong>${escapeHtml(sizeStr)}</strong></div>
        <small class="text-muted" style="font-size:11px;">${escapeHtml(filesStr)}</small>
      </td>
      <td style="text-align:right; white-space:nowrap;">
        ${migrateBtn}
        <button type="button" class="btn btn-secondary btn-sm" title="Ver detalles de snapshots" data-task="${escapeHtml(taskName)}" onclick="openPermDetailModal(this.dataset.task)">
          <svg class="icon icon-sm"><use href="#icon-eye"></use></svg> Detalle
        </button>
      </td>
    </tr>
  `;
  }).join('');

  tbody.querySelectorAll('tr[data-perm-task]').forEach(row => {
    row.addEventListener('click', evt => {
      if (evt.target.closest('button, a, input, select')) return;
      openPermDetailModal(row.dataset.permTask);
    });
  });
}

function renderPermDetailModalBody(taskId) {
  const titleEl = document.getElementById('perm-detail-task-name');
  const sumEl = document.getElementById('perm-detail-summary');
  const mismatchBanner = document.getElementById('perm-detail-mismatch-banner');
  const mismatchText = document.getElementById('perm-detail-mismatch-text');
  const tbody = document.getElementById('perm-detail-table-body');
  if (!tbody) return false;

  const groups = groupPermanentBackupsByTask(_permanentBackupsData);
  const group = groups.find(g => g.taskName === taskId);
  if (!group || group.items.length === 0) {
    return false;
  }

  if (titleEl) titleEl.textContent = taskId;

  const taskCfg = group.taskCfg;
  const configuredUnit = taskCfg
    ? (taskCfg.perm_dest_unit || taskCfg.dest_unit || 'principal')
    : 'Sin tarea activa';
  const configuredPath = taskCfg?.perm_dest_path || '-';
  const protoSrc = taskCfg
    ? `${escapeHtml(taskCfg.protocol || 'local')} · <code>${escapeHtml(taskCfg.source || 'N/A')}</code>`
    : 'Tarea no configurada actualmente';

  if (sumEl) {
    sumEl.innerHTML = `
      <div style="display:grid; grid-template-columns:repeat(auto-fit, minmax(180px, 1fr)); gap:10px;">
        <div><span style="color:var(--text-muted); font-size:11px; display:block;">Origen</span><strong>${protoSrc}</strong></div>
        <div><span style="color:var(--text-muted); font-size:11px; display:block;">Unidad configurada</span><strong>${escapeHtml(configuredUnit)}</strong> <small class="text-muted"><code>${escapeHtml(configuredPath)}</code></small></div>
        <div><span style="color:var(--text-muted); font-size:11px; display:block;">Total acumulado</span><strong>${group.items.length} copia(s)</strong> · ${escapeHtml(formatBytesLocal(group.totalBytes))} (${group.totalFiles} archivos)</div>
      </div>
    `;
  }

  if (mismatchBanner && mismatchText) {
    if (group.mismatchedCount > 0) {
      mismatchText.textContent = `Hay ${group.mismatchedCount} copia(s) permanente(s) almacenadas fuera del destino configurado (${configuredPath}). Puedes migrarlas en segundo plano sin perder deduplicación.`;
      mismatchBanner.style.display = 'flex';
    } else {
      mismatchBanner.style.display = 'none';
      mismatchText.textContent = '';
    }
  }

  tbody.innerHTML = group.items.map(p => {
    const tagHtml = p.tag ? `<span class="tag-pill">${escapeHtml(p.tag)}</span>` : '<span class="text-muted">-</span>';
    const unitLabel = extractPermanentUnitLabel(p.path);
    const mismatch = isPermanentOnDifferentUnit(p.path, taskCfg);
    const unitBadge = mismatch
      ? `<span class="badge badge-warn">Unidad: ${escapeHtml(unitLabel)} (Otra unidad)</span>`
      : `<span class="badge badge-ok">Unidad: ${escapeHtml(unitLabel)}</span>`;
    const sizeStr = formatBytesLocal(p.size_bytes || 0);
    const filesStr = p.files_count !== undefined ? `${p.files_count} archivos` : '-';
    const dateStr = p.date || p.created_at || '-';

    return `
      <tr>
        <td>
          <div style="font-weight:600;">${escapeHtml(p.name)}</div>
          <small style="color:var(--text-muted); font-size:11px;">${escapeHtml(dateStr)}</small>
        </td>
        <td>${tagHtml}</td>
        <td>
          <div style="margin-bottom:3px;">${unitBadge}</div>
          <code style="font-size:11px; word-break:break-all;">${escapeHtml(p.path)}</code>
        </td>
        <td>
          <div><strong>${escapeHtml(sizeStr)}</strong></div>
          <small class="text-muted" style="font-size:11px;">${escapeHtml(filesStr)}</small>
        </td>
        <td style="text-align:right; white-space:nowrap;">
          <button type="button" class="btn btn-secondary btn-sm" title="Restaurar esta copia" style="color:var(--accent-primary);" data-task="${escapeHtml(taskId)}" data-path="${escapeHtml(p.path)}" onclick="restoreFromPermDetail(this.dataset.task, this.dataset.path)">
            <svg class="icon icon-sm" style="color:var(--accent-primary);"><use href="#icon-restore"></use></svg> Restaurar
          </button>
          <button type="button" class="btn btn-secondary btn-sm" title="Eliminar respaldo permanente" style="color:var(--accent-danger);" data-task="${escapeHtml(taskId)}" data-name="${escapeHtml(p.name)}" onclick="deletePermanentBackup(this.dataset.task, this.dataset.name)">
            <svg class="icon icon-sm" style="color:var(--accent-danger);"><use href="#icon-trash"></use></svg>
          </button>
        </td>
      </tr>
    `;
  }).join('');

  return true;
}

function openPermDetailModal(taskId) {
  if (!taskId) return;
  _permDetailTaskId = taskId;
  if (renderPermDetailModalBody(taskId)) {
    openModal('modal-perm-detail');
  }
}

function restoreFromPermDetail(taskId, snapshotPath) {
  closeModal('modal-perm-detail');
  openRestoreBackup(taskId, snapshotPath);
}

function triggerPermDetailMigrate() {
  const taskId = _permDetailTaskId;
  closeModal('modal-perm-detail');
  if (taskId) promptMigrateExistingPermanent(taskId);
}

function triggerPermDetailFreeze() {
  const taskId = _permDetailTaskId;
  closeModal('modal-perm-detail');
  openFreezeModal(taskId || '');
}

window.openPermDetailModal = openPermDetailModal;
window.restoreFromPermDetail = restoreFromPermDetail;
window.triggerPermDetailMigrate = triggerPermDetailMigrate;
window.triggerPermDetailFreeze = triggerPermDetailFreeze;

async function loadPermanentBackups() {
  const tbody = document.getElementById('backups-permanent-table-body');
  if (!tbody) return;

  try {
    const [res, tasksRes] = await Promise.all([
      apiFetch('/api/backups/permanent'),
      (!_backupsData || _backupsData.length === 0)
        ? apiFetch('/api/backups', { silentToast: true }).catch(() => null)
        : Promise.resolve(null),
    ]);
    if (tasksRes && Array.isArray(tasksRes.data)) {
      _backupsData = tasksRes.data;
    }
    _permanentBackupsData = res.data || [];
    renderPermanentBackupsTable();

    const detailModal = document.getElementById('modal-perm-detail');
    if (detailModal && detailModal.classList.contains('active') && _permDetailTaskId) {
      if (!renderPermDetailModalBody(_permDetailTaskId)) {
        closeModal('modal-perm-detail');
      }
    }
  } catch (e) {
    tbody.innerHTML = `<tr><td colspan="6" style="text-align:center; color:var(--accent-danger);">Error al cargar respaldos permanentes: ${escapeHtml(e.message)}</td></tr>`;
  }
}

async function openFreezeModal(taskId) {
  const select = document.getElementById('freeze-bkp-id');
  const tagInput = document.getElementById('freeze-bkp-tag');
  if (tagInput) tagInput.value = '';

  if (select) {
    select.innerHTML = '<option value="">Cargando tareas...</option>';
    try {
      if (!_backupsData || _backupsData.length === 0) {
        const res = await apiFetch('/api/backups');
        _backupsData = res.data || [];
      }
      select.innerHTML = _backupsData.map(t => `<option value="${escapeHtml(t.id)}">${escapeHtml(t.id)} (${escapeHtml(t.protocol || 'local')})</option>`).join('');
      if (taskId) {
        select.value = taskId;
      }
    } catch (e) {
      select.innerHTML = '<option value="">Error al cargar tareas</option>';
    }
  }

  openModal('modal-freeze-backup');
}

async function submitFreezeBackup(event) {
  if (event) event.preventDefault();
  const select = document.getElementById('freeze-bkp-id');
  const tagInput = document.getElementById('freeze-bkp-tag');
  const btn = document.getElementById('btn-submit-freeze-backup');

  const taskId = select ? select.value : '';
  const tag = tagInput ? tagInput.value.trim() : '';

  if (!taskId) {
    showToast('Selecciona una tarea de respaldo.', 'error');
    return;
  }

  if (btn) btn.disabled = true;
  try {
    const res = await apiFetch('/api/backups/freeze', {
      method: 'POST',
      body: JSON.stringify({ id: taskId, tag: tag || null }),
    });

    closeModal('modal-freeze-backup');
    showToast(res.message || 'Respaldo congelado como permanente exitosamente.', 'success');
    switchBackupTab('permanent');
  } catch (e) {
    // Ya mostrado por apiFetch
  } finally {
    if (btn) btn.disabled = false;
  }
}

function openRestoreBackup(taskId, snapshotPath) {
  const taskIdEl = document.getElementById('restore-bkp-task-id');
  const snapPathEl = document.getElementById('restore-bkp-snapshot-path');
  const nameDisplay = document.getElementById('restore-bkp-task-name');
  const snapDisplay = document.getElementById('restore-bkp-snap-display');
  const destType = document.getElementById('restore-bkp-dest-type');
  const customField = document.getElementById('field-restore-custom-dest');
  const customInput = document.getElementById('restore-bkp-custom-path');

  if (taskIdEl) taskIdEl.value = taskId || '';
  if (snapPathEl) snapPathEl.value = snapshotPath || '';
  if (nameDisplay) nameDisplay.textContent = taskId || '';
  if (snapDisplay) snapDisplay.textContent = snapshotPath || '';
  if (destType) destType.value = 'origin';
  if (customField) customField.style.display = 'none';
  if (customInput) customInput.value = '';

  openModal('modal-restore-backup');
}

function toggleRestoreTargetField() {
  const destType = document.getElementById('restore-bkp-dest-type');
  const customField = document.getElementById('field-restore-custom-dest');
  if (destType && customField) {
    customField.style.display = destType.value === 'custom' ? '' : 'none';
  }
}

async function submitRestoreBackup(event) {
  if (event) event.preventDefault();
  const taskIdEl = document.getElementById('restore-bkp-task-id');
  const snapPathEl = document.getElementById('restore-bkp-snapshot-path');
  const destTypeEl = document.getElementById('restore-bkp-dest-type');
  const customPathEl = document.getElementById('restore-bkp-custom-path');
  const btn = document.getElementById('btn-submit-restore-backup');

  const taskId = taskIdEl ? taskIdEl.value : '';
  const snapshot = snapPathEl ? snapPathEl.value : '';
  const destType = destTypeEl ? destTypeEl.value : 'origin';
  let target = null;

  if (destType === 'custom') {
    target = customPathEl ? customPathEl.value.trim() : '';
    if (!target) {
      showToast('Ingresa la ruta local de destino para la restauración.', 'error');
      return;
    }
  }

  const destLabel = target ? target : 'Origen de red original (sobrescribe archivos)';
  const confirmed = await confirmModal({
    title: 'Restaurar snapshot',
    message: `¿Confirmas la restauración del snapshot [${snapshot}]?`,
    warning: `Destino: ${destLabel}`,
    confirmLabel: 'Restaurar ahora',
    danger: true,
  });
  if (!confirmed) return;

  if (btn) btn.disabled = true;
  try {
    const res = await apiFetch('/api/backups/restore', {
      method: 'POST',
      body: JSON.stringify({ id: taskId, snapshot: snapshot, target: target }),
    });

    closeModal('modal-restore-backup');
    showToast(res.message || 'La restauración finalizó correctamente.', 'success', { title: 'Respaldos' });
  } catch (e) {
    // Ya mostrado por apiFetch
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function deletePermanentBackup(taskId, name) {
  const confirmed = await confirmModal({
    title: 'Eliminar respaldo permanente',
    message: `¿Deseas eliminar permanentemente el respaldo [${name}] de la tarea [${taskId}]?`,
    warning: 'Esta acción no se puede deshacer.',
    confirmLabel: 'Eliminar permanentemente',
    danger: true,
  });
  if (!confirmed) return;

  try {
    const res = await apiFetch('/api/backups/permanent/delete', {
      method: 'POST',
      body: JSON.stringify({ id: taskId, name: name }),
    });

    showToast(res.message || `Se eliminó la copia permanente «${name}».`, 'success', { title: 'Respaldos' });
    loadPermanentBackups();
  } catch (e) {
    // Ya mostrado por apiFetch
  }
}

