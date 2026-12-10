// Decode one frame at a time, independently of the interactive preview.
export function filmstrip(canvas, preview, durationMs) {
  let decoder = null, timer, renderedKey = '';
  function release() {
    if (!decoder) return;
    decoder.onloadedmetadata = decoder.onseeked = decoder.onerror = null;
    decoder.removeAttribute('src');
    decoder.load();
    decoder = null;
  }
  function clear() {
    renderedKey = '';
    canvas.width = canvas.width;
  }
  function draw() {
    const cssWidth = canvas.clientWidth, cssHeight = canvas.clientHeight;
    if (document.hidden || !cssWidth || !cssHeight || !preview.currentSrc || preview.readyState < 1) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const width = Math.max(1, Math.round(cssWidth * dpr));
    const height = Math.max(1, Math.round(cssHeight * dpr));
    const key = [preview.currentSrc, width, height, dpr].join('|');
    if (key === renderedKey) return;
    const source = document.createElement('video');
    decoder = source;
    source.muted = true;
    source.preload = 'auto';
    const count = Math.max(8, Math.min(14, Math.round(cssWidth / 68)));
    let index = 0;
    let context = null;
    function seek() {
      if (decoder !== source) return;
      const duration = Number.isFinite(source.duration) && source.duration > 0 ? source.duration : durationMs() / 1000;
      if (!Number.isFinite(duration) || duration <= 0) { release(); return; }
      source.currentTime = duration * (index + 0.5) / count;
    }
    source.onloadedmetadata = () => {
      if (decoder !== source) return;
      if (!source.videoWidth || !source.videoHeight) { release(); return; }
      seek();
    };
    source.onerror = () => { if (decoder === source) release(); };
    source.onseeked = () => {
      if (decoder !== source) return;
      if (!source.videoWidth || !source.videoHeight) { release(); return; }
      if (!context) {
        canvas.width = width;
        canvas.height = height;
        context = canvas.getContext('2d');
        if (!context) { release(); return; }
      }
      const left = Math.round(width * index / count);
      const cellWidth = Math.round(width * (index + 1) / count) - left;
      const scale = Math.max(cellWidth / source.videoWidth, height / source.videoHeight);
      const sw = cellWidth / scale, sh = height / scale;
      context.drawImage(source, (source.videoWidth - sw) / 2, (source.videoHeight - sh) / 2, sw, sh,
        left, 0, cellWidth, height);
      // Hairline between cells so individual frames stay readable under the trim dimming.
      if (index > 0) {
        context.fillStyle = 'rgb(0 0 0 / 35%)';
        context.fillRect(left, 0, Math.max(1, Math.round(dpr)), height);
      }
      if (++index < count) seek();
      else { renderedKey = key; release(); }
    };
    source.src = preview.currentSrc;
  }
  function schedule() {
    clearTimeout(timer);
    release();
    if (document.hidden) return;
    const cssWidth = canvas.clientWidth, cssHeight = canvas.clientHeight;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const width = Math.max(1, Math.round(cssWidth * dpr));
    const height = Math.max(1, Math.round(cssHeight * dpr));
    const key = preview.currentSrc ? [preview.currentSrc, width, height, dpr].join('|') : '';
    if (key && key === renderedKey) return;
    timer = setTimeout(draw, 120);
  }
  new ResizeObserver(schedule).observe(canvas);
  preview.addEventListener('loadedmetadata', schedule);
  preview.addEventListener('emptied', () => {
    clearTimeout(timer);
    release();
    if (!preview.getAttribute('src')) clear();
  });
  document.addEventListener('visibilitychange', schedule);
  let dprMedia = null;
  function watchDpr() {
    dprMedia = matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
    dprMedia.addEventListener('change', () => { schedule(); watchDpr(); }, {once: true});
  }
  watchDpr();
}
