const FRIENDLY_ERROR_RULES = [
  {
    test: /failed to fetch|networkerror|load failed|connection refused|no route to host|network is unreachable|host is down|err_network/i,
    message: 'No se pudo conectar con el servidor o el equipo remoto. Verifica que esté encendido y en red.',
  },
  {
    test: /timed?\s*out|etimedout/i,
    message: 'La operación tardó demasiado en responder. Verifica que el equipo esté disponible.',
  },
  {
    test: /name or service not known|could not resolve|eai_again/i,
    message: 'No se encontró ese nombre de equipo en la red. Revisa la dirección ingresada.',
  },
  {
    test: /nt_status_logon_failure|invalid credentials|bad user|usuario o contraseña|contraseña.*inv[aá]lida|credenciales inv[aá]lidas/i,
    message: 'Usuario o contraseña incorrectos. Revisa las credenciales e inténtalo de nuevo.',
  },
  {
    test: /permission denied|nt_status_access_denied|eacces|eperm|token csrf|no autorizad|sesi[oó]n expirada/i,
    message: 'No tienes permisos suficientes o tu sesión expiró. Recarga la página o inicia sesión de nuevo.',
  },
  {
    test: /mount error|smbclient|tree connect|nt_status_bad_network_name/i,
    message: 'No se pudo acceder a la carpeta compartida de red. Revisa el nombre, usuario y contraseña.',
  },
  {
    test: /device or resource busy|target is busy|ebusy/i,
    message: 'El disco o carpeta está en uso. Cierra los archivos abiertos e inténtalo de nuevo.',
  },
  {
    test: /no space left on device|enospc|espacio insuficiente/i,
    message: 'No queda espacio suficiente en el disco para completar la operación.',
  },
  {
    test: /\b(500|502|503)\b|bad gateway|service unavailable|error en respuesta del servidor|unexpected token/i,
    message: 'El panel se está reiniciando o devolvió una respuesta inesperada. Espera unos segundos e inténtalo de nuevo.',
  },
  {
    test: /sqlite|database is locked/i,
    message: 'El sistema está guardando otro cambio en este instante. Inténtalo de nuevo en un momento.',
  },
  {
    test: /no such file or directory|enoent/i,
    message: 'No se encontró el archivo o carpeta seleccionado.',
  },
  {
    test: /el comando .* fall[oó]|systemctl|systemd/i,
    message: 'No se pudo completar la acción sobre el servicio. Revisa su estado o consulta las bitácoras.',
  },
  {
    test: /btrfs|lvm|pvcreate|vgcreate|lvcreate|parted|wipefs|mkfs/i,
    message: 'No se pudo aplicar el cambio en el disco. Verifica que no esté montado o dañado.',
  },
  {
    test: /smartctl/i,
    message: 'No se pudo consultar el estado de salud de este disco.',
  },
];

function cleanErrorMessage(raw) {
  if (raw === null || raw === undefined) return '';
  let str = String(raw).trim();

  // Desempaquetar recursivamente strings JSON si vienen serializados
  for (let i = 0; i < 3; i++) {
    if (str.startsWith('{') && str.endsWith('}')) {
      try {
        const parsed = JSON.parse(str);
        if (parsed && typeof parsed === 'object') {
          const candidate = parsed.error || parsed.message || parsed.output;
          if (candidate && typeof candidate === 'string') {
            str = candidate.trim();
            continue;
          }
        }
      } catch (_e) {
        // No es JSON válido
      }
    }
    break;
  }

  // Eliminar referencias técnicas a páginas de manual, rutas de binarios y códigos de salida
  if (str.includes('Refer to the mount.cifs')) {
    str = str.split(/Refer to the mount\.cifs/i)[0].trim();
  }
  str = str
    .replace(/^(operaci[oó]n denegada|error|fallo|aviso)\s*:\s*/i, '')
    .replace(/\s*\((?:c[oó]digo|code|exit\s*status)\s*-?\d+\)/gi, '')
    .replace(/\/usr\/(?:local\/)?s?bin\/[a-z0-9_.-]+/gi, 'herramienta del sistema')
    .trim();

  for (const rule of FRIENDLY_ERROR_RULES) {
    if (rule.test.test(str)) {
      return rule.message;
    }
  }

  if (/^HTTP\s+\d{3}$/i.test(str)) {
    return 'No se pudo completar la solicitud. Inténtalo de nuevo en unos segundos.';
  }

  return str;
}

