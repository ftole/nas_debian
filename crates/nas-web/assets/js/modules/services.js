// 9. Módulo: Servicios y Demonios
// ==============================================================================
async function loadServices() {
  const tbody = document.getElementById('services-table-body');
  if (!tbody) return;

  try {
    const res = await apiFetch('/api/services');
    const services = res.data || [];

    tbody.innerHTML = services.map(s => `
      <tr>
        <td><strong><code>${escapeHtml(s.service)}</code></strong></td>
        <td>${escapeHtml(s.name)}</td>
        <td>${s.active ? '<span class="badge badge-ok">Activo</span>' : '<span class="badge badge-danger">Inactivo</span>'}</td>
        <td style="text-align:right; white-space:nowrap;">
          ${s.active ? `
            <button class="btn btn-secondary btn-sm" data-svc="${escapeHtml(s.service)}" onclick="reloadService(this.dataset.svc)" title="Recargar configuración">
              <svg class="icon icon-sm"><use href="#icon-refresh"></use></svg> Recargar
            </button>
            <button class="btn btn-secondary btn-sm" data-svc="${escapeHtml(s.service)}" onclick="restartService(this.dataset.svc)" title="Reiniciar demonio">
              <svg class="icon icon-sm"><use href="#icon-refresh"></use></svg> Reiniciar
            </button>
            <button class="btn btn-secondary btn-sm" style="color:var(--accent-danger);" data-svc="${escapeHtml(s.service)}" onclick="stopService(this.dataset.svc)" title="Detener demonio">
              <svg class="icon icon-sm"><use href="#icon-stop"></use></svg> Detener
            </button>
          ` : `
            <button class="btn btn-primary btn-sm" data-svc="${escapeHtml(s.service)}" onclick="startService(this.dataset.svc)" title="Iniciar demonio">
              <svg class="icon icon-sm"><use href="#icon-play"></use></svg> Iniciar
            </button>
          `}
        </td>
      </tr>
    `).join('');
  } catch (e) {
    tbody.innerHTML = `<tr><td colspan="4" style="text-align:center; color:var(--accent-danger);">Error al cargar servicios: ${escapeHtml(e.message)}</td></tr>`;
  }
}

async function manageServiceAction(service, action) {
  try {
    await apiFetch('/api/services/manage', {
      method: 'POST',
      body: JSON.stringify({ service, action }),
    });

    const labels = {
      start: 'iniciado',
      stop: 'detenido',
      restart: 'reiniciado',
      reload: 'recargado',
    };
    showToast(`Servicio ${service} ${labels[action] || action} correctamente.`, 'success', {
      title: 'Servicios',
    });
    loadServices();
    if (typeof pollNotifications === 'function') {
      pollNotifications();
    }
  } catch (e) {
    // Ya mostrado por apiFetch
  }
}

async function startService(service) { return manageServiceAction(service, 'start'); }
async function stopService(service) { return manageServiceAction(service, 'stop'); }
async function reloadService(service) { return manageServiceAction(service, 'reload'); }
async function restartService(service) { return manageServiceAction(service, 'restart'); }

// ==============================================================================
