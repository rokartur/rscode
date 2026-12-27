'use strict';

const { spawn } = require('node:child_process');
const { createHash, randomBytes } = require('node:crypto');
const { existsSync, readFileSync } = require('node:fs');
const { readFile } = require('node:fs/promises');
const path = require('node:path');

const script = name => readFileSync(path.join(__dirname, name + '.sh'), 'utf8').replace(/\r\n/g, '\n');
const server = script('server');
const folders = script('folders');

function startWsl(args) {
	if (process.platform !== 'win32') throw Error('WSL requires the Windows version of RSCode.');
	const system = path.join(process.env.SystemRoot, 'System32');
	return spawn(path.join(system, 'wsl.exe'), args, { cwd: system, windowsHide: true, shell: false });
}

// wsl.exe management output is UTF-16LE, unlike the distribution's UTF-8 stdout.
function decode(data) {
	return data.toString(data.includes(0) ? 'utf16le' : 'utf8').replace(/^\uFEFF/, '').trim();
}

function distributions(data) {
	return decode(data).split(/\r?\n/).map(s => s.trim())
		.filter(s => /^[\p{L}\p{N}_][\p{L}\p{N}_. -]*$/u.test(s) && !/^docker-desktop(-data)?$/i.test(s));
}

function matchDistro(names, authority) {
	const name = names.find(s => 'wsl+' + s.toLowerCase() === authority.toLowerCase());
	if (!name) throw Error('Unknown WSL distribution. Check wsl.exe --list --quiet.');
	return name;
}

function exec(start, args, input, timeout = 30000) {
	return new Promise((resolve, reject) => {
		const child = start(args);
		const out = [], err = [];
		const timer = setTimeout(() => fail(Error('WSL timed out. Check wsl.exe --status.')), timeout);
		function fail(error) {
			clearTimeout(timer);
			reject(error);
			child.kill();
		}
		child.on('error', fail);
		child.stdin.on('error', error => { if (error.code !== 'EPIPE') fail(error); });
		child.stdout.on('data', data => out.push(data));
		child.stderr.on('data', data => err.push(data));
		child.on('close', code => {
			clearTimeout(timer);
			if (code === 0) resolve(Buffer.concat(out));
			else reject(Error(decode(Buffer.concat(err)) || 'WSL exited with code ' + code + '. Check wsl.exe --status.'));
		});
		child.stdin.end(input);
	});
}

function shell(distro, script, ...args) {
	return ['--distribution', distro, '--cd', '~', '--exec', '/bin/sh', '-c', script, 'rscode-wsl', ...args];
}

function checkProduct(product) {
	const { commit, version, release, quality } = product;
	if (!/^[0-9a-f]{40}$/.test(commit) || !/^\d+\.\d+\.\d+(-insider)?$/.test(version) ||
		!Number.isSafeInteger(release) || release < 0 || !['stable', 'insider'].includes(quality)) {
		throw Error('WSL requires a packaged RSCode desktop with a build commit.');
	}
}

function buildInfo(product, machine) {
	checkProduct(product);
	const { version, quality, release } = product;
	const arch = { x86_64: 'x64', aarch64: 'arm64' }[machine];
	if (!arch || typeof arch !== 'string') throw Error('Unsupported WSL architecture: ' + machine);
	const tag = version.replace(/-insider$/, '') + '.' + release;
	const file = 'rscode-reh-linux-' + arch + '-' + tag + '.tar.gz';
	const base = 'https://github.com/rokartur/rscode/releases/download/v' + tag + (quality === 'insider' ? '-insider' : '');
	return { file, url: base + '/' + file };
}

function checkServer(metadata, product) {
	const server = JSON.parse(metadata);
	if (server.serverApplicationName !== 'rscode-server' ||
		['commit', 'quality', 'release'].some(key => server[key] !== product[key])) {
		throw Error('The WSL server build does not match the desktop. Build both from the same commit.');
	}
}

async function archive(info, localDir) {
	if (localDir && !path.isAbsolute(localDir)) throw Error('RSCODE_WSL_SERVER_DIR must be an absolute path.');
	const bundled = path.join(__dirname, 'servers');
	if (!localDir && existsSync(path.join(bundled, info.file))) localDir = bundled;
	const load = async suffix => {
		if (localDir) return readFile(path.join(localDir, info.file + suffix));
		const response = await fetch(info.url + suffix, { signal: AbortSignal.timeout(120000) });
		if (!response.ok) throw Error('No matching WSL server (' + response.status + '). Build ' + info.file +
			' with port/tools/build/build-reh and set RSCODE_WSL_SERVER_DIR to its directory on Windows.');
		return Buffer.from(await response.arrayBuffer());
	};
	const digest = (await load('.sha256')).toString().trim().split(/\s+/)[0];
	const bytes = await load('');
	if (createHash('sha256').update(bytes).digest('hex') !== digest) throw Error('WSL server checksum mismatch.');
	return bytes;
}

