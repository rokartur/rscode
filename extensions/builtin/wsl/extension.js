'use strict';

const { readFile } = require('node:fs/promises');
const path = require('node:path');
const { Wsl, matchDistro } = require('./wsl');

async function pickFolder(window, wsl, name) {
	let current = '~';
	for (;;) {
		const { dir, entries } = await wsl.folder(name, current, 'linux', true);
		const items = [
			{ label: '$(check) Open This Folder', description: dir, open: true },
			{ label: '$(edit) Enter Linux Path...', input: true },
		];
		if (dir !== '/') items.push({ label: '..', path: path.posix.dirname(dir) });
		for (const entry of entries) items.push({ label: '$(folder) ' + entry, path: path.posix.join(dir, entry) });
		const choice = await window.showQuickPick(items, { placeHolder: name + ' — ' + dir });
		if (!choice) return;
		if (choice.open) return dir;
		if (choice.input) {
			const entered = await window.showInputBox({ prompt: 'Linux folder in ' + name, value: dir });
			if (entered) return (await wsl.folder(name, entered)).dir;
		} else current = choice.path;
	}
}

function register(vscode, context, wsl) {
	const { window, workspace, commands, Uri } = vscode;
	const add = item => context.subscriptions.push(item);
	const approved = new Set();
	const choose = async () => window.showQuickPick(await wsl.list(), { placeHolder: 'Select a WSL distribution' });
	const singleFolder = () => {
		const folders = workspace.workspaceFolders;
		if (folders?.length !== 1 || workspace.workspaceFile) throw Error('Open a single folder first.');
		return folders[0].uri;
	};
	const open = (name, dir, options) => commands.executeCommand('vscode.openFolder',
		Uri.from({ scheme: 'vscode-remote', authority: 'wsl+' + name, path: dir }), options);
	const command = (id, run) => add(commands.registerCommand('rscode.wsl.' + id, async () => {
		try { await run(); }
		catch (error) { await window.showErrorMessage(error.message); }
	}));

	add(wsl);
	command('connect', async () => {
		const name = await choose();
		if (name) await commands.executeCommand('vscode.newWindow', { remoteAuthority: 'wsl+' + name });
	});
	command('openFolder', async () => {
		const name = await choose();
		if (!name) return;
		const dir = await pickFolder(window, wsl, name);
		if (dir) await open(name, dir, { forceNewWindow: true });
	});
	command('reopenFolder', async () => {
		const folder = singleFolder();
		if (folder.scheme !== 'file') throw Error('Open a Windows folder first.');
		const unc = /^\\\\(?:wsl\$|wsl\.localhost)\\([^\\]+)(.*)$/i.exec(folder.fsPath);
		if (!unc && !/^[a-z]:\\/i.test(folder.fsPath)) throw Error('Select a local drive or a WSL network folder.');
		const name = unc ? matchDistro(await wsl.list(), 'wsl+' + unc[1]) : await choose();
		if (!name) return;
		const linux = unc ? (unc[2] || '/').replaceAll('\\', '/') : folder.fsPath;
		const { dir } = await wsl.folder(name, linux, unc ? 'linux' : 'drive');
		await open(name, dir, { forceReuseWindow: true });
	});
	command('reopenWindows', async () => {
		const folder = singleFolder();
		if (folder.scheme !== 'vscode-remote') throw Error('Open a WSL folder first.');
		const name = matchDistro(await wsl.list(), folder.authority);
		const local = await wsl.folder(name, folder.path, 'windows');
		await commands.executeCommand('vscode.openFolder', Uri.file(local), { forceReuseWindow: true });
	});

	const labels = new Set();
	add(workspace.registerRemoteAuthorityResolver('wsl', {
		async resolve(authority) {
			const name = matchDistro(await wsl.list(), authority);
			if (!approved.has(name)) {
				const ok = await window.showWarningMessage('Allow RSCode to install and run its server in ' + name + '?', { modal: true }, 'Connect');
				if (ok !== 'Connect') throw Error('WSL connection cancelled.');
				approved.add(name);
			}
			const product = JSON.parse(await readFile(path.join(vscode.env.appRoot, 'product.json'), 'utf8'));
			const { port, token } = await wsl.resolve(name, product, process.env.RSCODE_WSL_SERVER_DIR);
			if (!labels.has(authority)) {
				add(workspace.registerResourceLabelFormatter({
					scheme: 'vscode-remote', authority,
					formatting: { label: '${path}', separator: '/', tildify: true, workspaceSuffix: 'WSL: ' + name }
				}));
				labels.add(authority);
			}
			return new vscode.ResolvedAuthority('127.0.0.1', port, token);
		}
	}));
}

function activate(context) {
	if (process.platform === 'win32') register(require('vscode'), context, new Wsl());
}

module.exports = { activate, register };
