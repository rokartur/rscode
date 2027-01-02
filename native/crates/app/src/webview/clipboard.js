// Bridges `navigator.clipboard` text writes (`writeText` and `text/plain`-only `write`) inside extension frames
// (`active-frame`) to the workbench's native clipboard through a dedicated top-frame handler on backends with trusted
// top-frame provenance (macOS WKWebView and Windows WebView2; rscode#2014). Linux WebKitGTK does not load this script
// and keeps the engine's existing clipboard behavior.
// Clipboard reads (`readText`, `read`), native Paste / Cmd+V, and rich/image `write()` (such as `copyOutputImage`'s
// `image/png`) remain on the engine's existing path.
// Runs in the top frame before index.html's script and injects the frame-side shim at the head of each document
// `toContentHtml` parses, as edit_context.js and highlight_style.js do.
// Upstream's `_vscodeApiScript` overwrites `window.parent = window` inside the extension frame, so the top frame
// establishes a dedicated `MessageChannel` with `active-frame` on promotion/load rather than relying on `window.parent`.
(() => {
  const sendClipboard = typeof rscodeClipboardSend === 'function'
    ? rscodeClipboardSend
    : (() => {
        const handler = window.webkit?.messageHandlers?.['rscode-clipboard'];
        return handler && typeof handler.postMessage === 'function' ? handler.postMessage.bind(handler) : null;
      })();
  if (!sendClipboard) {
    return;
  }

  // Capture pristine DOM/WebIDL primitives before index.html or any extension frame executes, so a same-origin
  // extension frame cannot forge user activation or hijack top-frame lookup/serialization calls.
  const bindCall = fn => (typeof fn === 'function' ? Function.prototype.call.bind(fn) : null);
  const stringify = JSON.stringify;
  const getElementById = typeof Document !== 'undefined' ? bindCall(Document.prototype?.getElementById) : null;
  const getContentWindow = typeof HTMLIFrameElement !== 'undefined'
    ? bindCall(Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, 'contentWindow')?.get)
    : null;
  const getUserActivation = typeof Navigator !== 'undefined'
    ? bindCall(Object.getOwnPropertyDescriptor(Navigator.prototype, 'userActivation')?.get)
    : null;
  const getIsActive = typeof UserActivation !== 'undefined'
    ? bindCall(Object.getOwnPropertyDescriptor(UserActivation.prototype, 'isActive')?.get)
    : null;
  const postPortMessage = typeof MessagePort !== 'undefined' ? bindCall(MessagePort.prototype?.postMessage) : null;
  const closePort = typeof MessagePort !== 'undefined' ? bindCall(MessagePort.prototype?.close) : null;

  const lookupElement = id => (getElementById ? getElementById(document, id) : document.getElementById(id));
  const frameWindow = frame => {
    if (!frame) {
      return null;
    }
    try {
      return getContentWindow ? getContentWindow(frame) : frame.contentWindow;
    } catch {
      return frame.contentWindow ?? null;
    }
  };
  const hasTopActivation = () => {
    try {
      const ua = getUserActivation ? getUserActivation(window.navigator) : window.navigator?.userActivation;
      if (!ua) {
        return false;
      }
      return Boolean(getIsActive ? getIsActive(ua) : ua.isActive);
    } catch {
      return false;
    }
  };
  const sendOnPort = (port, data) => {
    if (postPortMessage) {
      postPortMessage(port, data);
    } else {
      port.postMessage(data);
    }
  };
  const closeExistingPort = port => {
    try {
      if (closePort) {
        closePort(port);
      } else {
        port.close();
      }
    } catch {
      // Ignore close errors on an already-detached port.
    }
  };

  const token = globalThis.crypto?.randomUUID ? globalThis.crypto.randomUUID() : `${Math.random().toString(36).slice(2)}${Date.now()}`;
  const expectedOrigin = window.location.origin && window.location.origin !== 'null' ? window.location.origin : '*';
  const requestTimeoutMs = typeof globalThis.__rscodeClipboardTimeoutMs === 'number' && globalThis.__rscodeClipboardTimeoutMs > 0
    ? globalThis.__rscodeClipboardTimeoutMs
    : 2000;
  const pending = new Map();
  let nextHostId = 1;
  let boundFrame = null;
  let activePort = null;
  let contentGeneration = null;
  let clipboardGeneration = null;

  const clearEntry = hostId => {
    const entry = pending.get(hostId);
    if (!entry) {
      return null;
    }
    pending.delete(hostId);
    if (entry.timer !== null && typeof clearTimeout === 'function') {
      clearTimeout(entry.timer);
    }
    return entry;
  };

  const rejectPending = (reason, onlyPort = null) => {
    for (const [hostId, entry] of Array.from(pending.entries())) {
      if (onlyPort && entry.port !== onlyPort) {
        continue;
      }
      clearEntry(hostId);
      try {
        sendOnPort(entry.port, {
          __rscodeClipboardReply: token,
          id: entry.clientId,
          ok: false,
          value: reason,
        });
      } catch {
        // Ignore post errors if the old port is already detached.
      }
    }
  };

  // Track the workbench's documentGeneration across content replacements on the same retained host page,
  // and clipboardGeneration across hide/show and window-move transitions of the same retained document.
  const hostBridge = globalThis.__vscodeWebviewHost;
  if (hostBridge && typeof hostBridge.post === 'function') {
    const originalPost = hostBridge.post;
    hostBridge.post = (channel, args) => {
      if (channel === 'content' && args && typeof args.documentGeneration === 'string' && /^[1-9]\d*$/.test(args.documentGeneration)) {
        contentGeneration = args.documentGeneration;
        clipboardGeneration = args.documentGeneration;
        rejectPending('Clipboard document replaced');
      }
      return originalPost.call(hostBridge, channel, args);
    };
  }

  globalThis.__vscodeSetClipboardGeneration = value => {
    if (typeof value === 'string' && /^[1-9]\d*$/.test(value)) {
      clipboardGeneration = value;
      rejectPending('Clipboard view state changed');
      if (activePort) {
        try {
          sendOnPort(activePort, { __rscodeClipboardGen: token, clipboardGeneration: value });
        } catch {
          // Ignore post errors on a detached port.
        }
      }
    }
  };

  globalThis.__vscodeClipboardReply = (id, ok, value) => {
    const entry = clearEntry(id);
    if (!entry) {
      return;
    }
    try {
      sendOnPort(entry.port, { __rscodeClipboardReply: token, id: entry.clientId, ok, value });
    } catch {
      // The frame or port was closed before the reply arrived.
    }
  };

  const connectFrame = frame => {
    const targetWindow = frameWindow(frame);
    if (!targetWindow) {
      return;
    }
    if (activePort) {
      const oldPort = activePort;
      activePort = null;
      rejectPending('Clipboard channel reconnected', oldPort);
      closeExistingPort(oldPort);
    }
    const channel = new MessageChannel();
    const hostPort = channel.port1;
    activePort = hostPort;
    hostPort.onmessage = event => {
      const message = event.data;
      if (!message || message.__rscodeClipboard !== token) {
        return;
      }
      const replyError = reason => {
        try {
          sendOnPort(hostPort, {
            __rscodeClipboardReply: token,
            id: message.id,
            ok: false,
            value: reason,
          });
        } catch {
          // Ignore post errors on a detached port.
        }
      };
      // Reject messages from a stale or replaced document, an outdated presentation generation,
      // or while a pending replacement is loading.
      if (!contentGeneration || !clipboardGeneration
          || message.documentGeneration !== contentGeneration
          || message.clipboardGeneration !== clipboardGeneration
          || boundFrame !== lookupElement('active-frame') || lookupElement('pending-frame')) {
        replyError('Clipboard document is no longer active');
        return;
      }
      // Enforce user activation outside the extension-controlled frame: even if a script in `active-frame` posts
      // directly to the transferred MessagePort, reject unless the top-level browsing context has transient user
      // activation (propagated from child iframes on trusted user input).
      if (!hasTopActivation()) {
        replyError('Clipboard access requires user activation');
        return;
      }
      if (message.op !== 'writeText') {
        replyError('Unsupported clipboard operation');
        return;
      }
      if (typeof message.text !== 'string') {
        replyError('Clipboard writeText requires a string payload');
        return;
      }
      const hostId = nextHostId++;
      // Bounded fallback: if native transport or workbench drops the request (e.g., focus, window activation,
      // visibility, or owning window changed before dispatch), settle the frame promise so callers never hang.
      const timer = typeof setTimeout === 'function'
        ? setTimeout(() => {
            const timedOut = clearEntry(hostId);
            if (!timedOut) {
              return;
            }
            try {
              sendOnPort(timedOut.port, {
                __rscodeClipboardReply: token,
                id: timedOut.clientId,
                ok: false,
                value: 'Clipboard request was not authorized',
              });
            } catch {
              // Ignore post errors on a detached port.
            }
          }, requestTimeoutMs)
        : null;
      pending.set(hostId, { port: hostPort, clientId: message.id, timer });
      const payload = {
        id: hostId,
        op: 'writeText',
        text: message.text,
        userActive: true,
        documentGeneration: contentGeneration,
        clipboardGeneration: message.clipboardGeneration,
      };
      sendClipboard(stringify(payload));
    };
    try {
      targetWindow.postMessage({ __rscodeClipboardInit: token, clipboardGeneration }, expectedOrigin, [channel.port2]);
    } catch {
      if (activePort === hostPort) {
        activePort = null;
      }
      closeExistingPort(hostPort);
    }
  };

  const onFrameLoad = event => {
    if (event.target === boundFrame) {
      connectFrame(boundFrame);
    }
  };

  const bindActiveFrame = () => {
    const frame = lookupElement('active-frame');
    if (frame === boundFrame) {
      return;
    }
    if (boundFrame) {
      boundFrame.removeEventListener('load', onFrameLoad);
      if (activePort) {
        const oldPort = activePort;
        activePort = null;
        rejectPending('Clipboard frame replaced', oldPort);
        closeExistingPort(oldPort);
      }
    }
    boundFrame = frame;
    if (boundFrame) {
      boundFrame.addEventListener('load', onFrameLoad);
      connectFrame(boundFrame);
    }
  };

  const watchActiveFrame = () => {
    bindActiveFrame();
    if (typeof MutationObserver === 'function') {
      // pre/index.html appends each iframe as `pending-frame` and later renames its `id` to `active-frame`,
      // so observing `id` attribute mutations is required alongside child list changes for both initial
      // promotion and subsequent replacements.
      new MutationObserver(bindActiveFrame).observe(document.documentElement || document, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ['id'],
      });
    }
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', watchActiveFrame, { once: true });
  } else {
    watchActiveFrame();
  }

  const install = (bridgeToken, parentOrigin, docGeneration, initialClipGeneration) => {
    if (globalThis.__rscodeClipboardInstalled) {
      return;
    }
    globalThis.__rscodeClipboardInstalled = true;
    const existing = navigator.clipboard;
    const origWrite = existing && typeof existing.write === 'function' ? existing.write.bind(existing) : null;
    const hasUserActivation = () => Boolean(navigator.userActivation?.isActive);
    const inFlight = new Map();
    const queued = [];
    let hostPort = null;
    let nextId = 1;
    let clipGeneration = initialClipGeneration;

    const invalidateStaleRequests = reason => {
      for (let i = queued.length - 1; i >= 0; i--) {
        if (queued[i].clipboardGeneration !== clipGeneration) {
          const stale = queued.splice(i, 1)[0];
          const entry = inFlight.get(stale.id);
          if (entry) {
            inFlight.delete(stale.id);
            entry.reject(new DOMException(reason, 'AbortError'));
          }
        }
      }
      for (const [id, entry] of inFlight) {
        if (entry.clipboardGeneration !== clipGeneration) {
          inFlight.delete(id);
          entry.reject(new DOMException(reason, 'AbortError'));
        }
      }
    };

    const onPortMessage = event => {
      const message = event.data;
      if (!message) {
        return;
      }
      if (message.__rscodeClipboardGen === bridgeToken && typeof message.clipboardGeneration === 'string') {
        clipGeneration = message.clipboardGeneration;
        invalidateStaleRequests('Clipboard view state changed');
        return;
      }
      if (message.__rscodeClipboardReply !== bridgeToken) {
        return;
      }
      const entry = inFlight.get(message.id);
      if (!entry) {
        return;
      }
      inFlight.delete(message.id);
      if (message.ok) {
        entry.resolve(message.value);
      } else {
        entry.reject(new DOMException(typeof message.value === 'string' ? message.value : 'Clipboard operation failed', 'NotAllowedError'));
      }
    };

    window.addEventListener('message', event => {
      if (parentOrigin !== '*' && event.origin !== parentOrigin) {
        return;
      }
      const message = event.data;
      if (!message || message.__rscodeClipboardInit !== bridgeToken || !event.ports?.[0]) {
        return;
      }
      if (typeof message.clipboardGeneration === 'string') {
        clipGeneration = message.clipboardGeneration;
      }
      if (hostPort) {
        try {
          hostPort.close();
        } catch {
          // Ignore close errors on a previous port.
        }
        // Any request already sent on the replaced port can no longer receive a reply; reject so callers never hang.
        for (const [id, entry] of inFlight) {
          if (entry.sent) {
            inFlight.delete(id);
            entry.reject(new DOMException('Clipboard channel reconnected', 'AbortError'));
          }
        }
      }
      invalidateStaleRequests('Clipboard view state changed');
      hostPort = event.ports[0];
      hostPort.onmessage = onPortMessage;
      while (queued.length) {
        const next = queued.shift();
        const entry = inFlight.get(next.id);
        if (entry) {
          entry.sent = true;
        }
        hostPort.postMessage(next);
      }
    });

    const request = (op, payload) =>
      new Promise((resolve, reject) => {
        const id = nextId++;
        const capturedClipGen = clipGeneration;
        const message = {
          __rscodeClipboard: bridgeToken,
          id,
          op,
          documentGeneration: docGeneration,
          clipboardGeneration: capturedClipGen,
          ...payload,
        };
        const entry = { resolve, reject, sent: false, clipboardGeneration: capturedClipGen };
        inFlight.set(id, entry);
        if (hostPort) {
          try {
            hostPort.postMessage(message);
            entry.sent = true;
          } catch {
            hostPort = null;
            queued.push(message);
          }
        } else {
          queued.push(message);
        }
      });

    // Patch only text write methods; keep `readText` and `read` on the engine's existing path.
    const methods = {
      writeText(text) {
        if (!hasUserActivation()) {
          return Promise.reject(new DOMException('Clipboard write requires user activation', 'NotAllowedError'));
        }
        return request('writeText', { text: String(text ?? '') }).then(() => undefined);
      },
      async write(items) {
        if (!hasUserActivation()) {
          throw new DOMException('Clipboard write requires user activation', 'NotAllowedError');
        }
        const list = Array.from(items ?? []);
        let text;
        let hasOtherTypes = false;
        for (const item of list) {
          if (!item || !Array.isArray(item.types)) {
            continue;
          }
          for (const type of item.types) {
            if (type === 'text/plain') {
              if (text === undefined) {
                const blob = await item.getType('text/plain');
                text = await blob.text();
              }
            } else {
              hasOtherTypes = true;
            }
          }
        }
        if (text !== undefined && !hasOtherTypes) {
          await request('writeText', { text });
          return;
        }
        if (origWrite) {
          return origWrite(list);
        }
        throw new DOMException('Only text/plain clipboard writes are supported in this webview', 'NotSupportedError');
      },
    };

    let patched = false;
    if (existing) {
      try {
        for (const [name, fn] of Object.entries(methods)) {
          Object.defineProperty(existing, name, { value: fn, configurable: true, writable: true });
        }
        patched = true;
      } catch {
        patched = false;
      }
    }
    if (!patched) {
      try {
        Object.defineProperty(navigator, 'clipboard', { value: methods, configurable: true });
      } catch {
        // Leave navigator.clipboard untouched if the engine marks it non-configurable.
      }
    }
  };

  const parseFromString = DOMParser.prototype.parseFromString;
  DOMParser.prototype.parseFromString = function (text, type) {
    const parsed = parseFromString.call(this, text, type);
    if (type === 'text/html') {
      const script = parsed.createElement('script');
      script.textContent = `(${install})(${stringify(token)}, ${stringify(expectedOrigin)}, ${stringify(contentGeneration)}, ${stringify(clipboardGeneration)});`;
      parsed.head.prepend(script);
    }
    return parsed;
  };
})();
