// The page's part of the Tailscale connection (tailnet_remote.rs): the link the user logs in to their tailnet at, and
// the user name last used on a machine. The link is a real anchor: a page may open a tab only from the user's own
// press on one, on a phone above all.

let box = null;
let cancelled = false;

// Shows `message`, and the link to `url` when there is one, over the app.
export function show_login(url, message) {
	hide_login();
	cancelled = false;
	box = document.createElement('div');
	box.style.cssText = 'position:fixed;top:48px;left:50%;transform:translateX(-50%);z-index:30;max-width:min(92vw,440px);padding:14px 16px;border-radius:8px;background:#1f1f1f;color:#ccc;border:1px solid #454545;box-shadow:0 4px 24px #000a;font:13px system-ui,sans-serif;line-height:1.5';
	const text = document.createElement('div');
	text.textContent = message;
	box.append(text);
	const row = document.createElement('div');
	row.style.cssText = 'display:flex;gap:10px;justify-content:flex-end;align-items:center;margin-top:12px';
	const cancel = document.createElement('button');
	cancel.textContent = 'Cancel';
	cancel.style.cssText = 'padding:5px 12px;border-radius:4px;border:1px solid #454545;background:transparent;color:#ccc;font:inherit;cursor:pointer';
	cancel.onclick = () => { cancelled = true; hide_login(); };
	row.append(cancel);
	if (url) {
		const link = document.createElement('a');
		link.href = url;
		link.target = '_blank';
		link.rel = 'noopener';
		link.textContent = 'Open Login Page';
		link.style.cssText = 'padding:6px 12px;border-radius:4px;background:#0078d4;color:#fff;text-decoration:none';
		row.append(link);
	}
	box.append(row);
	document.body.append(box);
}

export function hide_login() {
	box?.remove();
	box = null;
}

// True once after the user pressed Cancel.
export function login_cancelled() {
	const was = cancelled;
	cancelled = false;
	return was;
}

export function stored_user() {
	return localStorage.getItem('rscode.tailnet.user') ?? '';
}

export function store_user(user) {
	localStorage.setItem('rscode.tailnet.user', user);
}

let key = undefined;

// Asks for a private key file with a real file input: a page may open the file chooser only from the user's own
// press on one.
export function show_key_picker(message) {
	hide_login();
	cancelled = false;
	key = undefined;
	box = document.createElement('div');
	box.style.cssText = 'position:fixed;top:48px;left:50%;transform:translateX(-50%);z-index:30;max-width:min(92vw,440px);padding:14px 16px;border-radius:8px;background:#1f1f1f;color:#ccc;border:1px solid #454545;box-shadow:0 4px 24px #000a;font:13px system-ui,sans-serif;line-height:1.5';
	const text = document.createElement('div');
	text.textContent = message;
	const input = document.createElement('input');
	input.type = 'file';
	input.style.cssText = 'display:block;margin-top:10px;color:#ccc;font:inherit;max-width:100%';
	input.onchange = async () => { key = await input.files[0]?.text(); };
	const row = document.createElement('div');
	row.style.cssText = 'display:flex;justify-content:flex-end;margin-top:12px';
	const cancel = document.createElement('button');
	cancel.textContent = 'Cancel';
	cancel.style.cssText = 'padding:5px 12px;border-radius:4px;border:1px solid #454545;background:transparent;color:#ccc;font:inherit;cursor:pointer';
	cancel.onclick = () => { cancelled = true; hide_login(); };
	row.append(cancel);
	box.append(text, input, row);
	document.body.append(box);
}

// The text of the file picked, once.
export function picked_key() {
	const text = key;
	key = undefined;
	return text;
}
