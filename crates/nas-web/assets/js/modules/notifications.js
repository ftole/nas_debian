// ==============================================================================
// Centro de Notificaciones: Polling async + Popup + Sonido Web Audio + Push local
// ==============================================================================
const NOTIF_POLL_INTERVAL_MS = 25000;
const NOTIF_SEEN_STORAGE_KEY = 'nas_notif_seen_v1';
const NOTIF_MUTED_STORAGE_KEY = 'nas_notif_muted';

let _systemNotifications = [];
let _localNotifications = [];
let _notifPollTimer = null;
let _notifPollInFlight = false;
let _notifInitialized = false;
let _seenFingerprints = new Set();
let _notifAudioCtx = null;
let _pendingSoundSeverity = null;
const _xpAudioEls = new Map();
const _xpPrimed = new Set();

function isNotificationSoundMuted() {
  try {
    return localStorage.getItem(NOTIF_MUTED_STORAGE_KEY) === '1';
  } catch (_e) {
    return false;
  }
}

function loadSeenFingerprints() {
  try {
    const raw = localStorage.getItem(NOTIF_SEEN_STORAGE_KEY);
    if (!raw) return;
    const arr = JSON.parse(raw);
    if (Array.isArray(arr)) {
      _seenFingerprints = new Set(arr.slice(-100));
    }
  } catch (_e) {
    _seenFingerprints = new Set();
  }
}

function saveSeenFingerprints() {
  try {
    const arr = Array.from(_seenFingerprints).slice(-100);
    localStorage.setItem(NOTIF_SEEN_STORAGE_KEY, JSON.stringify(arr));
  } catch (_e) { }
}

function getXpAudioElement(severity) {
  const kind = severity === 'danger' ? 'danger' : (severity === 'warning' ? 'warning' : 'info');
  if (!_xpAudioEls.has(kind)) {
    const el = new Audio(`/sounds/xp-${kind}.wav`);
    el.preload = 'auto';
    el.volume = 0.9;
    _xpAudioEls.set(kind, el);
  }
  return _xpAudioEls.get(kind);
}

function preloadXpAudioElements() {
  ['info', 'warning', 'danger'].forEach(kind => {
    try {
      const el = getXpAudioElement(kind);
      el.load();
    } catch (_e) { }
  });
}

function unlockNotificationAudio() {
  let audioReady = false;
  try {
    const AudioCtor = window.AudioContext || window.webkitAudioContext;
    if (AudioCtor) {
      if (!_notifAudioCtx) {
        _notifAudioCtx = new AudioCtor();
      }
      if (_notifAudioCtx.state === 'suspended') {
        _notifAudioCtx.resume().catch(() => { });
      }
      audioReady = _notifAudioCtx.state === 'running';
    } else {
      audioReady = true;
    }
  } catch (_e) { }

  // Desbloqueo síncrono de <audio> pre-cargados dentro del gesto del usuario
  ['info', 'warning', 'danger'].forEach(kind => {
    if (_xpPrimed.has(kind)) return;
    try {
      const el = getXpAudioElement(kind);
      el.muted = true;
      const p = el.play();
      if (p && typeof p.then === 'function') {
        p.then(() => {
          el.pause();
          el.currentTime = 0;
          el.muted = false;
          _xpPrimed.add(kind);
        }).catch(() => {
          el.muted = false;
        });
      }
    } catch (_e) { }
  });

  if (audioReady || _xpPrimed.size > 0) {
    document.removeEventListener('pointerdown', unlockNotificationAudio);
    document.removeEventListener('keydown', unlockNotificationAudio);
    if (_pendingSoundSeverity) {
      const queued = _pendingSoundSeverity;
      _pendingSoundSeverity = null;
      playNotificationSound(queued);
    }
  }
  return audioReady || _xpPrimed.size > 0;
}

