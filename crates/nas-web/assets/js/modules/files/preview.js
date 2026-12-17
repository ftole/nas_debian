// ==============================================================================
// Previsualizador de Archivos (Previewer 100% Offline con Editor Integrado)
// ==============================================================================
function showPreviewFallback(fileName, detailsText, metaText) {
  const loading = document.getElementById('preview-loading');
  const binaryContainer = document.getElementById('preview-binary-container');
  const metaEl = document.getElementById('preview-file-meta');
  if (loading) loading.style.display = 'none';
  if (binaryContainer) {
    binaryContainer.style.display = 'block';
    const bName = document.getElementById('preview-binary-name');
    const bDet = document.getElementById('preview-binary-details');
    if (bName) bName.textContent = fileName;
    if (bDet) bDet.textContent = detailsText;
  }
  if (metaEl && metaText) metaEl.textContent = metaText;
}

async function previewFile(relPath, fileName) {
  fileName = fileName || (relPath ? relPath.split('/').pop() : 'archivo');
  if (AppState.files.currentPreviewFile?.relPath === relPath && document.getElementById('modal-file-preview')?.classList.contains('active')) {
    return;
  }
  AppState.files.currentPreviewFile = { relPath, fileName };
  AppState.files.currentPreviewText = '';
  AppState.files.isEditingPreview = false;

  const modal = document.getElementById('modal-file-preview');
  if (!modal) return;

  const titleEl = document.getElementById('preview-file-name');
  const metaEl = document.getElementById('preview-file-meta');
  const iconEl = document.getElementById('preview-header-icon');
  const copyBtn = document.getElementById('btn-preview-copy');
  const editBtn = document.getElementById('btn-preview-edit');
  const saveBtn = document.getElementById('btn-preview-save');
  const editLabel = document.getElementById('btn-preview-edit-label');
  const loading = document.getElementById('preview-loading');
  const loadingText = document.getElementById('preview-loading-text');
  const codeContainer = document.getElementById('preview-code-container');
  const contentEl = document.getElementById('preview-code-content');
  const editorEl = document.getElementById('preview-code-editor');
  const imgContainer = document.getElementById('preview-image-container');
  const pdfContainer = document.getElementById('preview-pdf-container');
  const mediaContainer = document.getElementById('preview-media-container');
  const binaryContainer = document.getElementById('preview-binary-container');
  const spreadsheetContainer = document.getElementById('preview-spreadsheet-container');
  const docxContainer = document.getElementById('preview-docx-container');
  const pptxContainer = document.getElementById('preview-pptx-container');
  const archiveContainer = document.getElementById('preview-archive-container');
  const archiveBackbar = document.getElementById('preview-archive-backbar');

  const ext = fileName.includes('.') ? fileName.split('.').pop().toLowerCase() : '';
  const meta = getFileTypeMeta({ name: fileName, is_dir: false });

  // Buscar el elemento actual para obtener su tamaño formateado si ya existe
  const cleanRel = String(relPath || '').replace(/^\/+/, '');
  const currentItem = (AppState.files.items || []).find(i => String(i.relative_path || i.path || '').replace(/^\/+/, '') === cleanRel || i.name === fileName);
  let sizeFormatted = currentItem ? getFileFormattedSize(currentItem) : '';

  // Configurar encabezado de la modal con el color representativo del fichero
  const modalHeader = modal.querySelector('.modal-header');
  const headerBgColor = meta.headerBg || meta.color;
  if (modalHeader) {
    modalHeader.style.backgroundColor = headerBgColor;
    const textColor = getContrastTextColor(headerBgColor);
    const isLightHeader = textColor === '#0f172a';
    modalHeader.style.borderBottomColor = isLightHeader ? 'rgba(0, 0, 0, 0.12)' : 'rgba(0, 0, 0, 0.25)';
    modalHeader.style.setProperty('--preview-header-bg', headerBgColor);
    modalHeader.style.setProperty('--preview-header-border', isLightHeader ? 'rgba(0, 0, 0, 0.12)' : 'rgba(0, 0, 0, 0.25)');
    modalHeader.style.setProperty('--preview-header-text', textColor);
    modalHeader.style.setProperty('--preview-header-meta', isLightHeader ? 'rgba(15, 23, 42, 0.8)' : 'rgba(255, 255, 255, 0.85)');
    modalHeader.style.setProperty('--preview-btn-bg', isLightHeader ? 'rgba(0, 0, 0, 0.08)' : 'rgba(255, 255, 255, 0.18)');
    modalHeader.style.setProperty('--preview-btn-border', isLightHeader ? 'rgba(0, 0, 0, 0.15)' : 'rgba(255, 255, 255, 0.3)');
    modalHeader.style.setProperty('--preview-btn-hover-bg', isLightHeader ? 'rgba(0, 0, 0, 0.15)' : 'rgba(255, 255, 255, 0.28)');

    if (titleEl) titleEl.style.color = textColor;
    if (metaEl) metaEl.style.color = isLightHeader ? 'rgba(15, 23, 42, 0.8)' : 'rgba(255, 255, 255, 0.85)';
    if (iconEl) {
      iconEl.style.color = textColor;
      iconEl.querySelector('use')?.setAttribute('href', meta.icon);
    }
    const closeBtn = modalHeader.querySelector('.modal-close');
    if (closeBtn) closeBtn.style.color = textColor;

    modalHeader.querySelectorAll('.btn-secondary').forEach(b => {
      b.style.backgroundColor = isLightHeader ? 'rgba(0, 0, 0, 0.08)' : 'rgba(255, 255, 255, 0.18)';
      b.style.color = textColor;
      b.style.borderColor = isLightHeader ? 'rgba(0, 0, 0, 0.15)' : 'rgba(255, 255, 255, 0.3)';
    });

    if (saveBtn) {
      saveBtn.style.backgroundColor = isLightHeader ? '#0f172a' : '#ffffff';
      saveBtn.style.color = isLightHeader ? '#ffffff' : '#0f172a';
      saveBtn.style.borderColor = 'transparent';
    }
  }

  if (titleEl) titleEl.textContent = fileName;
  if (metaEl) metaEl.textContent = sizeFormatted ? `${sizeFormatted} • ${meta.typeLabel}` : meta.typeLabel;
  if (loadingText) loadingText.textContent = 'Cargando previsualización...';
  if (copyBtn) copyBtn.style.display = 'none';
  if (editBtn) editBtn.style.display = 'none';
  if (saveBtn) saveBtn.style.display = 'none';
  if (editLabel) editLabel.textContent = 'Editar';
  if (contentEl) contentEl.style.display = 'block';
  if (editorEl) editorEl.style.display = 'none';

  // Ocultar todos los contenedores y mostrar cargando
  [codeContainer, imgContainer, pdfContainer, mediaContainer, binaryContainer, spreadsheetContainer, docxContainer, pptxContainer, archiveContainer].forEach(c => {
    if (c) c.style.display = 'none';
  });
  if (archiveBackbar) archiveBackbar.style.display = 'none';
  ArchiveInspector.current = null;
  if (loading) loading.style.display = 'flex';

  openModal('modal-file-preview');

  const root = encodeURIComponent(AppState.files.root || 'nas');
  const encodedPath = encodeURIComponent(relPath);

  // 1. Imágenes (incluye saneamiento seguro para SVG sin debilitar /api/files/raw)
  if (['png', 'jpg', 'jpeg', 'gif', 'svg', 'webp', 'bmp', 'ico'].includes(ext)) {
    const rawUrl = `/api/files/raw?root=${root}&path=${encodedPath}&_t=${Date.now()}`;
    const imgEl = document.getElementById('preview-img-element');
    if (imgEl) {
      imgEl.onload = () => {
        if (loading) loading.style.display = 'none';
        if (imgContainer) imgContainer.style.display = 'flex';
        if (metaEl) metaEl.textContent = `${sizeFormatted ? sizeFormatted + ' • ' : ''}Imagen ${ext.toUpperCase()} • ${imgEl.naturalWidth}x${imgEl.naturalHeight} px`;
      };
      imgEl.onerror = () => {
        showPreviewFallback(fileName, 'Error al cargar imagen para previsualización.');
      };

      if (ext === 'svg') {
        try {
          const resp = await fetch(rawUrl, { credentials: 'same-origin' });
          if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
          const rawSvg = await resp.text();
          const parser = new DOMParser();
          const doc = parser.parseFromString(rawSvg, 'image/svg+xml');
          if (doc.querySelector('parsererror') || !doc.documentElement || doc.documentElement.localName !== 'svg') {
            throw new Error('SVG inválido');
          }
          doc.querySelectorAll('script, foreignObject, iframe, object, embed, animate, set, animateTransform, style, meta, link').forEach(n => n.remove());
          doc.querySelectorAll('*').forEach(el => {
            for (const attr of Array.from(el.attributes)) {
              const name = attr.name.toLowerCase();
              const val = (attr.value || '').replace(/[\u0000-\u0020]+/g, '').toLowerCase();
              if (
                name.startsWith('on') ||
                val.startsWith('javascript:') ||
                val.startsWith('vbscript:') ||
                val.startsWith('data:text/html') ||
                val.startsWith('data:image/svg+xml') ||
                val.startsWith('data:application/xhtml+xml') ||
                ((name === 'href' || name === 'xlink:href') && val && !val.startsWith('#'))
              ) {
                el.removeAttribute(attr.name);
              }
            }
          });
          const safeSvg = new XMLSerializer().serializeToString(doc.documentElement);
          imgEl.src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(safeSvg);
        } catch (_) {
          imgEl.onerror();
        }
      } else {
        imgEl.src = rawUrl;
      }
    }
    return;
  }

  // 2. PDF
  if (ext === 'pdf') {
    const rawUrl = `/api/files/raw?root=${root}&path=${encodedPath}#toolbar=1`;
    const frame = document.getElementById('preview-pdf-frame');
    if (frame) frame.src = rawUrl;
    if (loading) loading.style.display = 'none';
    if (pdfContainer) pdfContainer.style.display = 'block';
    if (metaEl) metaEl.textContent = `${sizeFormatted ? sizeFormatted + ' • ' : ''}Documento PDF (Visualizador nativo del navegador)`;
    return;
  }

  // 3. Audio / Video HTML5
  if (['mp4', 'webm', 'mp3', 'wav', 'ogg'].includes(ext)) {
    const rawUrl = `/api/files/raw?root=${root}&path=${encodedPath}`;
    const isVid = ['mp4', 'webm'].includes(ext);
    const vidEl = document.getElementById('preview-video-element');
    const audEl = document.getElementById('preview-audio-element');

    if (isVid && vidEl) {
      vidEl.src = rawUrl;
      vidEl.style.display = 'block';
      if (audEl) audEl.style.display = 'none';
    } else if (audEl) {
      audEl.src = rawUrl;
      audEl.style.display = 'block';
      if (vidEl) vidEl.style.display = 'none';
    }

    if (loading) loading.style.display = 'none';
    if (mediaContainer) mediaContainer.style.display = 'flex';
    if (metaEl) metaEl.textContent = `${sizeFormatted ? sizeFormatted + ' • ' : ''}${isVid ? 'Video' : 'Audio'} multimedia • ${ext.toUpperCase()}`;
    return;
  }

  // 4. Hojas de Cálculo (Excel: .xlsx, .xls, .xlsm, .xlsb, .ods, .csv, .tsv) — Opción 3 SheetJS Local
  if (['xlsx', 'xls', 'xlsm', 'xlsb', 'ods', 'csv', 'tsv'].includes(ext)) {
    try {
      if (typeof XLSX === 'undefined') {
        if (loadingText) loadingText.textContent = 'Cargando motor local de hojas de cálculo...';
        await loadScriptLazy('/js/vendor/xlsx.full.min.js');
      }

      if (loadingText) loadingText.textContent = 'Descargando y procesando hoja de cálculo...';

      const rawUrl = `/api/files/raw?root=${root}&path=${encodedPath}&_t=${Date.now()}`;
      const response = await fetch(rawUrl);
      if (!response.ok) throw new Error(`HTTP ${response.status} al descargar archivo.`);

      const arrayBuffer = await response.arrayBuffer();
      if (!sizeFormatted && arrayBuffer && arrayBuffer.byteLength) {
        sizeFormatted = formatBytesLocal(arrayBuffer.byteLength);
      }
      const workbook = XLSX.read(new Uint8Array(arrayBuffer), { type: 'array', cellDates: true });

      if (!workbook.SheetNames || workbook.SheetNames.length === 0) {
        throw new Error('El libro no contiene hojas de cálculo legibles.');
      }

      AppState.files.currentWorkbook = workbook;
      AppState.files.currentSheetName = workbook.SheetNames[0];

      renderSpreadsheetWorkbook(workbook, fileName);

      if (loading) loading.style.display = 'none';
      if (spreadsheetContainer) spreadsheetContainer.style.display = 'flex';
      if (metaEl) {
        metaEl.textContent = `${sizeFormatted ? sizeFormatted + ' • ' : ''}Hoja de cálculo (${ext.toUpperCase()}) • ${workbook.SheetNames.length} hoja(s)`;
      }
      return;
    } catch (err) {
      console.error('Error al procesar hoja de cálculo:', err);
      showPreviewFallback(
        fileName,
        `No se pudo previsualizar la hoja de cálculo: ${err.message || 'error de procesamiento'}`,
        `${sizeFormatted ? sizeFormatted + ' • ' : ''}Hoja de cálculo`
      );
      return;
    }
  }

  // 5. Documentos Word OOXML (.docx, .docm, .dotx) — docx-preview Local
  if (['docx', 'docm', 'dotx'].includes(ext)) {
    try {
      if (typeof JSZip === 'undefined') {
        if (loadingText) loadingText.textContent = 'Cargando motor de descompresión...';
        await loadScriptLazy('/js/vendor/jszip.min.js');
      }
      if (typeof docx === 'undefined') {
        if (loadingText) loadingText.textContent = 'Cargando motor de documentos Word...';
        await loadScriptLazy('/js/vendor/docx-preview.min.js');
      }

      if (loadingText) loadingText.textContent = 'Renderizando documento Word...';

      const rawUrl = `/api/files/raw?root=${root}&path=${encodedPath}&_t=${Date.now()}`;
      const response = await fetch(rawUrl);
      if (!response.ok) throw new Error(`HTTP ${response.status} al descargar documento.`);

      const arrayBuffer = await response.arrayBuffer();
      if (!sizeFormatted && arrayBuffer && arrayBuffer.byteLength) {
        sizeFormatted = formatBytesLocal(arrayBuffer.byteLength);
      }
      const docxContentEl = document.getElementById('preview-docx-content');
      if (docxContentEl) {
        // Renderizamos en nodo desconectado, saneamos y montamos en un iframe sandbox sin scripts.
        const offDom = document.createElement('div');
        const styleHost = document.createElement('div');
        await docx.renderAsync(arrayBuffer, offDom, styleHost, {
          className: 'docx-document-rendered',
          inWrapper: true,
          ignoreWidth: false,
          ignoreHeight: false,
          ignoreLastRenderedPageBreak: true,
          breakPages: true,
          renderHeaders: true,
          renderFooters: true,
          renderFootnotes: true,
          renderEndnotes: true,
          useBase64URL: true,
        });
        offDom.querySelectorAll('script, iframe, object, embed, form, base, meta').forEach(n => n.remove());
        offDom.querySelectorAll('*').forEach(el => {
          for (const attr of Array.from(el.attributes)) {
            const name = attr.name.toLowerCase();
            const val = (attr.value || '').trim().toLowerCase();
            if (name.startsWith('on') || val.startsWith('javascript:') || val.startsWith('vbscript:')) {
              el.removeAttribute(attr.name);
            }
          }
        });
        const hasVisibleContent =
          (offDom.textContent || '').trim().length > 0 ||
          offDom.querySelectorAll('img, table, svg, canvas').length > 0;
        if (!hasVisibleContent) {
          throw new Error('El documento no contiene contenido renderizable (puede estar cifrado o dañado).');
        }
        const stylesHtml = Array.from(styleHost.querySelectorAll('style'))
          .map(s => `<style>${(s.textContent || '').replace(/<\/style/gi, '')}</style>`)
          .join('\n');
        const overrideCss = `<style>
          html, body { margin: 0; padding: 0; background: #3b4252; color: #111; font-family: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif; }
          .docx-document-rendered-wrapper { background: #3b4252 !important; padding: 20px 12px !important; display: flex !important; flex-direction: column !important; align-items: center !important; min-height: 100vh; box-sizing: border-box; }
          section.docx-document-rendered { background: #fff !important; box-shadow: 0 6px 24px rgba(0, 0, 0, 0.35) !important; margin: 0 auto 20px auto !important; max-width: 100% !important; height: auto !important; overflow-x: auto !important; }
          section.docx-document-rendered img { max-width: 100%; height: auto; }
          section.docx-document-rendered table { max-width: 100%; }
        </style>`;
        const safeSrcDoc = `<!DOCTYPE html><html><head><meta charset="utf-8">${stylesHtml}${overrideCss}</head><body>${offDom.innerHTML}</body></html>`;
        docxContentEl.textContent = '';
        const iframe = document.createElement('iframe');
        iframe.setAttribute('sandbox', '');
        iframe.setAttribute('referrerpolicy', 'no-referrer');
        iframe.style.width = '100%';
        iframe.style.height = '100%';
        iframe.style.minHeight = '70vh';
        iframe.style.flex = '1';
        iframe.style.display = 'block';
        iframe.style.border = '0';
        iframe.style.background = '#3b4252';
        iframe.srcdoc = safeSrcDoc;
        docxContentEl.appendChild(iframe);
      }

      if (loading) loading.style.display = 'none';
      if (docxContainer) docxContainer.style.display = 'flex';
      if (metaEl) {
        metaEl.textContent = `${sizeFormatted ? sizeFormatted + ' • ' : ''}Documento Word (.${ext.toUpperCase()}) • Renderizado local seguro`;
      }
      return;
    } catch (err) {
      console.error('Error al renderizar documento Word:', err);
      showPreviewFallback(
        fileName,
        `No se pudo previsualizar el documento Word: ${err.message || 'error de renderizado'}`,
        `${sizeFormatted ? sizeFormatted + ' • ' : ''}Documento Word`
      );
      return;
    }
  }

  // 6. Presentaciones PowerPoint (.pptx, .pptm, .potx) — Inspector de Diapositivas Local
  if (['pptx', 'pptm', 'potx'].includes(ext)) {
    try {
      if (typeof JSZip === 'undefined') {
        if (loadingText) loadingText.textContent = 'Cargando motor de descompresión...';
        await loadScriptLazy('/js/vendor/jszip.min.js');
      }

      if (loadingText) loadingText.textContent = 'Extrayendo diapositivas...';

      const rawUrl = `/api/files/raw?root=${root}&path=${encodedPath}&_t=${Date.now()}`;
      const response = await fetch(rawUrl);
      if (!response.ok) throw new Error(`HTTP ${response.status} al descargar presentación.`);

      const arrayBuffer = await response.arrayBuffer();
      if (!sizeFormatted && arrayBuffer && arrayBuffer.byteLength) {
        sizeFormatted = formatBytesLocal(arrayBuffer.byteLength);
      }
      const zip = await JSZip.loadAsync(arrayBuffer);

      const slideEntries = [];
      zip.forEach((entryPath, file) => {
        const match = entryPath.match(/^ppt\/slides\/slide(\d+)\.xml$/i);
        if (match) {
          slideEntries.push({ num: parseInt(match[1], 10), file });
        }
      });

      slideEntries.sort((a, b) => a.num - b.num);

      if (slideEntries.length === 0) {
        throw new Error('La presentación no contiene diapositivas legibles.');
      }

      const parser = new DOMParser();
      const parsedSlides = [];

      for (const entry of slideEntries) {
        const xmlText = await entry.file.async('text');
        const xmlDoc = parser.parseFromString(xmlText, 'application/xml');

        const paragraphs = [];
        const pElements = xmlDoc.getElementsByTagNameNS('*', 'p');
        for (let i = 0; i < pElements.length; i++) {
          const tElements = pElements[i].getElementsByTagNameNS('*', 't');
          let text = '';
          for (let j = 0; j < tElements.length; j++) {
            text += tElements[j].textContent || '';
          }
          text = text.trim();
          if (text) paragraphs.push(text);
        }

        const title = paragraphs.length > 0 ? paragraphs[0] : `Diapositiva ${entry.num}`;
        const bodyParagraphs = paragraphs.length > 1 ? paragraphs.slice(1) : [];

        parsedSlides.push({
          num: entry.num,
          title,
          paragraphs: bodyParagraphs,
        });
      }

      AppState.files.pptxSlides = parsedSlides;
      AppState.files.pptxCurrentIndex = 0;

      renderPptxPresentation(parsedSlides);

      if (loading) loading.style.display = 'none';
      if (pptxContainer) pptxContainer.style.display = 'flex';
      if (metaEl) {
        metaEl.textContent = `${sizeFormatted ? sizeFormatted + ' • ' : ''}Presentación PowerPoint (.${ext.toUpperCase()}) • ${parsedSlides.length} diapositiva(s)`;
      }
      return;
    } catch (err) {
      console.error('Error al extraer diapositivas PowerPoint:', err);
      showPreviewFallback(
        fileName,
        `No se pudieron extraer diapositivas: ${err.message || 'formato no legible'}`,
        `${sizeFormatted ? sizeFormatted + ' • ' : ''}Presentación PowerPoint`
      );
      return;
    }
  }

  // 7. Formatos heredados o externos de Ofimática (.doc, .dot, .rtf, .odt, .ppt, .odp)
  if (['doc', 'dot', 'rtf', 'odt', 'ppt', 'odp'].includes(ext)) {
    const targetExt = ['ppt', 'odp'].includes(ext) ? 'pptx' : 'docx';
    showPreviewFallback(
      fileName,
      `Formato heredado o externo de ofimática (${ext.toUpperCase()}). Para previsualizarlo directamente en el navegador, guárdalo en formato moderno (.${targetExt}) o descárgalo.`,
      `${sizeFormatted ? sizeFormatted + ' • ' : ''}Documento ${ext.toUpperCase()} (Solo descarga)`
    );
    return;
  }

  // 7.5 Inspector de Archivos Comprimidos (.rar vía WASM local / .zip vía JSZip)
  if (['rar', 'zip', 'jar'].includes(ext)) {
    await previewArchiveFile(fileName, relPath, ext, sizeFormatted);
    return;
  }

  // 8. Archivos de Texto / Código / Configuración
  try {
    const res = await apiFetch(`/api/files/content?root=${root}&path=${encodedPath}`);
    const d = res.data || res;

    AppState.files.currentPreviewText = d.content || '';

    const lines = d.lines_count || (d.content ? d.content.split('\n').length : 0);
    const lineNumbersEl = document.getElementById('preview-line-numbers');

    if (contentEl) {
      contentEl.textContent = d.content || '';
    }
    if (editorEl) {
      editorEl.value = d.content || '';
      editorEl.onscroll = () => {
        if (lineNumbersEl) lineNumbersEl.scrollTop = editorEl.scrollTop;
      };
      editorEl.oninput = () => {
        const val = editorEl.value;
        AppState.files.currentPreviewText = val;
        if (contentEl) contentEl.textContent = val;
        updatePreviewLineNumbers(val);
      };
    }

    updatePreviewLineNumbers(d.content || '');

    if (metaEl) {
      metaEl.textContent = `${d.size_formatted || sizeFormatted || '0 B'} • ${lines} línea(s) • ${d.extension ? d.extension.toUpperCase() : 'TEXTO'}`;
    }

    const isProtected = typeof isProtectedFilePath === 'function' && isProtectedFilePath(relPath);
    if (copyBtn) copyBtn.style.display = 'inline-flex';
    if (editBtn) editBtn.style.display = isProtected ? 'none' : 'inline-flex';
    if (loading) loading.style.display = 'none';
    if (codeContainer) codeContainer.style.display = 'flex';

  } catch (err) {
    if (loading) loading.style.display = 'none';
    if (binaryContainer) {
      binaryContainer.style.display = 'block';
      const bName = document.getElementById('preview-binary-name');
      const bDet = document.getElementById('preview-binary-details');
      if (bName) bName.textContent = fileName;
      if (bDet) bDet.textContent = err.message || 'Archivo no legible como texto plano.';
    }
    if (metaEl) metaEl.textContent = `${sizeFormatted ? sizeFormatted + ' • ' : ''}Archivo binario`;
  }
}
