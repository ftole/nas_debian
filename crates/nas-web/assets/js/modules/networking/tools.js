let _selectedNetDeviceIp = '';
const IPV4_SIMPLE_RE = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;
let _dnsDebounceTimers = {};

async function executeProbeInModal(kind, target) {
  _lastProbeRequest = { kind, target };
  const titleEl = document.getElementById('net-probe-modal-title');
  const targetEl = document.getElementById('net-probe-modal-target');
  const kindEl = document.getElementById('net-probe-modal-kind');
  const animEl = document.getElementById('net-probe-anim');
  const resEl = document.getElementById('net-probe-modal-result');
  const retryBtn = document.getElementById('btn-net-probe-retry');

  if (titleEl) {
    titleEl.textContent = kind === 'dns' ? 'Comprobando traducción DNS' : 'Comprobando alcance de red (Ping)';
  }
  if (targetEl) targetEl.textContent = target;
  if (kindEl) {
    kindEl.textContent = kind === 'dns'
      ? 'Consultando a los servidores de nombres configurados...'
      : 'Enviando paquetes de prueba ICMP y midiendo latencia...';
  }
  if (animEl) animEl.style.display = 'flex';
  if (resEl) {
    resEl.style.display = 'none';
    resEl.textContent = '';
  }
  if (retryBtn) retryBtn.disabled = true;

  openModal('modal-network-probe');

  try {
    const res = await apiFetch('/api/network/probe', {
      method: 'POST',
      body: JSON.stringify({ kind, target }),
      silentToast: true,
    });
    const r = res.data || res;
    if (animEl) animEl.style.display = 'none';
    if (kindEl) kindEl.textContent = r.ok ? 'Prueba finalizada correctamente.' : 'El destino no respondió como se esperaba.';
    if (resEl) {
      resEl.style.display = 'block';
      resEl.className = r.ok ? 'alert-box alert-box-success' : 'alert-box alert-box-warning';
      const latTxt = (r.latency_ms !== undefined && r.latency_ms !== null)
        ? ` (Tiempo: ${Number(r.latency_ms).toFixed(1)} ms)`
        : '';
      resEl.textContent = `${r.summary || ''}${latTxt}`;
    }
  } catch (e) {
    if (animEl) animEl.style.display = 'none';
    if (kindEl) kindEl.textContent = 'No se pudo completar la prueba.';
    if (resEl) {
      resEl.style.display = 'block';
      resEl.className = 'alert-box alert-box-danger';
      resEl.textContent = e.message || 'Error al ejecutar el diagnóstico.';
    }
  } finally {
    if (retryBtn) retryBtn.disabled = false;
  }
}

async function runNetworkProbe(event) {
  if (event) event.preventDefault();
  const kind = document.getElementById('net-probe-kind')?.value || 'ping';
  const target = document.getElementById('net-probe-target')?.value.trim() || '';
  if (!target) {
    showToast('Indica una dirección IP o nombre de equipo para probar.', 'error');
    return;
  }
  await executeProbeInModal(kind, target);
}

function retryNetworkProbeModal() {
  executeProbeInModal(_lastProbeRequest.kind, _lastProbeRequest.target);
}

function quickProbeGateway() {
  const gw = _lastNetworkSnapshot?.gateway || '10.10.1.1';
  executeProbeInModal('ping', gw);
}

function quickProbeDns() {
  executeProbeInModal('dns', 'debian.org');
}

