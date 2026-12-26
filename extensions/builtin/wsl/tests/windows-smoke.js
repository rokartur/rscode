// Run on Windows against a packaged RSCode with a trusted server archive.
// bun extensions/builtin/wsl/tests/windows-smoke.js <resources/app> <distribution>
const assert = require('node:assert/strict');
const path = require('node:path');

async function check(wsl, product, name, archives) {
	try {
		const { dir } = await wsl.folder(name, '~');
		assert.ok(dir.startsWith('/'));
		const { port, token } = await wsl.resolve(name, product, archives);
		const url = 'http://127.0.0.1:' + port + '/vscode-remote-resource?path=/etc/os-release';
		const options = { redirect: 'error', signal: AbortSignal.timeout(10000) };
		assert.equal((await fetch(url, options)).status, 403);
		const reply = await fetch(url, { ...options, headers: { Cookie: 'vscode-tkn=' + token } });
		assert.equal(reply.status, 200);
		assert.match(await reply.text(), /^NAME=/m);
		console.log('WSL server connected and authenticated a Linux file read.');
	} finally {
		wsl.dispose();
	}
}

async function smoke(appRoot, distro) {
	if (appRoot === '--linux-server' && process.platform === 'linux') {
		// In CI use the built archive, replacing only the Windows launcher.
		const { spawn } = require('node:child_process');
		const { mkdtempSync, rmSync } = require('node:fs');
		const { buildProduct } = await import('../../../../port/tools/package/app-files.ts');
		const { Wsl } = require('../wsl');
		const home = mkdtempSync(path.join(require('node:os').tmpdir(), 'wsl-ci-'));
		const wsl = new Wsl(args => spawn(args[5], args.slice(6), { cwd: home, env: { HOME: home } }));
		try {
			await check(wsl, await buildProduct(), 'Ubuntu', path.resolve('native/target/reh/dist'));
		} finally {
			rmSync(home, { recursive: true, force: true });
		}
		return;
	}
	if (process.platform !== 'win32' || !appRoot || !distro) throw Error('Expected a Windows app directory and WSL distribution.');
	const app = path.resolve(appRoot);
	const { Wsl, matchDistro } = require(path.join(app, 'extensions/wsl/wsl.js'));
	const wsl = new Wsl();
	const name = matchDistro(await wsl.list(), 'wsl+' + distro);
	await check(wsl, require(path.join(app, 'product.json')), name, process.env.RSCODE_WSL_SERVER_DIR);
}

smoke(...process.argv.slice(2)).catch(error => { console.error(error.message); process.exitCode = 1; });
