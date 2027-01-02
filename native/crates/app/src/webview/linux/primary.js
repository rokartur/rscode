// The page cannot call the handler or supply an event in this isolated world. The host writes the
// extension document with document.open(), which drops the previous window's event listeners.
(() => {
  const handler = window.webkit.messageHandlers.rscodePrimary;
  let pending;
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

  function publish(doc) {
    const el = focused(doc);
    if (el?.type === 'password') return;
    const text = typeof el?.selectionStart === 'number'
      ? el.value.slice(el.selectionStart, el.selectionEnd)
      : (el?.getRootNode().getSelection?.() ?? doc.getSelection())?.toString();
    if (text) handler.postMessage('s' + text);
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
    const cancel = e => { if (e.isTrusted && pending?.doc === doc) pending = undefined; };
    w.addEventListener('blur', cancel, capture);
    w.addEventListener('mousedown', cancel, capture);
    w.addEventListener('keydown', cancel, capture);
    w.addEventListener('keyup', e => {
      if (e.isTrusted && (e.shiftKey || (e.ctrlKey && e.code === 'KeyA'))) publish(doc);
    }, capture);
    w.addEventListener('auxclick', e => {
      if (e.isTrusted && e.button === 1 && pending?.doc === doc) pending.click = e;
    }, capture);
    w.addEventListener('mouseup', e => {
      if (!e.isTrusted) return;
      if (e.button === 0) return publish(doc);
      if (e.button !== 1) return;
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
        handler.postMessage('p' + id);
      }, 0);
    }, capture);
    // WebKit's default middle paste would insert GTK's empty or stale PRIMARY as well.
    w.addEventListener('paste', e => {
      if (e.isTrusted && pending?.doc === doc && e.composedPath().includes(pending.target)) {
        // Suppress only the default action of this release. A later bridged
        // Ctrl+V arrives without a DOM keydown and supersedes the pending reply.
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