function openNetDeviceDetailModal(kind, idx) {
  const titleEl = document.getElementById('net-device-modal-title');
  const bodyEl = document.getElementById('net-device-detail-body');
  const snap = _lastNetworkSnapshot || {};
  let rows = [];
  let ip = '';

  if (kind === 'conn') {
    const c = (snap.active_connections || [])[idx];
    if (!c) return;
    ip = c.remote_ip || '';
    const svc = c.service || NET_PORT_SERVICES[Number(c.local_port)] || 'Servicio';
    const funcDesc = NET_PORT_DESCRIPTIONS[Number(c.local_port)] || 'Conexión de red activa';
    rows = [
      ['Dirección IP del equipo', `<code>${escapeHtml(ip)}</code>`],
      ['Puerto en este equipo', `<code>${Number(c.remote_port || 0)}</code>`],
      ['Servicio conectado aquí', `<strong>${escapeHtml(svc)}</strong> (puerto ${Number(c.local_port)})`],
      ['Función', escapeHtml(funcDesc)],
      ['Estado de conexión', '<span class="badge badge-ok">Conectado actualmente (ESTABLISHED)</span>'],
    ];
    if (titleEl) titleEl.textContent = `Equipo conectado: ${ip}`;
  } else {
    const n = (snap.neighbors || [])[idx];
    if (!n) return;
    ip = n.ip || '';
    const stateDesc = n.state === 'REACHABLE'
      ? '<span class="badge badge-ok">Responde activamente en tu red</span>'
      : `<span class="badge badge-gray">${escapeHtml(n.state || 'Visto recientemente')}</span>`;
    rows = [
      ['Dirección IP', `<code>${escapeHtml(ip)}</code>`],
      ['Dirección física MAC', `<code>${escapeHtml(n.mac || 'No resuelta')}</code>`],
      ['Tarjeta de red local', `<code>${escapeHtml(n.iface || 'eno1')}</code>`],
      ['Estado en tabla de red (ARP)', stateDesc],
    ];
    if (titleEl) titleEl.textContent = `Dispositivo en red: ${ip}`;
  }

  _selectedNetDeviceIp = ip;
  if (bodyEl) {
    bodyEl.innerHTML = `
      <dl class="info-list">
        ${rows.map(([lbl, val]) => `<div class="info-row"><dt class="info-label">${lbl}:</dt><dd class="info-val">${val}</dd></div>`).join('')}
        <div class="info-row"><dt class="info-label">Nombre en red / DNS:</dt><dd class="info-val" data-net-device-ptr="1"><span class="text-muted">Consultando...</span></dd></div>
      </dl>
    `;
  }
  openModal('modal-net-device-detail');

  if (ip && window.NAS_IS_ADMIN) {
    apiFetch('/api/network/dns/check', {
      method: 'POST',
      body: JSON.stringify({ ip }),
      silentToast: true,
    }).then(res => {
      const cell = bodyEl?.querySelector('[data-net-device-ptr="1"]');
      if (!cell) return;
      const d = res.data || res;
      if (d && d.hostname) {
        cell.textContent = d.hostname;
      } else {
        cell.innerHTML = '<span class="text-muted">Sin nombre DNS registrado</span>';
      }
    }).catch(() => {
      const cell = bodyEl?.querySelector('[data-net-device-ptr="1"]');
      if (cell) cell.innerHTML = '<span class="text-muted">No disponible</span>';
    });
  } else if (ip) {
    const cell = bodyEl?.querySelector('[data-net-device-ptr="1"]');
    if (cell) cell.innerHTML = '<span class="text-muted">Consulta PTR disponible para administradores</span>';
  }
}

function pingSelectedDeviceFromModal() {
  const ip = _selectedNetDeviceIp;
  closeModal('modal-net-device-detail');
  if (ip) executeProbeInModal('ping', ip);
}

function openNetworkDnsModal() {
  const current = Array.isArray(_lastNetworkSnapshot?.dns) ? _lastNetworkSnapshot.dns : [];
  ['1', '2', '3'].forEach((n, idx) => {
    const inp = document.getElementById(`net-modal-dns${n}`);
    if (inp) inp.value = current[idx] || '';
  });
  onDnsModalInput();
  openModal('modal-network-dns');
}

function checkOneDnsSlot(slotNum) {
  const inp = document.getElementById(`net-modal-dns${slotNum}`);
  const statusEl = document.getElementById(`net-dns-live-${slotNum}`);
  if (!inp || !statusEl) return;
  const val = inp.value.trim();

  if (_dnsDebounceTimers[slotNum]) {
    clearTimeout(_dnsDebounceTimers[slotNum]);
    _dnsDebounceTimers[slotNum] = null;
  }

  if (!val) {
    statusEl.innerHTML = slotNum === '1'
      ? '<span class="text-muted">Ingresa una IPv4 válida (ejemplo: 8.8.8.8).</span>'
      : '';
    return;
  }

  if (!IPV4_SIMPLE_RE.test(val) || val === '0.0.0.0') {
    statusEl.innerHTML = '<span style="color:var(--accent-danger);">Formato inválido: ingresa una dirección IPv4 válida (ej. 8.8.8.8).</span>';
    return;
  }

  statusEl.innerHTML = '<span class="text-muted">Probando servidor DNS en vivo...</span>';
  _dnsDebounceTimers[slotNum] = setTimeout(async () => {
    try {
      const res = await apiFetch('/api/network/dns/check', {
        method: 'POST',
        body: JSON.stringify({ ip: val }),
        silentToast: true,
      });
      if (inp.value.trim() !== val) return;
      const d = res.data || res;
      if (d.reachable) {
        statusEl.innerHTML = `<span style="color:var(--accent-success-text);">✔ ${escapeHtml(d.summary)}</span>`;
      } else {
        statusEl.innerHTML = `<span style="color:var(--accent-warning);">${escapeHtml(d.summary)}</span>`;
      }
    } catch (e) {
      if (inp.value.trim() === val) {
        statusEl.innerHTML = `<span style="color:var(--accent-danger);">${escapeHtml(e.message || 'No se pudo comprobar')}</span>`;
      }
    }
  }, 350);
}