function playSynthFallback(kind) {
  try {
    const AudioCtor = window.AudioContext || window.webkitAudioContext;
    if (!AudioCtor) return Promise.resolve(false);
    if (!_notifAudioCtx) {
      _notifAudioCtx = new AudioCtor();
    }
    const triggerOsc = () => {
      const notes = kind === 'danger'
        ? [196, 164.81]
        : (kind === 'warning' ? [440, 587.33] : [659.25, 987.77]);
      const now = _notifAudioCtx.currentTime + 0.03;
      notes.forEach((freq, idx) => {
        const osc = _notifAudioCtx.createOscillator();
        const gain = _notifAudioCtx.createGain();
        const start = now + idx * 0.14;
        osc.type = 'triangle';
        osc.frequency.setValueAtTime(freq, start);
        gain.gain.setValueAtTime(0.001, start);
        gain.gain.exponentialRampToValueAtTime(0.28, start + 0.015);
        gain.gain.exponentialRampToValueAtTime(0.001, start + 0.22);
        osc.connect(gain);
        gain.connect(_notifAudioCtx.destination);
        osc.start(start);
        osc.stop(start + 0.24);
      });
    };
    if (_notifAudioCtx.state === 'running') {
      triggerOsc();
      return Promise.resolve(true);
    }
    return _notifAudioCtx.resume().then(() => {
      if (_notifAudioCtx.state === 'running') {
        triggerOsc();
        return true;
      }
      return false;
    }).catch(() => false);
  } catch (_e) {
    return Promise.resolve(false);
  }
}

function playNotificationSound(severity) {
  if (isNotificationSoundMuted()) return Promise.resolve(false);
  const kind = severity === 'danger' ? 'danger' : (severity === 'warning' ? 'warning' : 'info');

  try {
    const el = getXpAudioElement(kind);
    el.muted = false;
    el.volume = 0.9;
    try { el.currentTime = 0; } catch (_e) { }
    const playPromise = el.play();
    if (playPromise && typeof playPromise.then === 'function') {
      return playPromise.then(() => {
        _xpPrimed.add(kind);
        return true;
      }).catch(() => playSynthFallback(kind).then(ok => {
        if (!ok) _pendingSoundSeverity = kind;
        return ok;
      }));
    }
    return Promise.resolve(true);
  } catch (_e) {
    return playSynthFallback(kind).then(ok => {
      if (!ok) _pendingSoundSeverity = kind;
      return ok;
    });
  }
}

function updateNotificationControlsUi() {
  const soundBtn = document.getElementById('btn-notif-sound');
  if (soundBtn) {
    const muted = isNotificationSoundMuted();
    soundBtn.textContent = muted ? 'Silencio' : 'Sonido';
    soundBtn.title = muted ? 'Activar sonido en notificaciones nuevas' : 'Silenciar sonido de notificaciones';
    soundBtn.classList.toggle('badge-warn', muted);
  }
  const pushBtn = document.getElementById('btn-notif-browser');
  if (pushBtn) {
    if (typeof Notification === 'undefined') {
      pushBtn.style.display = 'none';
      return;
    }
    const perm = Notification.permission;
    if (perm === 'granted') {
      pushBtn.textContent = 'Push activo';
      pushBtn.title = 'Notificaciones de escritorio activadas';
    } else if (perm === 'denied') {
      pushBtn.textContent = 'Push bloqueado';
      pushBtn.title = 'Permiso denegado en la configuración del navegador';
    } else {
      pushBtn.textContent = 'Activar Push';
      pushBtn.title = 'Recibir notificaciones del navegador cuando lleguen alertas';
    }
  }
}

function toggleNotificationSound() {
  unlockNotificationAudio();
  const next = !isNotificationSoundMuted();
  try {
    localStorage.setItem(NOTIF_MUTED_STORAGE_KEY, next ? '1' : '0');
  } catch (_e) { }
  updateNotificationControlsUi();
  if (!next) {
    playNotificationSound('info');
  }
}

function testNotificationAlert() {
  if (isNotificationSoundMuted()) {
    showToast('El sonido está silenciado. Pulsa "Silencio" para volver a activarlo.', 'warning', {
      title: 'Sonido desactivado',
    });
  }
  const sample = {
    id: 'nas:test:alert',
    title: 'Prueba de avisos',
    message: 'Las alertas en pantalla y el sonido estilo Windows XP están funcionando.',
    view: 'dashboard',
    severity: 'warning',
    fingerprint: 'test-' + Date.now(),
  };
  showToast(sample.message, 'warning', { title: sample.title, view: sample.view });
  // Iniciar audio de forma síncrona dentro del clic sin `await` previo:
  playNotificationSound(sample.severity).then(played => {
    if (!played && !isNotificationSoundMuted()) {
      showToast('El navegador no permitió reproducir audio o no detectó altavoces en este equipo.', 'info', {
        title: 'Audio bloqueado por el navegador',
      });
    }
  });
  triggerBrowserPush(sample, false);
}

