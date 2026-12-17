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
const _xpWavCache = new Map();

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

function buildXpSynthSampleBuffer(severity) {
  const sampleRate = 22050;
  // Acordes polifónicos inspirados en sonidos clásicos estilo Windows XP:
  // info (~XP Balloon), warning (~XP Exclamation), danger (~XP Critical Stop)
  const recipes = {
    info: {
      duration: 0.62,
      gain: 0.55,
      notes: [
        { start: 0.00, dur: 0.24, freqs: [659.25, 987.77], attack: 0.008, decay: 7.5, wood: 0.22 },
        { start: 0.11, dur: 0.48, freqs: [830.61, 987.77, 1318.51], attack: 0.008, decay: 5.0, wood: 0.18 },
      ],
    },
    warning: {
      duration: 0.66,
      gain: 0.58,
      notes: [
        { start: 0.00, dur: 0.20, freqs: [440.0, 554.37, 659.25], attack: 0.006, decay: 8.0, wood: 0.26 },
        { start: 0.14, dur: 0.50, freqs: [587.33, 739.99, 880.0], attack: 0.006, decay: 4.8, wood: 0.24 },
      ],
    },
    danger: {
      duration: 0.58,
      gain: 0.65,
      notes: [
        { start: 0.00, dur: 0.17, freqs: [174.61, 261.63, 415.30], attack: 0.004, decay: 10.0, wood: 0.38 },
        { start: 0.12, dur: 0.44, freqs: [155.56, 233.08, 392.00], attack: 0.004, decay: 6.2, wood: 0.36 },
      ],
    },
  };
  const cfg = recipes[severity] || recipes.info;
  const totalSamples = Math.floor(sampleRate * cfg.duration);
  const mix = new Float32Array(totalSamples);

  for (const note of cfg.notes) {
    const startIdx = Math.floor(note.start * sampleRate);
    const lenIdx = Math.min(totalSamples - startIdx, Math.floor(note.dur * sampleRate));
    const nFreqs = note.freqs.length || 1;
    for (let i = 0; i < lenIdx; i++) {
      const t = i / sampleRate;
      const att = t < note.attack ? (t / note.attack) : 1.0;
      const env = att * Math.exp(-t * note.decay);
      let s = 0;
      for (let fIdx = 0; fIdx < nFreqs; fIdx++) {
        const f = note.freqs[fIdx];
        // Fundamental cálida + 2º/3º armónico para timbre campana/eléctrico estilo XP
        s += Math.sin(2 * Math.PI * f * t)
          + note.wood * Math.sin(2 * Math.PI * f * 2 * t)
          + (note.wood * 0.45) * Math.sin(2 * Math.PI * f * 3 * t);
      }
      mix[startIdx + i] += (s / nFreqs) * env * cfg.gain;
    }
  }

  // Eco corto sutil (48ms) característico de la cola espacial de XP
  const delaySamples = Math.floor(sampleRate * 0.048);
  for (let i = delaySamples; i < totalSamples; i++) {
    mix[i] += mix[i - delaySamples] * 0.18;
  }

  return { sampleRate, samples: mix };
}