function onDnsModalInput() {
  ['1', '2', '3'].forEach(checkOneDnsSlot);
}

async function submitNetworkDnsModal(event) {
  if (event) event.preventDefault();
  const vals = ['1', '2', '3']
    .map(n => document.getElementById(`net-modal-dns${n}`)?.value.trim() || '')
    .filter(Boolean);
  const btn = document.getElementById('btn-submit-net-dns');

  if (vals.length === 0) {
    showToast('Indica al menos el DNS principal.', 'error');
    return;
  }
  for (const v of vals) {
    if (!IPV4_SIMPLE_RE.test(v) || v === '0.0.0.0') {
      showToast(`Formato IPv4 inválido: ${v}`, 'error');
      return;
    }
  }
  if (btn) { btn.disabled = true; btn.classList.add('is-loading'); }
  try {
    const res = await apiFetch('/api/network/dns', {
      method: 'POST',
      body: JSON.stringify({ servers: vals.join(',') }),
    });
    closeModal('modal-network-dns');
    showToast(res.message || 'Servidores DNS actualizados.', 'success', { title: 'Red' });
    loadNetworking(true);
  } catch (e) {
    // Mostrado por apiFetch
  } finally {
    if (btn) { btn.disabled = false; btn.classList.remove('is-loading'); }
  }
}

function openNetworkWorkgroupModal() {
  const input = document.getElementById('net-modal-workgroup');
  if (input) input.value = _lastNetworkSnapshot?.workgroup || '';
  validateWorkgroupModalInput();
  openModal('modal-network-workgroup');
}

function validateWorkgroupModalInput() {
  const input = document.getElementById('net-modal-workgroup');
  const statusEl = document.getElementById('net-wg-modal-status');
  const btn = document.getElementById('btn-submit-net-wg');
  const isAd = Boolean(_lastNetworkSnapshot?.is_ad_joined);
  const val = input ? input.value.trim() : '';

  if (isAd) {
    if (input) input.disabled = true;
    if (btn) btn.disabled = true;
    if (statusEl) {
      statusEl.innerHTML = '<span class="badge badge-warn">Bloqueado</span> El servidor pertenece a Active Directory; cambiar el Workgroup rompería la confianza del dominio.';
    }
    return;
  }
  if (input) input.disabled = false;
  const ok = /^[A-Za-z0-9._-]{1,15}$/.test(val);
  if (btn) btn.disabled = !ok;
  if (statusEl) {
    statusEl.innerHTML = ok
      ? '<span style="color:var(--accent-success-text);">✔ Nombre válido para red Windows.</span>'
      : '<span class="text-muted">Usa de 1 a 15 caracteres (letras, números, guiones o puntos).</span>';
  }
}

async function submitNetworkWorkgroupModal(event) {
  if (event) event.preventDefault();
  const workgroup = document.getElementById('net-modal-workgroup')?.value.trim() || '';
  const btn = document.getElementById('btn-submit-net-wg');
  if (!workgroup) {
    showToast('Indica el nombre del Grupo de trabajo.', 'error');
    return;
  }
  if (btn) { btn.disabled = true; btn.classList.add('is-loading'); }
  try {
    const res = await apiFetch('/api/network/workgroup', {
      method: 'POST',
      body: JSON.stringify({ workgroup }),
    });
    closeModal('modal-network-workgroup');
    showToast(res.message || 'Grupo de trabajo actualizado.', 'success', { title: 'Red' });
    loadNetworking(true);
  } catch (e) {
    // Mostrado por apiFetch
  } finally {
    if (btn) { btn.disabled = false; btn.classList.remove('is-loading'); }
  }
}

async function controlNetworkDiscovery(service, action) {
  try {
    const res = await apiFetch('/api/network/service', {
      method: 'POST',
      body: JSON.stringify({ service, action }),
    });
    showToast(res.message || `Servicio ${service} actualizado.`, 'success', { title: 'Red' });
    setTimeout(() => loadNetworking(true), 500);
  } catch (e) {
    // Mostrado por apiFetch
  }
}

function toggleNetIfaceMode() {
  const mode = document.getElementById('net-iface-mode')?.value || 'static';
  const staticFields = document.getElementById('field-net-iface-static');
  if (staticFields) {
    staticFields.style.display = mode === 'static' ? 'block' : 'none';
  }
}