async function requestBrowserNotifications() {
  unlockNotificationAudio();
  if (typeof Notification === 'undefined') {
    showToast('Este navegador no soporta notificaciones de escritorio.', 'warning');
    return;
  }
  if (Notification.permission === 'granted') {
    showToast('Las notificaciones del navegador ya están activadas.', 'info');
    updateNotificationControlsUi();
    return;
  }
  if (Notification.permission === 'denied') {
    showToast('El navegador bloqueó el permiso. Habilítalo en el candado de la barra de direcciones.', 'warning');
    updateNotificationControlsUi();
    return;
  }
  try {
    const result = await Notification.requestPermission();
    updateNotificationControlsUi();
    if (result === 'granted') {
      showToast('Notificaciones push del navegador activadas.', 'success');
      triggerBrowserPush({
        id: 'nas:push:welcome',
        title: 'Avisos del panel NAS activados',
        message: 'Recibirás alertas del sistema incluso con la ventana en segundo plano.',
        view: 'dashboard',
        fingerprint: 'welcome',
      }, false);
    } else {
      showToast('No se autorizó el permiso de notificaciones del navegador.', 'info');
    }
  } catch (_e) { }
}

function triggerBrowserPush(item, ackOnClick = true) {
  if (typeof Notification === 'undefined' || Notification.permission !== 'granted') return;
  try {
    const n = new Notification(String(item.title || 'Alerta NAS'), {
      body: String(item.message || ''),
      icon: '/favicon.svg',
      tag: String(item.id || 'nas-notif'),
    });
    n.onclick = () => {
      try { window.focus(); } catch (_e) { }
      if (item.view && typeof switchView === 'function') {
        switchView(item.view);
      }
      if (ackOnClick && item.fingerprint) {
        ackNotification(item.id, item.fingerprint);
      }
      n.close();
    };
  } catch (_e) { }
}

function notifToastType(severity) {
  if (severity === 'danger') return 'error';
  if (severity === 'warning') return 'warning';
  return 'info';
}

function highestSeverity(items) {
  if (items.some(x => x.severity === 'danger')) return 'danger';
  if (items.some(x => x.severity === 'warning')) return 'warning';
  return 'info';
}

function mergedNotifications() {
  const map = new Map();
  _localNotifications.forEach(n => map.set(n.id, n));
  _systemNotifications.forEach(n => map.set(n.id, n));
  return Array.from(map.values());
}

function formatNotifTime(ts) {
  const ms = ts
    ? (Number(ts) > 1e12 ? Number(ts) : Number(ts) * 1000)
    : Date.now() + (_serverClock?.timeDiffMs || 0);
  if (typeof formatServerTimeMs === 'function') {
    return formatServerTimeMs(ms, true);
  }
  return new Date(ms).toLocaleTimeString();
}

function renderSystemNotifications() {
  const all = mergedNotifications();
  const unread = all.filter(n => !n.acked);
  const badge = document.getElementById('notifications-badge');
  const list = document.getElementById('notifications-list');

  if (badge) {
    badge.textContent = unread.length;
    badge.style.display = unread.length > 0 ? 'inline-block' : 'none';
  }

  if (list) {
    if (all.length === 0) {
      list.innerHTML = '<div style="text-align:center; padding:16px 0;">No hay notificaciones pendientes</div>';
    } else {
      list.innerHTML = all.map(n => {
        const sev = n.severity || n.type || 'info';
        const typeColor = sev === 'danger' ? 'var(--accent-danger)' : (sev === 'warning' ? 'var(--accent-warning)' : 'var(--accent-primary)');
        const opacity = n.acked ? '0.58' : '1';
        const stateTag = n.acked ? 'Leída' : 'Nueva';
        const timeText = n.time || formatNotifTime(n.ts);
        const safeId = escapeHtml(n.id);
        const safeFp = escapeHtml(n.fingerprint || '');
        const ackBtn = n.acked ? '' : `
          <button type="button" class="btn btn-secondary btn-xs"
                  data-notif-id="${safeId}" data-notif-fp="${safeFp}"
                  onclick="event.stopPropagation(); ackNotification(this.dataset.notifId, this.dataset.notifFp)"
                  title="Marcar como leída"
                  style="padding:1px 6px; font-size:11px; line-height:1.2;">✓</button>
        `;
        return `
          <div role="button" tabindex="0"
               data-notif-id="${safeId}"
               data-notif-fp="${safeFp}"
               data-notif-view="${escapeHtml(n.view || '')}"
               onclick="openNotificationItem(this.dataset.notifId, this.dataset.notifFp, this.dataset.notifView)"
               style="cursor:pointer; opacity:${opacity}; border-left:3px solid ${typeColor}; padding:7px 9px; background:rgba(255,255,255,0.03); border-radius:4px;">
            <div style="display:flex; justify-content:space-between; align-items:flex-start; gap:6px;">
              <strong style="color:var(--text-primary); font-size:12px;">${escapeHtml(n.title)}</strong>
              <div style="display:flex; align-items:center; gap:4px; flex-shrink:0;">
                <span style="font-size:10px; color:var(--text-muted); white-space:nowrap;">${escapeHtml(stateTag)} · ${escapeHtml(timeText)}</span>
                ${ackBtn}
                <button type="button" class="btn btn-secondary btn-xs"
                        data-notif-id="${safeId}" data-notif-fp="${safeFp}"
                        onclick="event.stopPropagation(); dismissNotification(this.dataset.notifId, this.dataset.notifFp)"
                        title="Eliminar de la lista"
                        style="padding:1px 6px; font-size:11px; line-height:1.2; color:var(--accent-danger);">×</button>
              </div>
            </div>
            <div style="font-size:11px; margin-top:3px; color:var(--text-secondary);">${escapeHtml(n.message)}</div>
          </div>
        `;
      }).join('');
    }
  }

  renderSystemBanners();
}

