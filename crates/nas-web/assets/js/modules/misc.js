// 13. Utilidades Generales
// ==============================================================================

// ==============================================================================
// 14. Módulos Adicionales: Redes, Terminal, Aplicaciones, Dominio y Diagnósticos
// ==============================================================================
const NET_PORT_SERVICES = {
  22: 'sshd', 25: 'exim4', 53: 'dns', 80: 'nginx', 123: 'ntp', 443: 'nginx',
  137: 'nmbd', 138: 'nmbd', 139: 'smbd', 445: 'smbd',
  3702: 'wsdd2', 5355: 'wsdd2', 8080: 'nas-web',
};

const NET_PORT_DESCRIPTIONS = {
  22: 'Consola remota segura SSH para administración de sistemas',
  25: 'Envío de correo local del sistema',
  53: 'Resolución de nombres de red DNS',
  80: 'Redirección automática del sitio web hacia conexión segura HTTPS',
  123: 'Sincronización automática de reloj y fecha',
  137: 'Búsqueda de nombres de equipos Windows (NetBIOS)',
  138: 'Avisos de grupo de trabajo en red Windows (NetBIOS)',
  139: 'Acceso a carpetas compartidas Windows (compatibilidad clásica)',
  443: 'Portal web administrativo seguro (HTTPS)',
  445: 'Compartición principal de archivos y respaldos en Windows (SMB 3.1.1)',
  3702: 'Descubrimiento automático del NAS en Windows 10/11 (WSD)',
  5355: 'Resolución local de nombres sin servidor DNS (LLMNR)',
  8080: 'Servicio web interno (solo accesible localmente desde Nginx)',
};

let _activeNetTab = 'summary';
let _netTrafficHistory = [];
let _netPrevTrafficSample = null;
let _netLivePollTimer = null;
let _lastNetworkSnapshot = null;
let _lastProbeRequest = { kind: 'ping', target: '10.10.1.1' };

function formatSmbProtocol(raw) {
  if (!raw) return 'N/D';
  const key = String(raw).toUpperCase();
  const map = {
    'SMB2_02': 'SMB 2.02',
    'SMB2_10': 'SMB 2.1',
    'SMB3_00': 'SMB 3.0',
    'SMB3_11': 'SMB 3.1.1',
    'SMB3': 'SMB 3.1.1 (máx.)',
  };
  return map[key] || key;
}

function netBadge(isOk, okLabel, failLabel) {
  return isOk
    ? `<span class="badge badge-ok">${escapeHtml(okLabel)}</span>`
    : `<span class="badge badge-err">${escapeHtml(failLabel)}</span>`;
}

function copyNetUnc(netbios) {
  const host = netbios || window.NAS_HOSTNAME || window.location.hostname || 'SRV-NAS';
  copyUncPath('\\\\' + host);
}

function formatBytesNet(bytes) {
  const n = Number(bytes || 0);
  if (!Number.isFinite(n) || n <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let idx = 0;
  let val = n;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx += 1;
  }
  return `${val >= 10 ? val.toFixed(1) : val.toFixed(2)} ${units[idx]}`;
}

function isEditableNetIface(name) {
  const n = String(name || '').trim().toLowerCase();
  return Boolean(
    n &&
    n !== 'lo' &&
    !n.startsWith('docker') &&
    !n.startsWith('veth') &&
    !n.startsWith('virbr') &&
    !n.startsWith('br-') &&
    !n.startsWith('tun') &&
    !n.startsWith('tap') &&
    !n.startsWith('wg') &&
    !n.startsWith('tailscale')
  );
}

let _netPendingCountdownTimer = null;

function renderPendingNetBanner(pending) {
  const banner = document.getElementById('net-pending-banner');
  const sumEl = document.getElementById('net-pending-summary');
  const cdEl = document.getElementById('net-pending-countdown');
  if (_netPendingCountdownTimer) {
    clearInterval(_netPendingCountdownTimer);
    _netPendingCountdownTimer = null;
  }
  if (!banner) return;
  if (!pending || !pending.expires_at) {
    banner.style.display = 'none';
    return;
  }

  banner.style.display = 'flex';
  if (sumEl) sumEl.textContent = pending.summary || pending.iface || '';

  const tick = () => {
    const remaining = Math.max(0, Math.round(Number(pending.expires_at) - Date.now() / 1000));
    if (cdEl) cdEl.textContent = remaining > 0 ? `${remaining}s restantes` : 'Revirtiendo...';
    if (remaining <= 0 && _netPendingCountdownTimer) {
      clearInterval(_netPendingCountdownTimer);
      _netPendingCountdownTimer = null;
      setTimeout(() => loadNetworking(true), 2500);
    }
  };
  tick();
  _netPendingCountdownTimer = setInterval(tick, 1000);
}