function openNetworkInterfaceModal(cfg) {
  const nameEl = document.getElementById('net-iface-name');
  const titleEl = document.getElementById('net-iface-modal-title');
  const modeEl = document.getElementById('net-iface-mode');
  const addrEl = document.getElementById('net-iface-address');
  const gwEl = document.getElementById('net-iface-gateway');
  const mtuEl = document.getElementById('net-iface-mtu');
  const confEl = document.getElementById('net-iface-confirm');

  if (nameEl) nameEl.value = cfg.iface || '';
  if (titleEl) titleEl.textContent = cfg.iface || '';
  if (modeEl) modeEl.value = cfg.dhcp ? 'dhcp' : 'static';
  if (addrEl) addrEl.value = cfg.ip ? `${cfg.ip}/${cfg.prefix || 24}` : '';
  if (gwEl) gwEl.value = cfg.gateway || '';
  if (mtuEl) mtuEl.value = cfg.mtu || '1500';
  if (confEl) confEl.value = '';
  toggleNetIfaceMode();
  openModal('modal-network-interface');
}

async function submitNetworkInterfaceConfig(event) {
  if (event) event.preventDefault();
  const iface = document.getElementById('net-iface-name')?.value || '';
  const mode = document.getElementById('net-iface-mode')?.value || 'static';
  const address = document.getElementById('net-iface-address')?.value.trim() || '';
  const gateway = document.getElementById('net-iface-gateway')?.value.trim() || '';
  const mtuRaw = document.getElementById('net-iface-mtu')?.value.trim() || '';
  const confirm = document.getElementById('net-iface-confirm')?.value.trim() || '';
  const btn = document.getElementById('btn-submit-net-iface');

  if (confirm !== 'SI-CAMBIAR-RED') {
    showToast('Escribe exactamente SI-CAMBIAR-RED para confirmar.', 'error');
    return;
  }
  const mtu = mtuRaw ? parseInt(mtuRaw, 10) : null;
  if (btn) { btn.disabled = true; btn.classList.add('is-loading'); }
  try {
    const res = await apiFetch('/api/network/interface', {
      method: 'POST',
      body: JSON.stringify({ iface, mode, address, gateway, mtu, confirm }),
    });
    closeModal('modal-network-interface');
    showToast(res.message || 'Cambio aplicado temporalmente. Confirma conectividad antes de 90s.', 'warning', { title: 'Red' });
    loadNetworking(true);
  } catch (e) {
    // Mostrado por apiFetch
  } finally {
    if (btn) { btn.disabled = false; btn.classList.remove('is-loading'); }
  }
}

async function confirmNetworkPending() {
  try {
    const res = await apiFetch('/api/network/interface/confirm', { method: 'POST', body: '{}' });
    showToast(res.message || 'Cambio de red consolidado.', 'success', { title: 'Red' });
    loadNetworking(true);
  } catch (e) {
    // Mostrado por apiFetch
  }
}

async function rollbackNetworkPending() {
  try {
    const res = await apiFetch('/api/network/interface/rollback', { method: 'POST', body: '{}' });
    showToast(res.message || 'Configuración de red revertida.', 'info', { title: 'Red' });
    loadNetworking(true);
  } catch (e) {
    // Mostrado por apiFetch
  }
}

window.switchNetworkingTab = switchNetworkingTab;
window.loadNetworkFirewall = loadNetworkFirewall;
window.openFirewallPortModal = openFirewallPortModal;
window.submitFirewallPort = submitFirewallPort;
window.deleteFirewallPort = deleteFirewallPort;
window.openNetDeviceDetailModal = openNetDeviceDetailModal;
window.pingSelectedDeviceFromModal = pingSelectedDeviceFromModal;
window.openNetworkDnsModal = openNetworkDnsModal;
window.onDnsModalInput = onDnsModalInput;
window.submitNetworkDnsModal = submitNetworkDnsModal;
window.openNetworkWorkgroupModal = openNetworkWorkgroupModal;
window.validateWorkgroupModalInput = validateWorkgroupModalInput;
window.submitNetworkWorkgroupModal = submitNetworkWorkgroupModal;
window.retryNetworkProbeModal = retryNetworkProbeModal;
window.quickProbeGateway = quickProbeGateway;
window.quickProbeDns = quickProbeDns;
window.runNetworkProbe = runNetworkProbe;
window.controlNetworkDiscovery = controlNetworkDiscovery;
window.openNetworkInterfaceModal = openNetworkInterfaceModal;
window.toggleNetIfaceMode = toggleNetIfaceMode;
window.submitNetworkInterfaceConfig = submitNetworkInterfaceConfig;
window.confirmNetworkPending = confirmNetworkPending;
window.rollbackNetworkPending = rollbackNetworkPending;
