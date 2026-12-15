// The software keyboard's Backspace at the start of the text the page mirrors for it, and Delete at its end, edit
// nothing in the hidden text area, so the browser reports no edit: the key is handed to the app instead. A key the app
// already took (a hardware keyboard's) is left alone: `on_key('')` marks the start of each key, before the app's own
// listener on the text area sees it.
//
// The hidden text area is 1px wide and under the canvas. The software keyboard moves its caret (the space bar's
// trackpad on iOS) by asking the page which position is at a point: the point where the caret shows, moved as the
// finger moves. The page answers with a hit test, which found the canvas, so the caret went to the text's start as
// the gesture began. On a touch device the text area is therefore over the page, unseen, and laid out like the
// editor: unwrapped lines in a fixed-pitch font, covering the page, with the caret a third down it. Its touches go
// on to the canvas. It is placed anew after a key, an edit or a touch of the page; as the caret alone moves (the
// gesture) it only follows the caret back from the page's edges, since a caret off the page has no point to ask for.
//
// Following the caret moves the text under the gesture's point, so the caret runs on from there: across a line that
// is rare only when the line fits the page. The letters are therefore set closer than they are wide, about 70 to a
// phone's width, and a line that fits starts at the page's edge.
const LINE_HEIGHT = 22;
const LETTER_SPACING = -4;
let char_width;

function lay_out() {
    if (!matchMedia('(pointer: coarse)').matches) {
        return;
    }
    const canvas = document.querySelector('canvas');
    for (const area of document.querySelectorAll('body > textarea')) {
        Object.assign(area.style, {
            whiteSpace: 'pre', overflow: 'hidden', font: `16px/${LINE_HEIGHT}px ui-monospace, Menlo, monospace`, padding: '0', border: '0', margin: '0',
            resize: 'none', caretColor: 'transparent', letterSpacing: `${LETTER_SPACING}px`, zIndex: '5', touchAction: 'none', userSelect: 'none', webkitUserSelect: 'none', webkitTouchCallout: 'none',
        });
        for (const type of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel']) {
            area.addEventListener(type, event => {
                event.preventDefault();
                canvas.dispatchEvent(new PointerEvent(type, event));
            });
        }
        area.addEventListener('wheel', event => {
            event.preventDefault();
            canvas.dispatchEvent(new WheelEvent('wheel', event));
        }, { passive: false });
        // The page's own handling of a touch of the text area (placing its caret, selecting a word) is not wanted.
        for (const type of ['touchstart', 'touchmove', 'touchend']) {
            area.addEventListener(type, event => event.cancelable && event.preventDefault(), { passive: false });
        }
        let pending = 0;
        const later = () => {
            clearTimeout(pending);
            // After the app has written the caret its own handling of the event leaves.
            pending = setTimeout(() => place(area, true), 80);
        };
        for (const event of ['keydown', 'input', 'focus']) {
            area.addEventListener(event, later);
        }
        for (const event of ['pointerup', 'touchend', 'resize']) {
            window.addEventListener(event, later);
        }
        document.addEventListener('selectionchange', () => document.activeElement === area && place(area, false));
        place(area, true);
        if (location.search.includes('imedebug')) {
            debug(area);
        }
    }
}

// Sizes the text area to cover the page and moves it for its caret: `anew` puts the caret's line a third down the
// page, and its column at the middle when the line up to it is wider than the page; otherwise it moves by as little as keeps the caret two lines and four columns
// inside the part of the page above the keyboard.
function place(area, anew) {
    const caret = area.selectionDirection === 'backward' ? area.selectionStart : area.selectionEnd;
    const lines = area.value.split('\n');
    let [line, column] = [0, caret];
    while (line + 1 < lines.length && column > lines[line].length) {
        column -= lines[line].length + 1;
        line += 1;
    }
    char_width ??= (() => {
        const context = document.createElement('canvas').getContext('2d');
        context.font = getComputedStyle(area).font;
        return (context.measureText('0').width || 9.6) + LETTER_SPACING;
    })();
    const [width, height] = [visualViewport?.width ?? innerWidth, visualViewport?.height ?? innerHeight];
    const [y, x] = [line * LINE_HEIGHT, column * char_width];
    let [top, left] = [parseFloat(area.style.top) || 0, parseFloat(area.style.left) || 0];
    if (anew) {
        [top, left] = [height / 3 - y, x < width - 6 * char_width ? 0 : width / 2 - x];
    } else {
        top = Math.min(Math.max(top, 2 * LINE_HEIGHT - y), height - 3 * LINE_HEIGHT - y);
        left = Math.min(Math.max(left, 4 * char_width - x), width - 4 * char_width - x);
    }
    // Never past the page's own corner, and covering the page from wherever it starts: a point of the page is a
    // point of the text area.
    [top, left] = [Math.min(0, Math.round(top)), Math.min(0, Math.round(left))];
    const longest = lines.reduce((longest, text) => Math.max(longest, text.length), 0);
    Object.assign(area.style, {
        width: `${Math.max(innerWidth - left, Math.ceil((longest + 2) * char_width))}px`,
        height: `${Math.max(innerHeight - top, lines.length * LINE_HEIGHT)}px`,
        top: `${top}px`,
        left: `${left}px`,
    });
    area.scrollTop = 0;
    area.scrollLeft = 0;
}

// `?imedebug` in the address: the text area's last caret moves on the page, to read off a phone.
function debug(area) {
    const log = document.createElement('pre');
    Object.assign(log.style, { position: 'fixed', right: '0', top: '40px', margin: '0', padding: '2px 4px', font: '10px/12px monospace', color: '#0f0', background: '#000c', pointerEvents: 'none', zIndex: '9' });
    document.body.append(log);
    const rows = [];
    const note = what => {
        const line = area.value.slice(0, area.selectionStart).split('\n').length;
        rows.push(`${what} ${area.selectionStart}-${area.selectionEnd}/${area.value.length} l${line} top${area.style.top} st${area.scrollTop}`);
        log.textContent = rows.slice(-12).join('\n');
    };
    document.addEventListener('selectionchange', () => note('sel'));
    for (const event of ['input', 'keydown', 'focus', 'blur']) {
        area.addEventListener(event, () => note(event));
    }
}

export function watch(on_key) {
    lay_out();
    window.addEventListener('keydown', () => on_key(''), true);
    window.addEventListener('keydown', event => {
        const target = event.target;
        if (!(target instanceof HTMLTextAreaElement) || event.defaultPrevented || event.isComposing || event.ctrlKey || event.metaKey || event.altKey) {
            return;
        }
        const caret = target.selectionStart === target.selectionEnd ? target.selectionStart : -1;
        if (event.key === 'Backspace' && caret === 0) {
            on_key('backspace');
        } else if (event.key === 'Delete' && caret === target.value.length) {
            on_key('delete');
        }
    });
}
