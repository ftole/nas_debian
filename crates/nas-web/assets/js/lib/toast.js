function normalizeToastLevel(type) {
  const raw = String(type || 'info').toLowerCase();
  if (raw === 'error' || raw === 'danger') return 'danger';
  if (raw === 'warning' || raw === 'warn') return 'warning';
  if (raw === 'success' || raw === 'ok') return 'success';
  return 'info';
}

const TOAST_VIEW_LABELS = {
  dashboard: 'Resumen',
  services: 'Servicios',
  backups: 'Respaldos',
  storage: 'Almacenamiento',
  logs: 'Bitácoras',
  files: 'Archivos',
};

function showToast(message, type = 'info', options = {}) {
  const opts = (typeof options === 'number') ? { duration: options } : (options || {});
  const container = document.getElementById('toast-container');
  if (!container) return;

  const level = normalizeToastLevel(type);
  const meta = {
    danger: { icon: '#icon-x-circle', title: 'Atención requerida', duration: 6800 },
    warning: { icon: '#icon-alert-triangle', title: 'Aviso importante', duration: 6000 },
    success: { icon: '#icon-check-circle', title: 'Listo', duration: 4200 },
    info: { icon: '#icon-info', title: 'Información', duration: 4800 },
  }[level];

  while (container.children.length >= 4 && container.firstElementChild) {
    container.firstElementChild.remove();
  }

  const toast = document.createElement('div');
  toast.className = `nas-toast nas-toast-${level}`;
  toast.setAttribute('role', level === 'danger' ? 'alert' : 'status');

  const iconWrap = document.createElement('div');
  iconWrap.className = 'nas-toast-icon';
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('class', 'icon icon-sm');
  const useEl = document.createElementNS('http://www.w3.org/2000/svg', 'use');
  useEl.setAttribute('href', meta.icon);
  svg.appendChild(useEl);
  iconWrap.appendChild(svg);

  const body = document.createElement('div');
  body.className = 'nas-toast-body';
  const titleEl = document.createElement('div');
  titleEl.className = 'nas-toast-title';
  titleEl.textContent = String(opts.title || meta.title);
  const msgEl = document.createElement('div');
  msgEl.className = 'nas-toast-msg';
  msgEl.textContent = ((level === 'danger' || level === 'warning') && typeof cleanErrorMessage === 'function')
    ? cleanErrorMessage(message)
    : String(message ?? '');
  body.appendChild(titleEl);
  body.appendChild(msgEl);

  if (opts.view && typeof switchView === 'function' && TOAST_VIEW_LABELS[opts.view]) {
    const actionEl = document.createElement('div');
    actionEl.className = 'nas-toast-action';
    actionEl.textContent = `Ir a ${TOAST_VIEW_LABELS[opts.view]} →`;
    body.appendChild(actionEl);
  }

  const closeBtn = document.createElement('button');
  closeBtn.type = 'button';
  closeBtn.className = 'nas-toast-close';
  closeBtn.setAttribute('aria-label', 'Cerrar notificación');
  closeBtn.textContent = '×';

  const duration = Number(opts.duration) > 0 ? Number(opts.duration) : meta.duration;
  const progressEl = document.createElement('div');
  progressEl.className = 'nas-toast-progress';
  progressEl.style.animationDuration = `${duration}ms`;

  let closed = false;
  let timerId = null;
  const dismiss = () => {
    if (closed) return;
    closed = true;
    if (timerId) clearTimeout(timerId);
    toast.classList.remove('is-visible');
    setTimeout(() => toast.remove(), 220);
  };

  const startTimer = () => {
    if (timerId) clearTimeout(timerId);
    timerId = setTimeout(dismiss, duration);
  };
  toast.addEventListener('mouseenter', () => {
    if (timerId) {
      clearTimeout(timerId);
      timerId = null;
    }
    progressEl.style.animationPlayState = 'paused';
  });
  toast.addEventListener('mouseleave', () => {
    if (!closed) {
      progressEl.style.animationPlayState = 'running';
      startTimer();
    }
  });

  closeBtn.addEventListener('click', (e) => {
    e.stopPropagation();
    dismiss();
  });

  if (opts.view && typeof switchView === 'function') {
    toast.classList.add('is-clickable');
    toast.addEventListener('click', () => {
      switchView(opts.view);
      dismiss();
    });
  }

  toast.appendChild(iconWrap);
  toast.appendChild(body);
  toast.appendChild(closeBtn);
  toast.appendChild(progressEl);
  container.appendChild(toast);

  requestAnimationFrame(() => toast.classList.add('is-visible'));
  startTimer();
}

// Reloj del Servidor en Vivo Sincronizado
const _serverClock = {
  timeDiffMs: 0,
  tzIana: 'America/Mexico_City',
  tzAbbr: 'CST',
  tzOffsetSec: -21600,
  formatter: null,
  timer: null
};


