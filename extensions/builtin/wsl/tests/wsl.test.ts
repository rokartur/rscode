import { expect, test } from 'bun:test';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Wsl, buildInfo, distributions, matchDistro } from '../wsl.js';
import { register } from '../extension.js';

const product = { version: '1.151.0', quality: 'stable', release: 6, commit: 'a'.repeat(40), serverApplicationName: 'rscode-server' };

test('WSL management output covers UTF-16LE, UTF-8 and non-ASCII distribution names', () => {
	for (const encoding of ['utf16le', 'utf8'] as const) {
		const names = distributions(Buffer.from('\uFEFFUbuntu-24.04\r\nDebian Dev\r\n테스트\r\ndocker-desktop\r\n-bad\r\n', encoding));
		expect(names).toEqual(['Ubuntu-24.04', 'Debian Dev', '테스트']);
		expect(matchDistro(names, 'wsl+ubuntu-24.04')).toBe('Ubuntu-24.04');
		for (const a of ['wsl+Ubuntu', 'ssh-remote+Debian Dev', 'wsl+--user', 'wsl+Ubuntu-24.04; echo bad']) {
			expect(() => matchDistro(names, a)).toThrow();
		}
	}
});

test('server release names match the client, including Insiders and Linux ARM64', () => {
	expect(buildInfo(product, 'x86_64').file).toBe('rscode-reh-linux-x64-1.151.0.6.tar.gz');
	expect(buildInfo({ ...product, quality: 'insider', version: '1.151.0-insider' }, 'aarch64').url)
		.toEndWith('/v1.151.0.6-insider/rscode-reh-linux-arm64-1.151.0.6.tar.gz');
	expect(() => buildInfo(product, 'i686')).toThrow();
	expect(() => buildInfo({ ...product, commit: '../bad' }, 'x86_64')).toThrow();
});

function ui(wsl: any, fsPath?: string) {
	const actions: Record<string, Function> = {};
	const calls: any[] = [];
	const choices: any[] = [];
	const api = {
		commands: {
			registerCommand(id: string, callback: Function) { actions[id] = callback; },
			executeCommand(...args: any[]) { calls.push(args); },
		},
		workspace: {
			workspaceFolders: fsPath ? [{ uri: { scheme: 'file', fsPath } }] : [],
			registerRemoteAuthorityResolver(name: string, resolver: any) { actions[name] = resolver.resolve; }
		},
		window: {
			showQuickPick(items: unknown[]) { return items[choices.shift()]; },
			showErrorMessage(message: string) { throw Error(message); },
			showWarningMessage() { return undefined; },
		},
		Uri: { from: (fields: unknown) => fields },
	};
	register(api, { subscriptions: [], globalState: { get: () => false } }, wsl);
	return { actions, choices, calls };
}

test('folder picker keeps special characters in the URI path and cancellation opens nothing', async () => {
	const { actions, choices, calls } = ui({
		list: () => ['Ubuntu'],
		folder: (_: string, path: string) => ({ dir: path === '~' ? '/home/me' : path, entries: ['테스트 100% #1?'] }),
	});
	choices.push(0, 3, 0);
	await actions['rscode.wsl.openFolder']();
	await actions['rscode.wsl.openFolder']();
	expect(calls).toEqual([['vscode.openFolder', { scheme: 'vscode-remote', authority: 'wsl+Ubuntu', path: '/home/me/테스트 100% #1?' }, { forceNewWindow: true }]]);
	await expect(actions.wsl('wsl+Ubuntu')).rejects.toThrow('cancelled');
});

test('reopening either WSL UNC syntax keeps the right distribution, and drives use wslpath', async () => {
	for (const host of ['wsl$', 'wsl.localhost', 'drive']) {
		const drive = host === 'drive';
		const { actions, choices, calls } = ui({
			list: () => ['Ubuntu'],
			folder: (_: string, path: string, mode: string) => {
				expect(mode).toBe(drive ? 'drive' : 'linux');
				expect(path).toBe(drive ? 'D:\\my app' : '/home/my app');
				return { dir: '/home/my app' };
			}
		}, drive ? 'D:\\my app' : '\\\\' + host + '\\ubuntu\\home\\my app');
		if (drive) choices.push(0);
		await actions['rscode.wsl.reopenFolder']();
		expect(calls[0]).toEqual(['vscode.openFolder', { scheme: 'vscode-remote', authority: 'wsl+Ubuntu', path: '/home/my app' }, { forceReuseWindow: true }]);
	}
});

