const vscode = require('vscode');
const { build, download, findOnPath, findServer, install, release } = require('./lib');

const declinedKey = 'installDeclined';

let client;
let running = Promise.resolve();

exports.activate = context => {
	const restart = () => {
		void context.globalState.update(declinedKey, undefined);
		return start(context);
	};
	context.subscriptions.push(
		vscode.commands.registerCommand('asm-lsp.restart', restart),
		vscode.workspace.onDidChangeConfiguration(event => event.affectsConfiguration('asm-lsp.path') && start(context)),
		vscode.workspace.onDidGrantWorkspaceTrust(() => start(context)),
	);
	void start(context);
};

exports.deactivate = () => running.then(stop);

async function start(context) {
	if (!vscode.workspace.isTrusted) {
		return;
	}
	const folder = context.globalStorageUri.fsPath;
	const configured = vscode.workspace.getConfiguration('asm-lsp').get('path');
	const command = await findServer(configured, process.env.PATH ?? '', folder) ?? await offerInstall(context, folder);
	if (command === undefined) {
		return;
	}
	// One at a time: vscode-languageclient 11 throws when a client is stopped while it starts.
	running = running.then(async () => {
		await stop();
		const { LanguageClient } = require('vscode-languageclient/node');
		client = new LanguageClient('asm-lsp', 'asm-lsp', { command }, { documentSelector: ['asm', 'go.asm'].map(language => ({ language, scheme: 'file' })) });
		await client.start();
	}).catch(error => vscode.window.showErrorMessage(`asm-lsp did not start: ${error.message}`));
	await running;
}

async function stop() {
	const stopped = client;
	client = undefined;
	if (stopped?.isRunning()) {
		await stopped.dispose();
	}
}

async function offerInstall(context, folder) {
	if (context.globalState.get(declinedKey)) {
		return undefined;
	}
	const archive = release(process.platform, process.arch);
	const cargo = archive ? undefined : await findOnPath('cargo', process.env.PATH ?? '');
	let message = 'asm-lsp is not installed. It adds completions, hovers and diagnostics to assembly files.';
	if (cargo) {
		message += ' It has no release for this platform, so Install builds it with cargo, which takes a few minutes.';
	} else if (!archive) {
		message += ' It has no release for this platform. Install Rust to build it, then run "Assembly: Restart Language Server".';
	}
	if (!archive && process.platform === 'linux') {
		message += ' The build needs the OpenSSL headers: libssl-dev on Ubuntu, openssl-devel on Fedora.';
	}
	const never = "Don't Show Again";
	const choice = await vscode.window.showInformationMessage(message, ...(archive || cargo ? ['Install'] : []), never);
	if (choice === never) {
		await context.globalState.update(declinedKey, true);
	}
	if (choice !== 'Install') {
		return undefined;
	}
	try {
		return await vscode.window.withProgress({ location: vscode.ProgressLocation.Notification, title: 'Installing asm-lsp' }, () => install(folder, archive ? download(archive) : build(cargo)));
	} catch (error) {
		void vscode.window.showErrorMessage(`asm-lsp was not installed: ${error.message}`);
		return undefined;
	}
}
