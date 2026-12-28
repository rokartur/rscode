// The Pointer Lock API (https://w3c.github.io/pointerlock/) for the extension frames of the host page on WebKitGTK, as
// Electron gives upstream's frames (index.html's sandbox has `allow-pointer-lock`). WebKitGTK's own lock grabs the
// pointer for the view's GDK window, which an offscreen view does not have (linux/pointer_lock.rs), so here the frame
// asks the native view: it holds the pointer and hands the page its relative motion, which this script dispatches as
// `pointermove` and `mousemove` with `movementX` and `movementY` at the locked element. Runs in the top frame before
// index.html's script and puts itself at the head of each document `toContentHtml` parses, as edit_context.js does;
// the native view answers through `globalThis.__rscodePointerLock` of the top frame, which the content frame (same
// origin) reaches as `window.top`. Linux only.
(() => {
  if (!window.webkit?.messageHandlers?.rscodePointerLock) {
    return;
  }
  // The frame that asked last; the native view answers it.
  let frame = null;
  globalThis.__rscodePointerLock = {
    claim: controller => {
      frame = controller;
    },
    // Whether a frame of this origin asks for the lock now: the view grants it only then (linux/pointer_lock.rs `follow`).
    asks: () => !!frame?.asks(),
    locked: () => !!frame?.locked(),
    refused: () => frame?.refused(),
    unlocked: () => frame?.unlocked(),
    move: (dx, dy, state) => frame?.move(dx, dy, state),
  };
  const install = () => {
    const native = window.webkit?.messageHandlers?.rscodePointerLock;
    let hub;
    try {
      hub = window.top.__rscodePointerLock;
    } catch {
      return;
    }
    if (!native || !hub) {
      return;
    }
    let element = null;
    let pending = null;
    // Where the pointer was last, for the events of the locked pointer: Chromium gives them the position of the lock.
    let at = { clientX: 0, clientY: 0, screenX: 0, screenY: 0 };
    const track = event => {
      if (event.isTrusted) {
        at = { clientX: event.clientX, clientY: event.clientY, screenX: event.screenX, screenY: event.screenY };
      }
    };
    for (const type of ['mousemove', 'mousedown', 'mouseup']) {
      addEventListener(type, track, true);
    }
    // Chromium's pointerlockchange and pointerlockerror bubble, and reach `document.onpointerlockchange`.
    const fire = type => document.dispatchEvent(new Event(type, { bubbles: true }));
    const refuse = (name, message) => {
      queueMicrotask(() => fire('pointerlockerror'));
      return Promise.reject(new DOMException(message, name));
    };
    // The pointer lock element as `root` sees it: a node of a shadow tree is its host there (DocumentOrShadowRoot).
    // A press, a release and the wheel during the lock go to the locked element, as the spec has it: WebKit hit tests
    // them where the lock began, which may be another element. The page's own copy takes the original's place.
    const fields = ['detail', 'screenX', 'screenY', 'clientX', 'clientY', 'ctrlKey', 'shiftKey', 'altKey', 'metaKey', 'button', 'buttons', 'relatedTarget', 'deltaX', 'deltaY', 'deltaZ', 'deltaMode', 'pointerId', 'pointerType', 'isPrimary', 'width', 'height', 'pressure'];
    const redirect = event => {
      if (!element || !event.isTrusted || event.target === element) {
        return;
      }
      event.stopImmediatePropagation();
      // Cancelling a `pointerdown` would take its compatibility mouse events away, which are redirected themselves.
      if (!(event instanceof PointerEvent)) {
        event.preventDefault();
      }
      const init = { bubbles: event.bubbles, cancelable: event.cancelable, composed: event.composed, view: window };
      for (const field of fields) {
        if (field in event) {
          init[field] = event[field];
        }
      }
      element.dispatchEvent(new event.constructor(event.type, init));
    };
    for (const type of ['pointerdown', 'pointerup', 'mousedown', 'mouseup', 'click', 'auxclick', 'dblclick', 'contextmenu', 'wheel']) {
      addEventListener(type, redirect, { capture: true, passive: false });
    }
    // A locked element taken out of its document ends the lock (the spec's "removing steps").
    const removal = new MutationObserver(() => {
      if (element && !element.isConnected) {
        document.exitPointerLock();
      }
    });
    const retarget = root => {
      let node = element;
      while (node && node.getRootNode() !== root) {
        node = node.getRootNode().host;
      }
      return node ?? null;
    };
    const controller = {
      asks() {
        return !!pending;
      },
      // Whether the frame took the lock; one whose target left its document meanwhile refuses it.
      locked() {
        if (!pending) {
          return false;
        }
        if (!pending.target.isConnected) {
          controller.refused();
          return false;
        }
        const { target, resolve } = pending;
        pending = null;
        element = target;
        removal.observe(document, { childList: true, subtree: true });
        fire('pointerlockchange');
        resolve();
        return true;
      },
      refused() {
        if (!pending) {
          return;
        }
        const { reject } = pending;
        pending = null;
        fire('pointerlockerror');
        reject(new DOMException('Pointer lock is unavailable.', 'NotSupportedError'));
      },
      unlocked() {
        if (pending) {
          controller.refused();
        } else if (element) {
          element = null;
          removal.disconnect();
          fire('pointerlockchange');
        }
      },
      // `state` is X's for the pointer (Shift 1, Control 4, Alt 8, Super 64, buttons 1 to 3 from 256).
      move(dx, dy, state) {
        if (!element) {
          return;
        }
        if (!element.isConnected) {
          document.exitPointerLock();
          return;
        }
        const buttons = (state & 256 ? 1 : 0) | (state & 1024 ? 2 : 0) | (state & 512 ? 4 : 0);
        const init = { bubbles: true, cancelable: true, composed: true, view: window, ...at, movementX: dx, movementY: dy, buttons, shiftKey: !!(state & 1), ctrlKey: !!(state & 4), altKey: !!(state & 8), metaKey: !!(state & 64) };
        element.dispatchEvent(new PointerEvent('pointermove', { ...init, cancelable: false, pointerId: 1, pointerType: 'mouse', isPrimary: true }));
        // A `pointermove` listener may have ended the lock or moved it.
        element?.dispatchEvent(new MouseEvent('mousemove', init));
      },
    };
    // PointerLockController.cpp `requestPointerLock`: the same checks, in its order.
    Element.prototype.requestPointerLock = function () {
      if (!this.isConnected) {
        return refuse('WrongDocumentError', 'Pointer lock target must be in an active document.');
      }
      if (!element && navigator.userActivation && !navigator.userActivation.isActive) {
        return refuse('NotAllowedError', 'Pointer lock requires a user gesture.');
      }
      const owner = window.frameElement;
      if (owner?.hasAttribute('sandbox') && !owner.sandbox.contains('allow-pointer-lock')) {
        return refuse('SecurityError', "Blocked pointer lock on an element because the element's frame is sandboxed and the 'allow-pointer-lock' permission is not set.");
      }
      if (element) {
        element = this;
        fire('pointerlockchange');
        return Promise.resolve();
      }
      if (pending) {
        pending.target = this;
        return pending.promise;
      }
      let resolve;
      let reject;
      const promise = new Promise((resolved, rejected) => {
        resolve = resolved;
        reject = rejected;
      });
      pending = { target: this, resolve, reject, promise };
      hub.claim(controller);
      native.postMessage('lock');
      return promise;
    };
    Document.prototype.exitPointerLock = function () {
      if (this !== document || !element) {
        return;
      }
      element = null;
      removal.disconnect();
      native.postMessage('unlock');
      fire('pointerlockchange');
    };
    for (const type of [Document, ShadowRoot]) {
      Object.defineProperty(type.prototype, 'pointerLockElement', {
        configurable: true,
        enumerable: true,
        get() {
          return this === document || this.ownerDocument === document ? retarget(this) : null;
        },
      });
    }
    // index.html replaces the frame for new content: a lock of the old one ends with it.
    addEventListener('pagehide', () => {
      if (element || pending) {
        element = pending = null;
        removal.disconnect();
        native.postMessage('unlock');
      }
    });
  };
  const parseFromString = DOMParser.prototype.parseFromString;
  DOMParser.prototype.parseFromString = function (text, type) {
    const parsed = parseFromString.call(this, text, type);
    if (type === 'text/html') {
      const script = parsed.createElement('script');
      script.textContent = `(${install})();`;
      parsed.head.prepend(script);
    }
    return parsed;
  };
})();