// Replace only wsl.exe on Linux. Exercise the actual shell scripts, stdin, archive and server lifecycle.
test.skipIf(process.platform !== 'linux')('Linux bootstrap verifies archives, isolates arguments and reuses a live server', async () => {
	const home = mkdtempSync(join(tmpdir(), 'wsl fixture '));
	const active = new Set<any>();
	const wsl = new Wsl((args: string[]) => {
		if (args[0] === '--list') return spawn('/usr/bin/printf', ['Ubuntu\\n']);
		expect(args.slice(0, 5)).toEqual(['--distribution', 'Ubuntu', '--cd', '~', '--exec']);
		const child = spawn(args[5], args.slice(6), { cwd: home, env: { HOME: home } });
		active.add(child);
		child.once('close', () => active.delete(child));
		return child;
	});
	try {
		const folder = 'test $(touch INJECTED) # 한글';
		mkdirSync(join(home, folder));
		expect((await wsl.folder('Ubuntu', '~', 'linux', true)).entries).toEqual([folder]);
		expect((await wsl.folder('Ubuntu', '~/' + folder)).dir).toBe(join(home, folder));
		expect(readdirSync(home)).toEqual([folder]);
		const server = join(home, 'server');
		mkdirSync(join(server, 'bin'), { recursive: true });
		symlinkSync(execFileSync('which', ['node'], { encoding: 'utf8' }).trim(), join(server, 'node'));
		writeFileSync(join(server, 'bin/rscode-server'), '#!/bin/sh\nexit 1\n', { mode: 0o755 });
		mkdirSync(join(server, 'out'));
		writeFileSync(join(server, 'out/server-main.js'), `
const fs = require('node:fs');
const file = process.argv.find(arg => arg.startsWith('--connection-token-file=')).split('=')[1];
fs.copyFileSync(file, process.env.HOME + '/token');
if (!process.argv.includes('--host=127.0.0.1')) process.exit(1);
const listener = require('node:http').createServer((req, res) => {
	res.end(req.url === '/version' ? require('../product.json').commit : 'unknown');
});
listener.listen(0, '127.0.0.1', () => console.log('Extension host agent listening on ' + listener.address().port));
`);
		const archive = (build: typeof product) => join(home, buildInfo(build, process.arch === 'arm64' ? 'aarch64' : 'x86_64').file);
		const file = archive(product);
		function pack(p: typeof product) {
			const file = archive(p);
			writeFileSync(join(server, 'product.json'), JSON.stringify(p));
			execFileSync('tar', ['-czf', file, '-C', home, 'server']);
			writeFileSync(file + '.sha256', createHash('sha256').update(readFileSync(file)).digest('hex'));
		}
		const resolve = () => wsl.resolve('Ubuntu', product, home);
		pack({ ...product, commit: 'b'.repeat(40) });
		await expect(resolve()).rejects.toThrow('does not match');
		writeFileSync(file + '.sha256', '0'.repeat(64));
		await expect(resolve()).rejects.toThrow('checksum');
		pack(product);
		const [first, second] = await Promise.all([resolve(), resolve()]);
		expect(first.port).toBeGreaterThan(0);
		expect(first.token).toMatch(/^[0-9a-f]{64}$/);
		expect(second).toEqual(first);
		expect(readFileSync(join(home, 'token'), 'utf8')).toBe(first.token);
		rmSync(file);
		wsl.dispose();
		await Promise.all([...active].map(child => new Promise(resolve => child.once('close', resolve))));
		expect(readdirSync(join(home, '.rscode-server'))).toEqual(['bin']);
		expect((await resolve()).token).not.toBe(first.token);
		for (const build of [{ ...product, quality: 'insider', version: '1.151.0-insider' }, { ...product, release: 7 }]) {
			pack(build);
			const other = await wsl.resolve('Ubuntu', build, home);
			expect(other.token).not.toBe(first.token);
		}
		expect(readdirSync(join(home, '.rscode-server/bin')).length).toBe(3);
	} finally {
		wsl.dispose();
		await Promise.all([...active].map(child => new Promise(resolve => child.once('close', resolve))));
		rmSync(home, { recursive: true, force: true });
	}
}, 15000);

test('only a confirmed distribution gets a loopback authority and the WSL label', async () => {
	const app = mkdtempSync(join(tmpdir(), 'wsl-client-'));
	try {
		writeFileSync(join(app, 'product.json'), JSON.stringify(product));
		let resolve: Function;
		let prompts = 0;
		const labels: any[] = [];
		const api = {
			commands: { registerCommand() {} },
			workspace: {
				registerRemoteAuthorityResolver(prefix: string, resolver: any) {
					expect(prefix).toBe('wsl');
					resolve = resolver.resolve;
				},
				registerResourceLabelFormatter(label: unknown) { labels.push(label); },
			},
			window: { showWarningMessage() { prompts++; return 'Connect'; } },
			env: { appRoot: app },
			ResolvedAuthority: class {
				constructor(public host: string, public port: number, public token: string) {}
			},
		};
		register(api, { subscriptions: [] }, {
			list: () => ['Ubuntu'],
			resolve(name: string, build: any) {
				expect(name).toBe('Ubuntu');
				expect(build).toEqual(product);
				return { port: 12345, token: 'test-only' };
			},
		});
		await expect(resolve!('wsl+unregistered')).rejects.toThrow('Unknown');
		expect(prompts).toBe(0);
		expect(await resolve!('wsl+Ubuntu')).toMatchObject({ host: '127.0.0.1', port: 12345, token: 'test-only' });
		await resolve!('wsl+Ubuntu');
		expect(prompts).toBe(1);
		expect(labels.map(item => item.formatting.workspaceSuffix)).toEqual(['WSL: Ubuntu']);
	} finally {
		rmSync(app, { recursive: true, force: true });
	}
});