// WSL localhost forwarding can lag behind the Linux listening message.
// The upstream agent exposes its commit at /version without a connection token.
async function waitForForwarding(port, commit) {
	for (let attempt = 0; attempt < 30; attempt++) {
		try {
			const reply = await fetch('http://127.0.0.1:' + port + '/version', {
				signal: AbortSignal.timeout(500), redirect: 'error',
			});
			if (reply.ok && (await reply.text()).trim() === commit) return;
		} catch { /* WSL has not yet forwarded the port. */ }
		await new Promise(resolve => setTimeout(resolve, 200));
	}
	throw Error('Cannot reach the matching WSL server. Check WSL localhost forwarding and restart the distribution.');
}

function launch(child, onExit, timeout = 60000) {
	const token = randomBytes(32).toString('hex');
	return new Promise((resolve, reject) => {
		let output = '';
		let ready = false;
		const timer = setTimeout(() => fail(Error('Timed out starting the WSL server.')), timeout);
		function fail(error) {
			clearTimeout(timer);
			child.stdin.destroy();
			reject(error);
		}
		child.once('error', fail);
		child.stdin.on('error', fail);
		child.once('close', code => {
			onExit();
			fail(Error('WSL server exited (' + code + '). Check the Linux server installation and its dependencies.'));
		});
		child.stderr.resume();
		child.stdout.on('data', chunk => {
			if (ready) return;
			output = (output + chunk).slice(-4096);
			const match = /Extension host agent listening on (\d+)\r?\n/.exec(output);
			if (!match) return;
			const port = Number(match[1]);
			if (!port || port > 65535) return fail(Error('Invalid WSL server port.'));
			clearTimeout(timer);
			ready = true;
			resolve({ port, token });
		});
		child.stdin.write(token + '\n');
	});
}

class Wsl {
	constructor(start = startWsl) {
		this.start = start;
		this.connections = new Map();
	}

	async list() {
		const names = distributions(await exec(this.start, ['--list', '--quiet']));
		if (!names.length) throw Error('No WSL distributions found. Install one with wsl.exe --install.');
		return names;
	}

	async folder(distro, value, mode = 'linux', list = false) {
		const output = await exec(this.start, shell(distro, folders, mode, value, list ? 'list' : 'check'));
		if (mode === 'windows') return output.toString().replace(/\r?\n$/, '');
		const [dir, ...entries] = output.toString().split('\0');
		if (!dir.startsWith('/')) throw Error('WSL returned an invalid directory.');
		return { dir, entries: entries.filter(Boolean) };
	}

	async resolve(name, product, localDir) {
		checkProduct(product);
		const build = [product.commit, product.quality, product.release].join('-');
		const key = name + '/' + build;
		const existing = this.connections.get(key);
		if (existing) return existing.ready;
		const session = { build, active: () => this.connections.get(key) === session };
		this.connections.set(key, session);
		const forget = () => { if (session.active()) this.connections.delete(key); };
		session.ready = this.connect(name, product, localDir, session, forget).catch(error => { forget(); throw error; });
		return session.ready;
	}

	async connect(name, product, localDir, session, forget) {
		const command = (action, ...args) => shell(name, server, action, session.build, ...args);
		const probe = (await exec(this.start, command('probe'))).toString();
		const info = buildInfo(product, probe.split('\n')[0].trim());
		const installed = probe.slice(probe.indexOf('\n') + 1).trim();
		if (installed) {
			checkServer(installed, product);
		} else {
			const bytes = await archive(info, localDir);
			const result = (await exec(this.start, command('install'), bytes, 120000)).toString();
			const stage = result.split('\n')[0].trim();
			if (!/^\.install\.[A-Za-z0-9]{8}$/.test(stage)) throw Error('Invalid WSL installation directory.');
			try {
				checkServer(result.slice(result.indexOf('\n') + 1), product);
			} catch (error) {
				await exec(this.start, command('discard', stage));
				throw error;
			}
			checkServer((await exec(this.start, command('publish', stage))).toString(), product);
		}
		if (!session.active()) throw Error('WSL connection cancelled.');
		session.child = this.start(command('start'));
		const endpoint = await launch(session.child, forget);
		try {
			await waitForForwarding(endpoint.port, product.commit);
			if (!session.active()) throw Error('WSL server stopped during startup.');
			return endpoint;
		} catch (error) {
			session.child.stdin.end();
			throw error;
		}
	}

	dispose() {
		for (const { child } of this.connections.values()) child?.stdin.end();
		this.connections.clear();
	}
}

module.exports = { Wsl, buildInfo, distributions, matchDistro };
