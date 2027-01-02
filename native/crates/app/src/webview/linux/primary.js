// The page cannot call the handler or supply an event in this isolated world. The host writes the
// extension document with document.open(), which drops the previous window's event listeners.
(() => {
  const handler = window.webkit.messageHandlers.rscodePrimary;
  let pending;
  window.rscodeCancelPrimary = () => { pending = undefined; };
  window.rscodeDeliverPrimary = (id, text) => {
    if (pending?.id !== id) return;
    const { target, doc } = pending;
    pending = undefined;
    if (!text || !acceptsText(target) || !target.isConnected || target.ownerDocument !== doc || focused(doc) !== target || !doc.hasFocus()) return;
    const w = doc.defaultView;
    const data = new w.DataTransfer();
    data.setData('text/plain', text);
    const paste = new w.ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true, composed: true });
    if (target.dispatchEvent(paste) && focused(doc) === target && doc.hasFocus()) {
      doc.execCommand('insertText', false, text);
    }
  };

  function focused(doc) {
    let el = doc.activeElement;
    while (el?.shadowRoot?.activeElement) el = el.shadowRoot.activeElement;
    return el;
  }

  function acceptsText(el) {
    if (el.isContentEditable) return true;
    if (el.readOnly || el.disabled) return false;
    // Email and number accept text but have no programmatic selection range.
    return typeof el.selectionStart === 'number' ||
      (el.tagName === 'INPUT' && (el.type === 'email' || el.type === 'number'));
  }

  function selection(doc, el) {
    return el?.getRootNode().getSelection?.() ?? doc.getSelection();
  }

  // Compare endpoints without serializing the text. WebKit can queue
  // selectionchange until after mouseup for a quick click or double-click.
  function endpoints(doc) {
    const el = focused(doc);
    if (typeof el?.selectionStart === 'number') return [el, el.selectionStart, el.selectionEnd];
    const range = selection(doc, el);
    return [range?.anchorNode, range?.anchorOffset, range?.focusNode, range?.focusOffset];
  }

  function publish(doc) {
    const el = focused(doc);
    if (el?.type === 'password') return;
    const text = typeof el?.selectionStart === 'number'
      ? el.value.slice(el.selectionStart, el.selectionEnd)
      : selection(doc, el)?.toString();
    if (text) handler.postMessage('s' + text);
    return text;
  }

  function watch(doc) {
    const w = doc.defaultView;
    // The host and the content frame can each load more than once.
    if (!w) return;
    w.rscodePrimaryListeners?.abort();
    w.rscodePrimaryListeners = new w.AbortController();
    const capture = { capture: true, signal: w.rscodePrimaryListeners.signal };
    doc.addEventListener('load', event => {
      const frame = event.target;
      if (frame.tagName === 'IFRAME' && frame.contentDocument) watch(frame.contentDocument);
    }, capture);
    for (const frame of doc.querySelectorAll('iframe')) {
      if (frame.contentDocument) watch(frame.contentDocument);
    }
    let press, changed, timer;
    function cancelPublish() {
      if (timer !== undefined) w.clearTimeout(timer);
      timer = undefined;
    }
    capture.signal.addEventListener('abort', cancelPublish, { once: true });
    const cancel = e => {
      if (!e.isTrusted) return;
      if (pending?.doc === doc) pending = undefined;
      cancelPublish();
    };
    w.addEventListener('blur', e => {
      // Focus moving between fields during a press also emits blur.
      if (e.target !== w && pending?.doc === doc && pending.pressedText) return;
      cancel(e);
      if (e.isTrusted && e.target === w) press = undefined;
    }, capture);
    w.addEventListener('mousedown', e => {
      if (!e.isTrusted) return;
      const text = e.button === 1 && timer !== undefined && doc.hasFocus() && publish(doc);
      cancel(e);
      // The compositor may still offer the previous selection when this button is released.
      if (text) pending = { doc, pressedText: text };
      press = undefined;
      if (e.button === 0) {
        press = endpoints(doc);
        changed = false;
      }
    }, capture);
    // A real drag can reselect exactly the same range.
    const mark = e => { if (press && e.isTrusted) changed = true; };
    w.addEventListener('selectionchange', mark, capture);
    w.addEventListener('select', mark, capture);
    const extendsSelection = e => e.shiftKey && /^(Arrow(Up|Down|Left|Right)|Home|End|PageUp|PageDown)$/.test(e.key);
    const selectsAll = e => e.ctrlKey && e.code === 'KeyA';
    w.addEventListener('keydown', e => {
      // Capture the selection before a copy or caret move can supersede it.
      // Another selection key replaces the timer on keyup.
      if (e.isTrusted && timer !== undefined && !extendsSelection(e) && !selectsAll(e) && doc.hasFocus()) publish(doc);
      cancel(e);
    }, capture);
    w.addEventListener('keyup', e => {
      if (!e.isTrusted) return;
      if (selectsAll(e)) {
        cancelPublish();
        publish(doc);
      } else if (extendsSelection(e)) {
        // Offscreen::send_key sends pairs, so a lone Shift release may never arrive.
        cancelPublish();
        timer = w.setTimeout(() => {
          timer = undefined;
          if (doc.hasFocus()) publish(doc);
        }, 100);
      }
    }, capture);
    w.addEventListener('auxclick', e => {
      if (e.isTrusted && e.button === 1 && pending?.doc === doc) pending.click = e;
    }, capture);
    w.addEventListener('mouseup', e => {
      if (!e.isTrusted) return;
      if (e.button === 0) {
        const before = press;
        press = undefined;
        if (before && (changed || endpoints(doc).some((value, i) => value !== before[i]))) publish(doc);
        return;
      }
      if (e.button !== 1) return;
      const text = pending?.doc === doc && pending.pressedText;
      if (text) pending = undefined;
      const target = focused(doc);
      const path = e.composedPath();
      if (!target || !path.includes(target) || path.some(el => el.tagName === 'A' && el.href)) return;
      if (!acceptsText(target)) return;
      const id = crypto.getRandomValues(new Uint32Array(4)).join('-');
      const request = pending = { id, target, doc, suppressNativePaste: true };
      // Let WebKit place the caret and the page handle the release first.
      w.setTimeout(() => {
        if (pending !== request) return;
        if (e.defaultPrevented || request.click?.defaultPrevented) { pending = undefined; return; }
        request.suppressNativePaste = false;
        if (!text) {
          handler.postMessage('p' + id);
          return;
        }
        // gpui::MAX_CLIPBOARD_SELECTION_BYTES. Each UTF-16 unit takes at most three UTF-8 bytes.
        const limit = 4 * 1024 * 1024;
        const fits = text.length * 3 <= limit || (text.length <= limit && new Blob([text]).size <= limit);
        window.rscodeDeliverPrimary(id, fits ? text : null);
      }, 0);
    }, capture);
    // WebKit's default middle paste would insert GTK's empty or stale PRIMARY as well.
    w.addEventListener('paste', e => {
      if (e.isTrusted && pending?.doc === doc && e.composedPath().includes(pending.target)) {
        // Suppress only this release's default action. Any later trusted paste wins.
        if (!pending.suppressNativePaste) {
          pending = undefined;
          return;
        }
        pending.suppressNativePaste = false;
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    }, capture);
  }
  watch(document);
})();
