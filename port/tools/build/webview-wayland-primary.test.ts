import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { runInNewContext } from 'node:vm';

const script = readFileSync(join(import.meta.dir, '../../../native/crates/app/src/webview/linux/primary.js'), 'utf8');

function page() {
	const requests: string[] = [], events: string[] = [], inserted: string[] = [];
	const timers: (() => void)[] = [];
	const listeners = new Map<string, (e: any) => void>();
	let consume = false;
	const field = {
		type: 'text', value: 'select me', selectionStart: 2, selectionEnd: 6, isConnected: true, readOnly: false,
		isContentEditable: false, ownerDocument: undefined as unknown,
		dispatchEvent(e: any) {
			events.push(e.clipboardData.text);
			return !consume;
		},
	};
	const w = {
		AbortController,
		addEventListener(name: string, callback: (e: any) => void) { listeners.set(name, callback); },
		setTimeout(fn: () => void) { timers.push(fn); },
		DataTransfer: class {
			text = '';
			setData(type: string, value: string) { expect(type).toBe('text/plain'); this.text = value; }
		},
		ClipboardEvent: class {
			constructor(type: string, init: object) { expect(type).toBe('paste'); Object.assign(this, init); }
		},
		webkit: { messageHandlers: { rscodePrimary: { postMessage: (s: string) => requests.push(s) } } },
		rscodeDeliverPrimary: (_id: string, _text: string | null) => {},
		rscodeCancelPrimary: () => {},
	};
	const doc = {
		addEventListener() {}, querySelectorAll: () => [], defaultView: w, activeElement: field, hasFocus: () => true,
		execCommand(name: string, _: boolean, text: string) { expect(name).toBe('insertText'); inserted.push(text); },
	};
	field.ownerDocument = doc;
	runInNewContext(script, { window: w, document: doc, crypto });
	function fire(event: string, props: object = {}) {
		const e = {
			button: 1, isTrusted: true, defaultPrevented: false, stopped: false, composedPath: () => [field],
			preventDefault() { this.defaultPrevented = true; }, stopImmediatePropagation() { this.stopped = true; },
			...props,
		};
		listeners.get(event)?.(e);
		return e;
	}
	function flush() { while (timers.length) timers.shift()!(); }
	function reply(text: string | null) {
		expect(requests.length).toBe(1);
		expect(requests[0]).toStartWith('p');
		w.rscodeDeliverPrimary(requests[0].slice(1), text);
	}
	return { field, doc, requests, events, inserted, fire, flush, reply, hostPaste: () => w.rscodeCancelPrimary(), consume: () => { consume = true; } };
}

test('a middle release replaces WebKit’s native paste exactly once', () => {
	const p = page();
	p.fire('mouseup');
	const paste = p.fire('paste');
	expect(paste.defaultPrevented && paste.stopped).toBe(true);
	p.flush();
	p.reply('слово\n“two”');
	p.reply('again');
	expect(p.events).toEqual(['слово\n“two”']);
	expect(p.inserted).toEqual(p.events);
	expect(p.fire('paste').defaultPrevented).toBe(false);
});

test('the extension can handle paste itself and an empty PRIMARY inserts nothing', () => {
	for (const text of ['handled', null]) {
		const p = page();
		p.consume();
		p.fire('mouseup');
		p.flush();
		p.reply(text);
		expect(p.events).toEqual(text ? [text] : []);
		expect(p.inserted).toEqual([]);
	}
});

test('synthetic events, links, non-editable targets and cancelled releases never request PRIMARY', () => {
	const p = page();
	p.fire('mouseup', { isTrusted: false });
	p.fire('mouseup', { composedPath: () => [{ tagName: 'A', href: '#' }, p.field] });
	p.fire('mouseup', { composedPath: () => [{}] });
	p.field.readOnly = true;
	p.fire('mouseup');
	p.flush();
	expect(p.requests).toEqual([]);
	p.field.readOnly = false;
	p.fire('mouseup').preventDefault();
	p.flush();
	p.fire('mouseup');
	p.fire('auxclick').preventDefault();
	p.flush();
	expect(p.requests).toEqual([]);
});