function renderSystemBanners() {
  const container = document.getElementById('system-banners');
  if (!container) return;

  const urgent = mergedNotifications().filter(
    n => !n.acked && (n.sticky || n.severity === 'danger' || n.severity === 'warning' || n.type === 'danger' || n.type === 'warning')
  );
  if (urgent.length === 0) {
    container.innerHTML = '';
    container.style.display = 'none';
    return;
  }

  container.style.display = 'flex';
  container.style.flexDirection = 'column';
  container.style.gap = '8px';
  container.innerHTML = urgent.map(n => {
    const sev = n.severity || n.type || 'warning';
    const isDanger = sev === 'danger';
    const boxClass = isDanger ? 'alert-box-danger' : 'alert-box-warning';
    const iconHref = isDanger ? '#icon-x-circle' : '#icon-alert-triangle';
    return `
      <div class="alert-box ${boxClass}" style="display:flex; justify-content:space-between; align-items:center; margin:0;">
        <div style="display:flex; align-items:center; gap:8px;">
          <svg class="icon icon-sm" style="flex-shrink:0;"><use href="${iconHref}"></use></svg>
          <div>
            <strong>${escapeHtml(n.title)}:</strong> <span>${escapeHtml(n.message)}</span>
          </div>
        </div>
        <button type="button" class="btn btn-secondary btn-xs"
                data-banner-id="${escapeHtml(n.id)}"
                data-banner-fp="${escapeHtml(n.fingerprint || '')}"
                onclick="dismissBanner(this.dataset.bannerId, this.dataset.bannerFp)"
                style="padding:2px 8px; font-size:11px;">Entendido</button>
      </div>
    `;
  }).join('');
}

async function persistNotificationAction(endpoint, id, fingerprint) {
  if (!fingerprint || String(id).startsWith('notif_')) return;
  try {
    await apiFetch(endpoint, {
      method: 'POST',
      body: JSON.stringify({ id, fingerprint }),
    });
  } catch (_e) { }
}

async function ackNotification(id, fingerprint) {
  if (!id) return;
  _localNotifications = _localNotifications.map(n => (n.id === id ? { ...n, acked: true } : n));
  _systemNotifications = _systemNotifications.map(n => (n.id === id ? { ...n, acked: true } : n));
  renderSystemNotifications();
  await persistNotificationAction('/api/notifications/ack', id, fingerprint);
}

async function dismissNotification(id, fingerprint) {
  if (!id) return;
  _localNotifications = _localNotifications.filter(n => n.id !== id);
  _systemNotifications = _systemNotifications.filter(n => n.id !== id);
  renderSystemNotifications();
  await persistNotificationAction('/api/notifications/dismiss', id, fingerprint);
}

function openNotificationItem(id, fingerprint, view) {
  if (view && typeof switchView === 'function') {
    switchView(view);
  }
  const drawer = document.getElementById('notifications-drawer');
  if (drawer) drawer.style.display = 'none';
  ackNotification(id, fingerprint);
}

