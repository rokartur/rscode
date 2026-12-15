import { expect, test } from 'bun:test';
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join, relative } from 'node:path';
import { copyHoisted, linkPackage } from './app-files.ts';

// A pnpm store: each package in .pnpm/<name>@<version>/node_modules/<name>, its dependencies linked beside it.
function pnpmPackage(store: string, name: string, version: string, dependencies: Record<string, string>) {
	const dir = join(store, `${name}@${version}/node_modules/${name}`);
	mkdirSync(dir, { recursive: true });
	writeFileSync(join(dir, 'package.json'), JSON.stringify({ name, version, dependencies }));
	for (const [dependency, dependencyVersion] of Object.entries(dependencies)) {
		const at = join(store, `${name}@${version}/node_modules/${dependency}`);
		symlinkSync(relative(dirname(at), join(store, `${dependency}@${dependencyVersion}/node_modules/${dependency}`)), at);
	}
}

test('each built-in resolves its own language client and shares its protocol dependency', () => {
	const app = realpathSync(mkdtempSync(join(tmpdir(), 'client-')));
	try {
		const store = join(app, 'node_modules/.pnpm');
		pnpmPackage(store, 'vscode-languageclient', '1', { 'vscode-languageserver-protocol': '2' });
		pnpmPackage(store, 'vscode-languageserver-protocol', '2', {});
		const client = join(store, 'vscode-languageclient@1/node_modules/vscode-languageclient');
		const protocol = join(store, 'vscode-languageserver-protocol@2/node_modules/vscode-languageserver-protocol');
		writeFileSync(join(client, 'node.js'), "require('vscode')");
		mkdirSync(join(client, 'node_modules/.bin'), { recursive: true });
		for (const builtin of ['css-language-features', 'html-language-features']) {
			const root = join(app, 'extensions', builtin);
			const local = join(root, 'node_modules/vscode-languageclient');
			linkPackage(client, local);
			const entry = createRequire(join(root, 'extension.js')).resolve('vscode-languageclient/node');
			expect(realpathSync(entry)).toBe(join(local, 'node.js'));
			expect(realpathSync(createRequire(entry).resolve('vscode-languageserver-protocol/package.json'))).toBe(join(protocol, 'package.json'));
		}
	} finally {
		rmSync(app, { recursive: true, force: true });
	}
});

test('copyHoisted lays out real folders as npm hoists them, nesting a second version and ending cycles', () => {
	const tmp = mkdtempSync(join(tmpdir(), 'hoist-'));
	const store = join(tmp, 'source/node_modules/.pnpm');
	// a -> b -> c@2, b -> a (a cycle); the root also needs c@1.
	pnpmPackage(store, 'a', '1', { b: '1' });
	pnpmPackage(store, 'b', '1', { a: '1', c: '2' });
	pnpmPackage(store, 'c', '1', {});
	pnpmPackage(store, 'c', '2', {});
	for (const [name, version] of [['a', '1'], ['c', '1']]) {
		symlinkSync(relative(join(tmp, 'source/node_modules'), join(store, `${name}@${version}/node_modules/${name}`)), join(tmp, 'source/node_modules', name));
	}
	const root = join(tmp, 'out');
	const copied = copyHoisted(join(tmp, 'source'), ['c', 'a'], root);
	const version = (path: string) => JSON.parse(readFileSync(join(root, path, 'package.json'), 'utf8')).version;
	expect([...copied.keys()]).toEqual(['c', 'a']);
	expect([version('node_modules/a'), version('node_modules/b'), version('node_modules/c'), version('node_modules/b/node_modules/c')]).toEqual(['1', '1', '1', '2']);
	expect(existsSync(join(root, 'node_modules/b/node_modules/a'))).toBe(false);
	expect(lstatSync(join(root, 'node_modules/b')).isSymbolicLink()).toBe(false);
	rmSync(tmp, { recursive: true, force: true });
});