function getXpWavDataUri(severity) {
  const key = severity === 'danger' ? 'danger' : (severity === 'warning' ? 'warning' : 'info');
  if (_xpWavCache.has(key)) return _xpWavCache.get(key);

  const { sampleRate, samples } = buildXpSynthSampleBuffer(key);
  const dataLen = samples.length * 2;
  const buf = new ArrayBuffer(44 + dataLen);
  const view = new DataView(buf);
  const writeStr = (off, str) => {
    for (let i = 0; i < str.length; i++) view.setUint8(off + i, str.charCodeAt(i));
  };

  writeStr(0, 'RIFF');
  view.setUint32(4, 36 + dataLen, true);
  writeStr(8, 'WAVE');
  writeStr(12, 'fmt ');
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  writeStr(36, 'data');
  view.setUint32(40, dataLen, true);

  for (let i = 0; i < samples.length; i++) {
    const clamped = Math.max(-0.98, Math.min(0.98, Math.tanh(samples[i])));
    view.setInt16(44 + i * 2, Math.round(clamped * 32767), true);
  }

  const bytes = new Uint8Array(buf);
  let bin = '';
  const chunk = 8192;
  for (let i = 0; i < bytes.length; i += chunk) {
    bin += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  const uri = 'data:audio/wav;base64,' + btoa(bin);
  _xpWavCache.set(key, uri);
  return uri;
}

async function unlockNotificationAudio() {
  try {
    const AudioCtor = window.AudioContext || window.webkitAudioContext;
    if (AudioCtor) {
      if (!_notifAudioCtx) {
        _notifAudioCtx = new AudioCtor();
      }
      if (_notifAudioCtx.state === 'suspended') {
        await _notifAudioCtx.resume();
      }
    }
    const running = !_notifAudioCtx || _notifAudioCtx.state === 'running';
    if (running) {
      document.removeEventListener('pointerdown', unlockNotificationAudio);
      document.removeEventListener('keydown', unlockNotificationAudio);
      if (_pendingSoundSeverity) {
        const queued = _pendingSoundSeverity;
        _pendingSoundSeverity = null;
        await playNotificationSound(queued);
      }
      return true;
    }
  } catch (_e) { }
  return false;
}

async function playNotificationSound(severity) {
  if (isNotificationSoundMuted()) return false;
  const kind = severity === 'danger' ? 'danger' : (severity === 'warning' ? 'warning' : 'info');

  // 1) Motor principal: Audio HTML5 con WAV PCM polifónico estilo XP en memoria
  try {
    const audio = new Audio(getXpWavDataUri(kind));
    audio.volume = 0.85;
    await audio.play();
    return true;
  } catch (_e) { }

  // 2) Respaldo: AudioContext BufferSource con colchón de 40ms tras resume()
  try {
    const AudioCtor = window.AudioContext || window.webkitAudioContext;
    if (!AudioCtor) {
      _pendingSoundSeverity = kind;
      return false;
    }
    if (!_notifAudioCtx) {
      _notifAudioCtx = new AudioCtor();
    }
    if (_notifAudioCtx.state !== 'running') {
      try {
        await _notifAudioCtx.resume();
      } catch (_e) { }
    }
    if (_notifAudioCtx.state !== 'running') {
      _pendingSoundSeverity = kind;
      return false;
    }

    const { sampleRate, samples } = buildXpSynthSampleBuffer(kind);
    const audioBuf = _notifAudioCtx.createBuffer(1, samples.length, sampleRate);
    audioBuf.copyToChannel(samples, 0);
    const src = _notifAudioCtx.createBufferSource();
    src.buffer = audioBuf;
    src.connect(_notifAudioCtx.destination);
    src.start(_notifAudioCtx.currentTime + 0.04);
    return true;
  } catch (_e) {
    _pendingSoundSeverity = kind;
    return false;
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

async function toggleNotificationSound() {
  await unlockNotificationAudio();
  const next = !isNotificationSoundMuted();
  try {
    localStorage.setItem(NOTIF_MUTED_STORAGE_KEY, next ? '1' : '0');
  } catch (_e) { }
  updateNotificationControlsUi();
  if (!next) {
    await playNotificationSound('info');
  }
}

async function testNotificationAlert() {
  if (isNotificationSoundMuted()) {
    showToast('El sonido está silenciado. Pulsa "Silencio" para reactivarlo.', 'warning', {
      title: 'Audio silenciado',
    });
  }
  await unlockNotificationAudio();
  const sample = {
    id: 'nas:test:alert',
    title: 'Prueba de notificación',
    message: 'Tono estilo XP, aviso flotante y push del panel listos.',
    view: 'dashboard',
    severity: 'warning',
    fingerprint: 'test-' + Date.now(),
  };
  showToast(sample.message, 'warning', { title: sample.title, view: sample.view });
  const played = await playNotificationSound(sample.severity);
  if (!played && !isNotificationSoundMuted()) {
    showToast('El navegador bloqueó el audio o no detecta salida de sonido activa en este equipo.', 'info', {
      title: 'Audio no reproducido',
    });
  }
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
  if (!ts) return new Date().toLocaleTimeString();
  const ms = Number(ts) > 1e12 ? Number(ts) : Number(ts) * 1000;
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
    time: item.time || new Date().toLocaleTimeString(),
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

    const wasInitialized = _notifInitialized;
    _notifInitialized = true;

    if (incomingNew.length > 0) {
      incomingNew.slice(0, 3).forEach(n => {
        showToast(n.message, notifToastType(n.severity), { title: n.title, view: n.view });
        if (wasInitialized) {
          triggerBrowserPush(n, true);
        }
      });
      if (incomingNew.length > 3) {
        showToast(`Y ${incomingNew.length - 3} notificación(es) nueva(s) más en la campanita.`, 'info', {
          title: 'Centro de notificaciones',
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