function formatRateNet(bytesPerSec) {
  const n = Number(bytesPerSec || 0);
  if (!Number.isFinite(n) || n <= 0) return '0 KB/s';
  if (n < 1024) return `${Math.round(n)} B/s`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB/s`;
  return `${(n / (1024 * 1024)).toFixed(2)} MB/s`;
}

function drawNetTrafficChart() {
  const canvas = document.getElementById('net-traffic-canvas');
  if (!canvas || !canvas.getContext) return;
  const rect = canvas.getBoundingClientRect();
  const width = Math.max(260, Math.floor(rect.width || canvas.parentElement?.clientWidth || 560));
  const height = 174;
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;

  const ctx = canvas.getContext('2d');
  ctx.clearRect(0, 0, width, height);

  const isLight = document.documentElement.getAttribute('data-theme') === 'light';
  const gridColor = isLight ? 'rgba(15,23,42,0.08)' : 'rgba(148,163,184,0.14)';
  const labelColor = isLight ? 'rgba(51,65,85,0.75)' : 'rgba(203,213,225,0.75)';

  const padL = 58;
  const padR = 12;
  const padT = 14;
  const padB = 22;
  const chartW = Math.max(80, width - padL - padR);
  const chartH = Math.max(50, height - padT - padB);

  const points = _netTrafficHistory.length > 0 ? _netTrafficHistory : [{ rxBps: 0, txBps: 0 }];
  let peak = 1024 * 10; // piso mínimo 10 KB/s para escala visual limpia
  for (const pt of points) {
    if (pt.rxBps > peak) peak = pt.rxBps;
    if (pt.txBps > peak) peak = pt.txBps;
  }
  const maxY = peak * 1.15;

  ctx.font = '11px system-ui, -apple-system, sans-serif';
  ctx.textAlign = 'right';
  ctx.textBaseline = 'middle';
  for (let i = 0; i <= 3; i++) {
    const ratio = i / 3;
    const y = padT + chartH - ratio * chartH;
    ctx.strokeStyle = gridColor;
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(padL, y);
    ctx.lineTo(width - padR, y);
    ctx.stroke();

    ctx.fillStyle = labelColor;
    ctx.fillText(formatRateNet(maxY * ratio), padL - 6, y);
  }

  const maxSamples = 30;
  const drawSeries = (getter, stroke, fill) => {
    const count = points.length;
    ctx.beginPath();
    for (let i = 0; i < count; i++) {
      const slot = maxSamples - count + i;
      const x = padL + (slot / Math.max(1, maxSamples - 1)) * chartW;
      const val = Math.min(maxY, Math.max(0, getter(points[i])));
      const y = padT + chartH - (val / maxY) * chartH;
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 2.2;
    ctx.stroke();

    if (count > 1) {
      const lastX = padL + chartW;
      const firstSlot = maxSamples - count;
      const firstX = padL + (firstSlot / Math.max(1, maxSamples - 1)) * chartW;
      ctx.lineTo(lastX, padT + chartH);
      ctx.lineTo(firstX, padT + chartH);
      ctx.closePath();
      ctx.fillStyle = fill;
      ctx.fill();
    }
  };

  drawSeries(p => p.rxBps, '#3b82f6', 'rgba(59, 130, 246, 0.14)');
  drawSeries(p => p.txBps, '#10b981', 'rgba(16, 185, 129, 0.12)');
}

function updateLiveTrafficSample(interfaces) {
  const primary = (interfaces || []).find(i => i.state === 'UP' && isEditableNetIface(i.name))
    || (interfaces || []).find(i => isEditableNetIface(i.name))
    || (interfaces || [])[0];
  if (!primary) {
    drawNetTrafficChart();
    return;
  }

  const ifaceEl = document.getElementById('net-chart-iface');
  if (ifaceEl) ifaceEl.textContent = primary.name || 'principal';

  const nowMs = Date.now();
  const rx = Number(primary.rx_bytes || 0);
  const tx = Number(primary.tx_bytes || 0);
  let rxBps = 0;
  let txBps = 0;

  if (_netPrevTrafficSample && _netPrevTrafficSample.iface === primary.name) {
    const dt = (nowMs - _netPrevTrafficSample.ts) / 1000;
    if (dt >= 0.4 && rx >= _netPrevTrafficSample.rx && tx >= _netPrevTrafficSample.tx) {
      rxBps = (rx - _netPrevTrafficSample.rx) / dt;
      txBps = (tx - _netPrevTrafficSample.tx) / dt;
      _netTrafficHistory.push({ rxBps, txBps });
      if (_netTrafficHistory.length > 30) {
        _netTrafficHistory.shift();
      }
    }
  } else {
    _netTrafficHistory.push({ rxBps: 0, txBps: 0 });
  }
  _netPrevTrafficSample = { ts: nowMs, rx, tx, iface: primary.name };

  const rxEl = document.getElementById('net-rx-rate');
  const txEl = document.getElementById('net-tx-rate');
  if (rxEl) rxEl.textContent = formatRateNet(rxBps);
  if (txEl) txEl.textContent = formatRateNet(txBps);
  drawNetTrafficChart();
}

function switchNetworkingTab(tabName) {
  _activeNetTab = tabName || 'summary';
  ['summary', 'interfaces', 'firewall', 'tools'].forEach(t => {
    const btn = document.getElementById(`net-tab-btn-${t}`);
    const panel = document.getElementById(`net-panel-${t}`);
    if (btn) btn.classList.toggle('active', t === _activeNetTab);
    if (panel) panel.style.display = t === _activeNetTab ? 'block' : 'none';
  });
  if (_activeNetTab === 'summary') {
    setTimeout(drawNetTrafficChart, 40);
  } else if (_activeNetTab === 'firewall') {
    loadNetworkFirewall();
  }
}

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

/**
 * Renderiza el inventario de red devuelto por GET /api/network.
 */
function renderNetworking(d) {
  if (!d || typeof d !== 'object') return;
  _lastNetworkSnapshot = d;

  const samba = d.samba || {};
  const services = d.services || {};
  const firewall = d.firewall || {};
  const interfaces = Array.isArray(d.interfaces) ? d.interfaces : [];
  const dns = Array.isArray(d.dns) ? d.dns : [];
  const listening = Array.isArray(d.listening) ? d.listening : [];
  const neighbors = Array.isArray(d.neighbors) ? d.neighbors : [];
  const activeConns = Array.isArray(d.active_connections) ? d.active_connections : [];
  const protectedControls = Array.isArray(d.protected_controls) ? d.protected_controls : [];
  const netbios = d.netbios || d.hostname || window.location.hostname;
  const primaryIp = d.primary_ip || window.location.hostname;
  const isAdminUi = Boolean(document.getElementById('btn-net-open-dns'));

  renderPendingNetBanner(d.pending_change || null);
  updateLiveTrafficSample(interfaces);

  const masthead = document.getElementById('masthead-hostname');
  if (masthead && d.hostname) masthead.textContent = d.hostname;

  const setText = (id, value) => {
    const el = document.getElementById(id);
    if (el) el.textContent = value;
  };

  setText('net-netbios', netbios || 'N/D');
  setText('net-workgroup', d.workgroup || 'N/D');

  const ifaceEl = document.getElementById('net-interfaces');
  if (ifaceEl) {
    ifaceEl.innerHTML = interfaces.length === 0
      ? '<span class="text-muted">Sin tarjetas de red detectadas.</span>'
      : interfaces.map(i => {
        const isUp = i.state === 'UP';
        const statusLbl = isUp ? 'Conectada' : (i.state || 'Desconectada');
        const speedText = i.speed_mbps ? `${Number(i.speed_mbps)} Mbps` : 'velocidad no reportada';
        const duplexText = i.duplex ? ` · ${escapeHtml(i.duplex)}` : '';
        const rxTxt = (i.rx_bytes !== undefined && i.rx_bytes !== null) ? formatBytesNet(i.rx_bytes) : 'N/D';
        const txTxt = (i.tx_bytes !== undefined && i.tx_bytes !== null) ? formatBytesNet(i.tx_bytes) : 'N/D';
        const errs = Number(i.rx_errors || 0) + Number(i.tx_errors || 0);
        const drops = Number(i.rx_dropped || 0) + Number(i.tx_dropped || 0);
        const healthMsg = errs > 0
          ? `<span class="badge badge-warn">${errs} error(es) en cable/driver</span>`
          : `<span class="text-muted" style="font-size:11.5px;">Sin errores de cable${drops > 0 ? ` · ${drops.toLocaleString()} paquetes de difusión descartados` : ''}</span>`;
        const editBtn = (isAdminUi && isEditableNetIface(i.name))
          ? `<button type="button" class="btn btn-secondary btn-sm" data-edit-iface="${escapeHtml(i.name)}" data-ip="${escapeHtml(i.ip || '')}" data-prefix="${escapeHtml(String(i.prefix || 24))}" data-mtu="${escapeHtml(String(i.mtu || 1500))}" data-gw="${escapeHtml(d.gateway || '')}">Configurar IP / Modo</button>`
          : '';
        return `
        <div style="border:1px solid var(--border-color); border-radius:8px; padding:12px 14px; margin-bottom:10px; display:flex; justify-content:space-between; align-items:center; flex-wrap:wrap; gap:12px;">
          <div style="display:flex; flex-direction:column; gap:4px;">
            <div style="display:flex; align-items:center; gap:8px; flex-wrap:wrap;">
              <strong style="font-size:14px;">${escapeHtml(i.name || '')}</strong>
              <span class="badge ${isUp ? 'badge-ok' : 'badge-warn'}">${escapeHtml(statusLbl)}</span>
              <code>${escapeHtml(i.ip || 'Sin IPv4')}${i.prefix ? '/' + Number(i.prefix) : ''}</code>
            </div>
            <div class="text-muted" style="font-size:12px;">
              Velocidad de enlace: <strong>${escapeHtml(speedText)}</strong>${duplexText} · Tamaño de paquete (MTU): ${Number(i.mtu || 0)}${i.mac ? ' · MAC ' + escapeHtml(i.mac) : ''}
            </div>
            <div style="font-size:12px; display:flex; gap:12px; flex-wrap:wrap; align-items:center;">
              <span>Recibido total: <strong>${escapeHtml(rxTxt)}</strong></span>
              <span>Enviado total: <strong>${escapeHtml(txTxt)}</strong></span>
              ${healthMsg}
            </div>
          </div>
          <div>${editBtn}</div>
        </div>
      `;
      }).join('');

    if (isAdminUi) {
      ifaceEl.querySelectorAll('button[data-edit-iface]').forEach(btn => {
        btn.addEventListener('click', () => {
          openNetworkInterfaceModal({
            iface: btn.dataset.editIface || '',
            ip: btn.dataset.ip || '',
            prefix: btn.dataset.prefix || '24',
            mtu: btn.dataset.mtu || '1500',
            gateway: btn.dataset.gw || '',
            dhcp: Boolean(d.dhcp),
          });
        });
      });
    }
  }

  const gatewayEl = document.getElementById('net-gateway');
  if (gatewayEl) {
    const mode = d.dhcp === null || d.dhcp === undefined
      ? ''
      : `<span class="badge ${d.dhcp ? 'badge-blue' : 'badge-gray'}">${d.dhcp ? 'DHCP' : 'Estática'}</span>`;
    gatewayEl.innerHTML = `<code>${escapeHtml(d.gateway || 'N/D')}</code> ${mode}`;
  }

  const dnsEl = document.getElementById('net-dns');
  if (dnsEl) {
    dnsEl.innerHTML = dns.length === 0
      ? '<span class="text-muted">N/D</span>'
      : escapeHtml(dns.join(' · '));
  }

  const smbEl = document.getElementById('net-smb');
  if (smbEl) {
    smbEl.innerHTML = `${escapeHtml(formatSmbProtocol(samba.min_protocol))} — ${escapeHtml(formatSmbProtocol(samba.max_protocol))}
      <span class="badge badge-gray">Firma: ${escapeHtml(samba.signing || 'N/D')}</span>
      <span class="badge badge-gray">Cifrado: ${escapeHtml(samba.encrypt || 'N/D')}</span>`;
  }

  const nmbdEl = document.getElementById('net-nmbd');
  if (nmbdEl) {
    nmbdEl.innerHTML = netBadge(Boolean(services.nmbd), 'Nombres Windows (nmbd) activo', 'nmbd inactivo');
  }

  const wsdEl = document.getElementById('net-wsd');
  if (wsdEl) {
    wsdEl.innerHTML = netBadge(Boolean(services.wsdd2), 'Explorador Windows 10/11 (wsdd2) activo', 'wsdd2 inactivo');
  }

  const fwEl = document.getElementById('net-firewall');
  if (fwEl) {
    fwEl.innerHTML = netBadge(Boolean(firewall.active), 'Cortafuegos activo', 'Cortafuegos inactivo');
  }

  const sessionsEl = document.getElementById('net-sessions');
  if (sessionsEl) {
    sessionsEl.innerHTML = (d.smb_sessions === null || d.smb_sessions === undefined)
      ? '<span class="text-muted">No verificable</span>'
      : `${Number(d.smb_sessions)} equipo(s) abierto(s) en carpetas`;
  }

  const pathEl = document.getElementById('net-info-path');
  if (pathEl) {
    pathEl.innerHTML = `<code>\\\\${escapeHtml(netbios)}</code> o <code>\\\\${escapeHtml(primaryIp)}</code>
      <button type="button" class="btn btn-secondary btn-sm" title="Copiar ruta UNC" style="margin-left:6px;" data-copy-unc="1" data-netbios="${escapeHtml(netbios)}">
        <svg class="icon icon-sm"><use href="#icon-copy"></use></svg>
      </button>`;
    const copyBtn = pathEl.querySelector('button[data-copy-unc="1"]');
    if (copyBtn) {
      copyBtn.addEventListener('click', () => copyNetUnc(copyBtn.dataset.netbios));
    }
  }

  const healthEl = document.getElementById('net-health-badge');
  if (healthEl) {
    const ok = Boolean(services.smbd) && Boolean(services.nmbd) && Boolean(services.wsdd2);
    healthEl.innerHTML = ok
      ? '<span class="badge badge-ok">Red saludable</span>'
      : '<span class="badge badge-warn">Revisar servicios</span>';
  }

  const portsBody = document.getElementById('net-ports-body');
  if (portsBody) {
    portsBody.innerHTML = listening.length === 0
      ? '<tr><td colspan="3" style="text-align:center;" class="text-muted">Sin puertos detectados.</td></tr>'
      : listening.map(p => {
        const portNum = Number(p.port);
        const svc = p.service || NET_PORT_SERVICES[portNum] || 'Sistema';
        const desc = NET_PORT_DESCRIPTIONS[portNum] || 'Puerto de servicio del sistema';
        return `<tr>
          <td><strong>${portNum}</strong> / <code>${escapeHtml(String(p.proto || 'tcp').toUpperCase())}</code></td>
          <td><span class="tag-pill">${escapeHtml(svc)}</span></td>
          <td>${escapeHtml(desc)}</td>
        </tr>`;
      }).join('');
  }

  const portsCount = document.getElementById('net-ports-count');
  if (portsCount) portsCount.textContent = `${listening.length} puerto(s)`;

  const updatedEl = document.getElementById('net-updated');
  if (updatedEl) {
    updatedEl.textContent = d.generated_at ? `Actualizado ${d.generated_at}` : 'Sin verificar';
  }

  const probeInput = document.getElementById('net-probe-target');
  if (probeInput && !probeInput.value.trim()) {
    probeInput.value = d.gateway || dns[0] || '10.10.1.1';
  }

  const connsBody = document.getElementById('net-active-conns-body');
  const connsCountEl = document.getElementById('net-conns-count');
  if (connsCountEl) connsCountEl.textContent = `${activeConns.length} activos`;
  if (connsBody) {
    connsBody.innerHTML = activeConns.length === 0
      ? '<tr><td colspan="3" style="text-align:center;" class="text-muted">No hay equipos externos conectados en este instante.</td></tr>'
      : activeConns.map((c, idx) => {
        const portNum = Number(c.local_port);
        const portDesc = portNum === 445 || portNum === 139
          ? 'Carpetas compartidas (SMB)'
          : (portNum === 22
              ? 'Consola SSH'
              : (portNum === 80 ? 'Panel Web HTTP (redirección)' : 'Panel Web HTTPS'));
        return `<tr>
          <td><code>${escapeHtml(c.remote_ip)}</code></td>
          <td>${escapeHtml(portDesc)} <small class="text-muted">(:${portNum})</small></td>
          <td style="text-align:right;">
            <button type="button" class="btn btn-secondary btn-xs" style="font-size:11px; padding:2px 8px;" data-dev-kind="conn" data-dev-idx="${idx}">Ver más</button>
          </td>
        </tr>`;
      }).join('');
    connsBody.querySelectorAll('button[data-dev-kind="conn"]').forEach(btn => {
      btn.addEventListener('click', () => {
        openNetDeviceDetailModal('conn', Number(btn.dataset.devIdx));
      });
    });
  }

  const neighBody = document.getElementById('net-neighbors-body');
  if (neighBody) {
    neighBody.innerHTML = neighbors.length === 0
      ? '<tr><td colspan="3" style="text-align:center;"><div class="net-port-list"><span class="net-port-chip text-muted">Sin dispositivos cercanos registrados recientemente.</span></div></td></tr>'
      : neighbors.slice(0, 15).map((n, idx) => {
        return `<tr>
          <td><code>${escapeHtml(n.ip)}</code></td>
          <td><code>${escapeHtml(n.mac || 'Sin MAC')}</code></td>
          <td style="text-align:right;">
            <button type="button" class="btn btn-secondary btn-xs" style="font-size:11px; padding:2px 8px;" data-dev-kind="neigh" data-dev-idx="${idx}">Ver más</button>
          </td>
        </tr>`;
      }).join('');
    neighBody.querySelectorAll('button[data-dev-kind="neigh"]').forEach(btn => {
      btn.addEventListener('click', () => {
        openNetDeviceDetailModal('neigh', Number(btn.dataset.devIdx));
      });
    });
  }

  const btnWgOpen = document.getElementById('btn-net-open-workgroup');
  const btnWgTools = document.getElementById('btn-net-tools-workgroup');
  const adNote = document.getElementById('net-ad-lock-note');
  if (btnWgOpen) btnWgOpen.disabled = Boolean(d.is_ad_joined);
  if (btnWgTools) btnWgTools.disabled = Boolean(d.is_ad_joined);
  if (adNote) adNote.style.display = d.is_ad_joined ? 'block' : 'none';

  const protEl = document.getElementById('net-protected-list');
  if (protEl && protectedControls.length > 0) {
    protEl.innerHTML = protectedControls.map(item => `<li>${escapeHtml(item)}</li>`).join('');
  }
}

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
  const target = 'debian.org';
  executeProbeInModal('dns', target);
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

let _selectedNetDeviceIp = '';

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

const IPV4_SIMPLE_RE = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;
let _dnsDebounceTimers = {};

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

function scheduleNetworkingLivePoll() {
  if (_netLivePollTimer) {
    clearTimeout(_netLivePollTimer);
    _netLivePollTimer = null;
  }
  if (AppState.activeView !== 'networking') {
    return;
  }
  const delay = document.hidden ? 8000 : 2500;
  _netLivePollTimer = setTimeout(() => {
    if (AppState.activeView === 'networking') {
      loadNetworking(false, true);
    }
  }, delay);
}

async function loadNetworking(force = false, silent = false) {
  try {
    const res = await apiFetch('/api/network' + (force ? '?fresh=1' : ''), silent ? { silentToast: true } : {});
    renderNetworking(res.data || res);
    if (_activeNetTab === 'firewall' && !silent) {
      loadNetworkFirewall();
    }
  } catch (e) {
    // Manejado por apiFetch
  } finally {
    scheduleNetworkingLivePoll();
  }
}

async function loadTerminal() {
  const input = document.getElementById('terminal-input');
  startTerminalSession();

  if (!AppState.terminal.history || AppState.terminal.history.length === 0) {
    try {
      const res = await apiFetch('/api/terminal/history?limit=50', { silentToast: true });
      const items = res.data ?? [];
      if (Array.isArray(items) && items.length > 0) {
        AppState.terminal.history = items.map(h => h.command).reverse();
        AppState.terminal.historyIndex = AppState.terminal.history.length;
      }
    } catch (e) {
      // Tolerante
    }
  }

  if (input) {
    setTimeout(() => input.focus(), 80);
  }
}


// ==============================================================================
