import { expect, test } from 'bun:test';
import { mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { writeSha256File } from '../build/build-reh-lib.ts';
import { bundleWslServers } from './wsl-servers.ts';

test('a Windows package includes only matching Linux server builds and checks their hashes', async () => {
	const root = mkdtempSync(join(tmpdir(), 'wsl-package-'));
	try {
		const app = join(root, 'app');
		const version = '1.151.0.6';
		const name = 'rscode-reh-linux-x64-' + version + '.tar.gz';
		const archive = join(root, name);
		writeFileSync(join(root, 'unrelated.zip'), 'skip');
		await expect(bundleWslServers(root, app, version)).rejects.toThrow('No matching');
		writeFileSync(archive, 'server');
		await writeSha256File(archive);
		await bundleWslServers(root, app, version);
		expect(readdirSync(join(app, 'extensions/wsl/servers')).sort()).toEqual([name, name + '.sha256']);
		writeFileSync(archive, 'changed');
		await expect(bundleWslServers(root, app, version)).rejects.toThrow('checksum');
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});

test.skipIf(process.platform !== 'linux')('rscode . passes one encoded WSL folder URI to the Windows CLI', async () => {
	const { execFileSync } = await import('node:child_process');
	const { mkdirSync } = await import('node:fs');
	const root = mkdtempSync(join(tmpdir(), 'rs cli '));
	try {
		const bin = join(root, 'bin');
		const project = join(root, '100% # 한글?');
		mkdirSync(bin);
		mkdirSync(project);
		writeFileSync(join(root, 'rscode.exe'), '#!/bin/sh\nprintf "%s\\n" "$ELECTRON_RUN_AS_NODE" "$WSLENV" "$@"\n', { mode: 0o755 });
		const launcher = join(bin, 'rscode');
		writeFileSync(launcher, await Bun.file(join(import.meta.dir, 'wsl-launcher.sh')).text(), { mode: 0o755 });
		const run = (...argv: string[]) => execFileSync(launcher, argv, {
			cwd: project, encoding: 'utf8', env: { PATH: '/usr/bin:/bin', WSL_DISTRO_NAME: 'Ubuntu Dev', WSLENV: 'KEEP' }
		}).trim().split('\n');
		const args = run('.');
		expect(args.slice(0, 4)).toEqual(['1', 'ELECTRON_RUN_AS_NODE/w:KEEP', 'resources/app/out/cli.js', '--folder-uri']);
		expect(args[4]).toBe('vscode-remote://wsl+Ubuntu%20Dev' + project.split('/').map(encodeURIComponent).join('/'));
		const folder = ['--folder-uri', args[4]];
		expect(run('--new-window', '.').slice(3)).toEqual(['--new-window', ...folder]);
		expect(run('--wait', '.').slice(3)).toEqual(['--wait', ...folder]);
		expect(run('--wait', '--', '.').slice(3)).toEqual(['--wait', ...folder, '--']);
		expect(run('-w', '--profile', 'My Dev', '.', '-r').slice(3)).toEqual(['-w', '--profile', 'My Dev', ...folder, '-r']);
		expect(run('--user-data-dir', '.').slice(3)).toEqual(['--user-data-dir', '.']);
		expect(run('--remote', 'ssh-remote+test', '.').slice(3)).toEqual(['--remote', 'ssh-remote+test', '.']);
		expect(run('--wait', 'file.ts').slice(3)).toEqual(['--wait', 'file.ts']);
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});
