// The browser's media preview: an element of the page laid over GPUI's canvas where the editor's body is, showing a
// file's bytes through a blob URL. The browser draws the image, the PDF or the player; the app only places it.
const previews = new Map();

export function create(id, mime, bytes) {
    const url = URL.createObjectURL(new Blob([bytes], { type: mime }));
    const box = document.createElement('div');
    box.style.cssText = 'position:fixed;display:none;overflow:auto;box-sizing:border-box;-webkit-overflow-scrolling:touch;';
    let media;
    if (mime.startsWith('image/')) {
        media = document.createElement('img');
        const fit = 'display:block;position:absolute;inset:0;margin:auto;max-width:100%;max-height:100%;cursor:zoom-in;';
        media.style.cssText = fit;
        // A click shows the image at its own size, scrolled in the box, and the next one fits it again.
        media.addEventListener('click', () => {
            const fitted = media.style.maxWidth === '100%';
            media.style.cssText = fitted ? 'display:block;margin:auto;cursor:zoom-out;' : fit;
        });
    } else if (mime.startsWith('video/') || mime.startsWith('audio/')) {
        media = document.createElement(mime.startsWith('video/') ? 'video' : 'audio');
        media.controls = true;
        media.style.cssText = 'display:block;position:absolute;inset:0;margin:auto;max-width:100%;max-height:100%;';
    } else {
        media = document.createElement('iframe');
        media.style.cssText = 'display:block;width:100%;height:100%;border:0;background:#fff;';
        // A phone's browser draws only the first page of a PDF in a frame: the link opens it in the browser's own viewer.
        const link = document.createElement('a');
        link.href = url;
        link.target = '_blank';
        link.rel = 'noopener';
        link.textContent = 'Open in New Tab';
        link.style.cssText = 'position:absolute;top:8px;right:24px;padding:4px 10px;border-radius:4px;background:#0078d4;color:#fff;font:12px system-ui,sans-serif;text-decoration:none;';
        // Only where there is no mouse: a desktop browser's own viewer scrolls through the pages, and the link would cover its toolbar.
        if (matchMedia('(pointer: coarse)').matches) box.appendChild(link);
    }
    media.src = url;
    box.insertBefore(media, box.firstChild);
    document.body.appendChild(box);
    previews.set(id, { box, url, at: null });
}

export function place(id, x, y, width, height) {
    const preview = previews.get(id);
    if (!preview) return;
    const style = preview.box.style;
    style.left = x + 'px';
    style.top = y + 'px';
    style.width = width + 'px';
    style.height = height + 'px';
    style.display = 'block';
    preview.at = [x, y, width, height];
    clip(preview);
}

// What GPUI draws over a preview (a menu, the quick input, a notification) is in the canvas under the page's
// element: the element is cut away there, and lets the pointer through to the canvas while anything is over it.
// A hole has a key (1 the quick input, 2 the notifications, 10 and up the levels of a menu) and stays until the
// app says its overlay is gone: GPUI reports a box when it lays it out, not each frame.
const holeAt = new Map();
let holes = [];

function clip(preview) {
    const style = preview.box.style;
    if (!preview.at || !holes.length) {
        style.clipPath = '';
        style.pointerEvents = '';
        return;
    }
    const [left, top, width, height] = preview.at;
    const inside = holes.map(([x, y, w, h]) => [Math.max(0, x - left), Math.max(0, y - top), Math.min(width, x + w - left), Math.min(height, y + h - top)]).filter(([x0, y0, x1, y1]) => x1 > x0 && y1 > y0);
    style.pointerEvents = 'none';
    if (!inside.length) {
        style.clipPath = '';
        return;
    }
    // The cells of the grid the holes' edges make that no hole covers: holes may overlap, as a submenu its menu.
    const edges = (from, to, size) => [...new Set([0, size, ...inside.flatMap(hole => [hole[from], hole[to]])])].sort((a, b) => a - b);
    const [xs, ys] = [edges(0, 2, width), edges(1, 3, height)];
    let path = '';
    for (let row = 0; row + 1 < ys.length; row++) {
        for (let column = 0; column + 1 < xs.length; column++) {
            const [x0, y0, x1, y1] = [xs[column], ys[row], xs[column + 1], ys[row + 1]];
            if (!inside.some(hole => hole[0] <= x0 && hole[1] <= y0 && hole[2] >= x1 && hole[3] >= y1)) path += `M${x0} ${y0}H${x1}V${y1}H${x0}Z`;
        }
    }
    style.clipPath = `path("${path}")`;
}

function reclip() {
    holes = [...holeAt.values()];
    previews.forEach(preview => clip(preview));
}

// The overlays that are open: the holes of the others go.
export function keep_holes(quick, toasts, menus) {
    let changed = false;
    for (const key of [...holeAt.keys()]) {
        if ((key === 1 && !quick) || (key === 2 && !toasts) || (key >= 10 && key >= 10 + menus)) changed = holeAt.delete(key) || changed;
    }
    if (changed) reclip();
}

export function hole(key, x, y, width, height) {
    const old = holeAt.get(key);
    if (old && old[0] === x && old[1] === y && old[2] === width && old[3] === height) return;
    holeAt.set(key, [x, y, width, height]);
    reclip();
}

export function hide(id) {
    const preview = previews.get(id);
    if (preview) preview.box.style.display = 'none';
}

export function remove(id) {
    const preview = previews.get(id);
    if (!preview) return;
    preview.box.remove();
    URL.revokeObjectURL(preview.url);
    previews.delete(id);
}

// Shows a PDF at a page: the browser's viewer reads the page from the address it is loaded with.
export function page(id, number) {
    const preview = previews.get(id);
    const frame = preview?.box.querySelector('iframe');
    if (!frame) return;
    const next = frame.cloneNode();
    next.src = `${preview.url}#page=${number}`;
    frame.replaceWith(next);
}