function dismissBanner(id, fingerprint) {
  ackNotification(id, fingerprint);
}

function toggleNotificationsDrawer() {
  unlockNotificationAudio();
  const drawer = document.getElementById('notifications-drawer');
  if (!drawer) return;
  const isHidden = (drawer.style.display === 'none' || !drawer.style.display);
  drawer.style.display = isHidden ? 'block' : 'none';
  if (isHidden) {
    pollNotifications();
  }
}

async function clearNotifications(dismiss = false) {
  unlockNotificationAudio();
  _localNotifications = [];
  if (dismiss) {
    _systemNotifications = [];
  } else {
    _systemNotifications = _systemNotifications.map(n => ({ ...n, acked: true }));
  }
  try {
    localStorage.removeItem('nas_system_notifications');
  } catch (_e) { }
  renderSystemNotifications();

  try {
    await apiFetch('/api/notifications/clear', {
      method: 'POST',
      body: JSON.stringify({ dismiss: Boolean(dismiss) }),
    });
  } catch (_e) { }
}

function addSystemNotification(item) {
  const severity = item.severity || item.type || 'info';
  const entry = {
    id: item.id || ('notif_' + Date.now() + '_' + Math.random().toString(36).slice(2, 7)),
    fingerprint: item.fingerprint || '',
    severity,
    type: severity,
    title: item.title || 'Aviso del sistema',
    message: item.message || '',
    view: item.view || '',
    time: item.time || formatNotifTime(),
    acked: false,
    sticky: Boolean(item.sticky),
  };

  const idx = _localNotifications.findIndex(x => x.id === entry.id);
  if (idx >= 0) {
    _localNotifications[idx] = entry;
  } else {
    _localNotifications.unshift(entry);
  }
  if (_localNotifications.length > 25) {
    _localNotifications = _localNotifications.slice(0, 25);
  }
  renderSystemNotifications();
}

async function pollNotifications() {
  if (_notifPollInFlight) return;
  _notifPollInFlight = true;
  try {
    const resp = await fetch('/api/notifications', {
      method: 'GET',
      credentials: 'same-origin',
      headers: { 'Accept': 'application/json' },
    });
    if (resp.status === 401) {
      stopNotificationPolling();
      return;
    }
    if (!resp.ok) return;

    const payload = await resp.json();
    const list = (payload && payload.data && Array.isArray(payload.data.notifications))
      ? payload.data.notifications
      : [];

    const incomingNew = [];
    const nextSeen = new Set();
    list.forEach(item => {
      if (item.fingerprint && !item.acked && !_seenFingerprints.has(item.fingerprint)) {
        incomingNew.push(item);
      }
      if (item.fingerprint) {
        nextSeen.add(item.fingerprint);
      }
    });

    _seenFingerprints = nextSeen;
    _systemNotifications = list;
    saveSeenFingerprints();
    renderSystemNotifications();

    _notifInitialized = true;

    if (incomingNew.length > 0) {
      incomingNew.slice(0, 3).forEach(n => {
        showToast(n.message, notifToastType(n.severity), { title: n.title, view: n.view });
        triggerBrowserPush(n, true);
      });
      if (incomingNew.length > 3) {
        showToast(`Tienes ${incomingNew.length - 3} aviso(s) adicional(es) en la campanita.`, 'info', {
          title: 'Más notificaciones pendientes',
        });
      }
      playNotificationSound(highestSeverity(incomingNew));
    }
  } catch (_e) {
    // Error transitorio de red durante reinicio del servicio: se ignora en segundo plano.
  } finally {
    _notifPollInFlight = false;
  }
}

function stopNotificationPolling() {
  if (_notifPollTimer) {
    clearInterval(_notifPollTimer);
    _notifPollTimer = null;
  }
}

function initSystemNotifications() {
  loadSeenFingerprints();
  preloadXpAudioElements();
  updateNotificationControlsUi();
  renderSystemNotifications();

  document.addEventListener('pointerdown', unlockNotificationAudio);
  document.addEventListener('keydown', unlockNotificationAudio);
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') {
      pollNotifications();
    }
  });

  pollNotifications();
  stopNotificationPolling();
  _notifPollTimer = setInterval(() => {
    const pushReady = typeof Notification !== 'undefined' && Notification.permission === 'granted';
    if (document.visibilityState === 'visible' || pushReady) {
      pollNotifications();
    }
  }, NOTIF_POLL_INTERVAL_MS);
}
