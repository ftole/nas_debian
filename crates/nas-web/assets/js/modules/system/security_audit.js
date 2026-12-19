let _secAuditPollTimer = null;
let _secAuditRunning = false;
let _secQuickChecksCache = [];

function scheduleSecurityAuditPoll(delayMs = 3000) {
  if (_secAuditPollTimer) {
    clearTimeout(_secAuditPollTimer);
    _secAuditPollTimer = null;
  }
  if (
    _secAuditRunning &&
    !document.hidden &&
    (AppState.activeView === 'applications' || AppState.activeView === 'updates')
  ) {
    _secAuditPollTimer = setTimeout(loadSecurityAuditState, delayMs);
  }
}

document.addEventListener('visibilitychange', () => {
  if (
    !document.hidden &&
    _secAuditRunning &&
    (AppState.activeView === 'applications' || AppState.activeView === 'updates')
  ) {
    loadSecurityAuditState();
  }
});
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
  if (AppState.activeView !== 'applications' && AppState.activeView !== 'updates') {
    return;
  }
  try {
    const res = await apiFetch('/api/security/audit', { silentToast: true });
    const st = res.data || res;
    _secAuditRunning = Boolean(st && st.running);
    renderSecurityAuditState(st);
    scheduleSecurityAuditPoll(3000);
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
    _secAuditRunning = Boolean(st && st.running);
    renderSecurityAuditState(st);
    showToast(res.message || 'Auditoría ejecutada.', mode === 'quick' ? 'success' : 'info', { title: 'Seguridad' });
    scheduleSecurityAuditPoll(3000);
    if (typeof pollNotifications === 'function') {
      setTimeout(pollNotifications, 1500);
    }
  } catch (e) {
    setSecurityAuditButtonsDisabled(false);
  }
}

window.runSecurityAudit = runSecurityAudit;
window.loadSecurityAuditState = loadSecurityAuditState;
