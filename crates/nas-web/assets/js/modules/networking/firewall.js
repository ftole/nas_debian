async function loadNetworkFirewall() {
  const tbody = document.getElementById('net-fw-rules-body');
  const badge = document.getElementById('net-fw-rules-badge');
  if (!tbody) return;
  try {
    const res = await apiFetch('/api/network/firewall', { silentToast: true });
    const st = res.data || res;
    if (badge) {
      badge.className = st.active ? 'badge badge-ok' : 'badge badge-warn';
      badge.textContent = st.active
        ? 'Cortafuegos activo'
        : (st.ufw_installed ? 'Cortafuegos inactivo' : 'Se instalará al añadir regla');
    }
    const rules = Array.isArray(st.rules) ? st.rules : [];
    const isAdminUi = Boolean(document.getElementById('btn-net-open-port'));
    if (rules.length === 0) {
      tbody.innerHTML = '<tr><td colspan="5" style="text-align:center; color:var(--text-muted);">No hay reglas UFW listadas actualmente.</td></tr>';
      return;
    }
    tbody.innerHTML = rules.map(r => {
      const actBadge = r.action === 'ALLOW' || r.action === 'ALLOW IN'
        ? '<span class="badge badge-ok">Permitido</span>'
        : `<span class="badge badge-gray">${escapeHtml(r.action || 'REGISTRO')}</span>`;
      const actionCell = r.protected
        ? '<span class="badge badge-gray" title="Regla crítica protegida contra cierre"><svg class="icon icon-sm"><use href="#icon-lock"></use></svg> Protegido</span>'
        : (isAdminUi
            ? `<button type="button" class="btn btn-secondary btn-sm" style="color:var(--accent-danger);" title="Eliminar regla" data-fw-delete="1" data-port="${Number(r.port)}" data-proto="${escapeHtml(r.proto)}"><svg class="icon icon-sm" style="color:var(--accent-danger);"><use href="#icon-trash"></use></svg></button>`
            : '<span class="text-muted">-</span>');
      return `<tr>
        <td><strong>${Number(r.port)}</strong> / <code>${escapeHtml(String(r.proto || 'tcp').toUpperCase())}</code></td>
        <td>${actBadge}</td>
        <td><code>${escapeHtml(r.from || 'Cualquier equipo')}</code></td>
        <td>${escapeHtml(r.comment || 'Regla personalizada')}</td>
        <td style="text-align:right;">${actionCell}</td>
      </tr>`;
    }).join('');
    tbody.querySelectorAll('button[data-fw-delete="1"]').forEach(btn => {
      btn.addEventListener('click', () => {
        deleteFirewallPort(Number(btn.dataset.port), btn.dataset.proto);
      });
    });
  } catch (e) {
    tbody.innerHTML = `<tr><td colspan="5" style="text-align:center; color:var(--accent-danger);">Error al consultar cortafuegos: ${escapeHtml(e.message)}</td></tr>`;
  }
}

function openFirewallPortModal() {
  const portEl = document.getElementById('net-fw-port');
  const protoEl = document.getElementById('net-fw-proto');
  const commentEl = document.getElementById('net-fw-comment');
  if (portEl) portEl.value = '';
  if (protoEl) protoEl.value = 'tcp';
  if (commentEl) commentEl.value = '';
  openModal('modal-network-port');
}

async function submitFirewallPort(event) {
  if (event) event.preventDefault();
  const port = parseInt(document.getElementById('net-fw-port')?.value || '0', 10);
  const proto = document.getElementById('net-fw-proto')?.value || 'tcp';
  const comment = document.getElementById('net-fw-comment')?.value.trim() || '';
  const btn = document.getElementById('btn-submit-net-port');

  if (!port || port < 1 || port > 65535) {
    showToast('Indica un puerto válido entre 1 y 65535.', 'error');
    return;
  }
  if (comment.length < 3) {
    showToast('Escribe un comentario explicando para qué sirve este puerto.', 'error');
    return;
  }
  if (btn) { btn.disabled = true; btn.classList.add('is-loading'); }
  try {
    const res = await apiFetch('/api/network/firewall/allow', {
      method: 'POST',
      body: JSON.stringify({ port, proto, comment }),
    });
    closeModal('modal-network-port');
    showToast(res.message || `Puerto ${port}/${proto} habilitado.`, 'success', { title: 'Cortafuegos' });
    loadNetworkFirewall();
    loadNetworking(true);
  } catch (e) {
    // Mostrado por apiFetch
  } finally {
    if (btn) { btn.disabled = false; btn.classList.remove('is-loading'); }
  }
}

async function deleteFirewallPort(port, proto) {
  const confirmed = await confirmModal({
    title: 'Cerrar puerto personalizado',
    message: `¿Deseas eliminar la regla que permite el puerto ${port}/${proto.toUpperCase()}?`,
    warning: 'Los equipos externos dejarán de poder conectarse a ese servicio.',
    confirmLabel: 'Eliminar regla',
    danger: true,
  });
  if (!confirmed) return;

  try {
    const res = await apiFetch('/api/network/firewall/delete', {
      method: 'POST',
      body: JSON.stringify({ port, proto }),
    });
    showToast(res.message || `Regla ${port}/${proto} eliminada.`, 'success', { title: 'Cortafuegos' });
    loadNetworkFirewall();
  } catch (e) {
    // Mostrado por apiFetch
  }
}