function isValidIanaTimezone(tz) {
  if (!tz || typeof tz !== 'string') return false;
  return tz.includes('/') || tz === 'UTC';
}

function formatServerTimeMs(ms, withSeconds = true) {
  const numericMs = Number.isFinite(Number(ms))
    ? Number(ms)
    : Date.now() + _serverClock.timeDiffMs;
  if (_serverClock.formatter && withSeconds) {
    try {
      return _serverClock.formatter.format(new Date(numericMs));
    } catch (e) {
      // Usa el respaldo por desplazamiento UTC fijo
    }
  } else if (isValidIanaTimezone(_serverClock.tzIana)) {
    try {
      return new Intl.DateTimeFormat('en-GB', {
        timeZone: _serverClock.tzIana,
        hour: '2-digit',
        minute: '2-digit',
        ...(withSeconds ? { second: '2-digit' } : {}),
        hour12: false
      }).format(new Date(numericMs));
    } catch (e) {
      // Usa el respaldo por desplazamiento UTC fijo
    }
  }
  const serverDate = new Date(numericMs + (_serverClock.tzOffsetSec * 1000));
  const pad = n => String(n).padStart(2, '0');
  const hm = `${pad(serverDate.getUTCHours())}:${pad(serverDate.getUTCMinutes())}`;
  return withSeconds ? `${hm}:${pad(serverDate.getUTCSeconds())}` : hm;
}

function initServerClock(serverConfig) {
  if (!serverConfig) return;
  if (typeof serverConfig === 'object') {
    const initialTimestampSec = serverConfig.timestamp || Math.floor(Date.now() / 1000);
    _serverClock.timeDiffMs = (initialTimestampSec * 1000) - Date.now();
    if (serverConfig.timezone) _serverClock.tzIana = serverConfig.timezone;
    if (serverConfig.tz) _serverClock.tzAbbr = serverConfig.tz;
    if (typeof serverConfig.offset === 'number') _serverClock.tzOffsetSec = serverConfig.offset;
  } else {
    const initialTimestampSec = Number(serverConfig) || Math.floor(Date.now() / 1000);
    _serverClock.timeDiffMs = (initialTimestampSec * 1000) - Date.now();
    if (arguments[1]) _serverClock.tzAbbr = arguments[1];
  }

  _serverClock.formatter = null;
  if (isValidIanaTimezone(_serverClock.tzIana)) {
    try {
      _serverClock.formatter = new Intl.DateTimeFormat('en-GB', {
        timeZone: _serverClock.tzIana,
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
        hour12: false
      });
    } catch (e) {
      _serverClock.formatter = null;
    }
  }

  updateServerClockDisplay();
  if (!_serverClock.timer) {
    _serverClock.timer = setInterval(updateServerClockDisplay, 1000);
  }
}


function updateServerClockDisplay(newTzAbbr) {
  const clockEl = document.getElementById('header-server-clock');
  if (!clockEl) return;

  if (newTzAbbr && typeof newTzAbbr === 'string') {
    _serverClock.tzAbbr = newTzAbbr;
  }

  const nowServerMs = Date.now() + _serverClock.timeDiffMs;
  const timeStr = formatServerTimeMs(nowServerMs, true);

  clockEl.textContent = timeStr;

  const tzEl = document.getElementById('header-server-tz');
  if (tzEl && _serverClock.tzAbbr) {
    tzEl.textContent = _serverClock.tzAbbr;
  }

  const pillEl = document.getElementById('header-clock-pill');
  if (pillEl) {
    pillEl.title = `Hora local del servidor NAS: ${timeStr} ${_serverClock.tzAbbr} (${_serverClock.tzIana || 'Local'})`;
  }
}


function toggleTheme() {
  const html = document.documentElement;
  const current = html.getAttribute('data-theme') || 'dark';
  const next = current === 'dark' ? 'light' : 'dark';
  html.setAttribute('data-theme', next);

  try {
    localStorage.setItem('nas_theme', next);
  } catch (e) {
    console.warn('No se pudo persistir la preferencia de tema en localStorage:', e);
  }
}


function escapeHtml(str) {
  if (typeof str !== 'string') return String(str ?? '');
  return str.replace(/[&<>'"]/g,
    tag => ({
      '&': '&amp;',
      '<': '&lt;',
      '>': '&gt;',
      "'": '&#39;',
      '"': '&quot;'
    }[tag] || tag)
  );
}

