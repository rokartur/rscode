// Exercise the packaged CSS server without an alias extension. A real link proves the server answered.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vscode = require('vscode');

exports.run = async () => {
	const root = fs.mkdtempSync(path.join(vscode.workspace.workspaceFolders[0].uri.fsPath, 'scss-links-'));
	try {
		fs.mkdirSync(path.join(root, '@theme', 'empty'), { recursive: true });
		fs.writeFileSync(path.join(root, '@theme', '_colors.scss'), '$brand: blue;');
		const file = path.join(root, 'main.scss');
		fs.writeFileSync(file, [
			'@use "@theme/colors";',
			"@forward '@theme/empty';",
			'@import "@theme/missing";',
			'@import "@/missing";',
			'@import "https://example.org/style.css";',
			'.icon { background: url("@theme/icon.svg"); }',
		].join('\n'));
		const doc = await vscode.workspace.openTextDocument(vscode.Uri.file(file));
		await vscode.window.showTextDocument(doc);
		await vscode.extensions.getExtension('vscode.css-language-features').activate();
		const deadline = Date.now() + 10000;
		let links;
		do {
			links = await vscode.commands.executeCommand('vscode.executeLinkProvider', doc.uri);
			if (links.some(link => link.range.start.line === 0)) break;
			await new Promise(resolve => setTimeout(resolve, 50));
		} while (Date.now() < deadline);
		const targets = links.map(link => [link.range.start.line, link.target.toString()]);
		assert.deepEqual(targets, [
			[0, vscode.Uri.file(path.join(root, '@theme', '_colors.scss')).toString()],
			[4, 'https://example.org/style.css'],
			[5, vscode.Uri.file(path.join(root, '@theme', 'icon.svg')).toString()],
		]);
	} finally {
		fs.rmSync(root, { recursive: true, force: true });
	}
};