test('a late reply cannot follow focus, navigation or another key', () => {
	for (const action of ['blur', 'keydown', 'mousedown', 'replace', 'detach', 'focus']) {
		const p = page();
		p.fire('mouseup');
		p.flush();
		if (action === 'replace') p.field.ownerDocument = {};
		else if (action === 'detach') p.field.isConnected = false;
		else if (action === 'focus') p.doc.activeElement = { ...p.field };
		else p.fire(action);
		p.reply('late');
		expect(p.events).toEqual([]);
	}
});

test('only a real nonempty selection is published, never password text', () => {
	const p = page();
	p.fire('mouseup', { button: 0, isTrusted: false });
	p.fire('mouseup', { button: 0 });
	p.fire('keyup', { ctrlKey: true, code: 'KeyA' });
	p.field.type = 'password';
	p.fire('mouseup', { button: 0 });
	p.field.type = 'text';
	p.field.selectionEnd = p.field.selectionStart;
	p.fire('mouseup', { button: 0 });
	expect(p.requests).toEqual(['slect', 'slect']);
});

test('email and number fields accept paste without selection offsets', () => {
	for (const type of ['email', 'number']) {
		const p = page();
		const value = type === 'email' ? 'test@example.org' : '42';
		Object.assign(p.field, { tagName: 'INPUT', type, selectionStart: null, selectionEnd: null });
		p.fire('mouseup');
		p.flush();
		p.reply(value);
		expect(p.inserted).toEqual([value]);
	}
});

test('disabled, read-only and non-text controls never request PRIMARY', () => {
	for (const control of [{ type: 'email', readOnly: true }, { type: 'number', disabled: true }, { type: 'checkbox' }, { type: 'button' }]) {
		const p = page();
		Object.assign(p.field, { tagName: 'INPUT', selectionStart: null, ...control });
		p.fire('mouseup');
		p.flush();
		expect(p.requests).toEqual([]);
	}
});

test('fields without selection offsets only publish the actual DOM selection', () => {
	const p = page();
	let selected = '';
	Object.assign(p.field, { type: 'email', selectionStart: null, getRootNode: () => p.doc });
	Object.assign(p.doc, { getSelection: () => selected });
	p.fire('mouseup', { button: 0 });
	selected = 'teil';
	p.fire('mouseup', { button: 0 });
	expect(p.requests).toEqual(['steil']);
});

test('a later bridged Ctrl+V with no DOM keydown wins over the outstanding request', () => {
	for (const nativePaste of [true, false]) {
		const p = page();
		p.fire('mouseup');
		if (nativePaste) expect(p.fire('paste').defaultPrevented).toBe(true);
		p.flush();
		const ordinary = p.fire('paste');
		expect(ordinary.defaultPrevented || ordinary.stopped).toBe(false);
		p.reply('late');
		expect(p.events).toEqual([]);
	}
});

test('host paste cancels PRIMARY before the synthetic image paste on older WebKitGTK', () => {
	const p = page();
	p.fire('mouseup');
	p.flush();
	p.hostPaste();
	const image = p.fire('paste', { isTrusted: false, clipboardData: { files: [{ type: 'image/png' }] } });
	expect(image.defaultPrevented || image.stopped).toBe(false);
	p.reply('late');
	expect(p.events).toEqual([]);
	expect(p.inserted).toEqual([]);
});

test('host paste also cancels a queued release, but a page event alone cannot cancel PRIMARY', () => {
	const p = page();
	p.fire('mouseup');
	p.hostPaste();
	p.flush();
	expect(p.requests).toEqual([]);
	p.fire('mouseup');
	p.flush();
	p.fire('paste', { isTrusted: false });
	p.reply('next');
	expect(p.inserted).toEqual(['next']);
});
