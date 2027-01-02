const childProcess = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs/promises');
const path = require('node:path');
const { promisify } = require('node:util');

const run = promisify(childProcess.execFile);
const version = '0.10.1';
const executable = name => process.platform === 'win32' ? `${name}.exe` : name;
// The digests GitHub lists for the assets of the v0.10.1 release. Take the new ones from there with each version.
const archives = {
	'darwin-arm64': { target: 'aarch64-apple-darwin', sha256: 'affc8917d5bb6f44805c2e964ad07cf7e0799ecfaa7686f7a5cea9efa00bc575' },
	'darwin-x64': { target: 'x86_64-apple-darwin', sha256: '900c0c95bb2cf0a65102beb09031496e3ed2d31b85dbbe3ef8cae5ffbe493a07' },
	'linux-x64': { target: 'x86_64-unknown-linux-gnu', sha256: '2a2f386c10348e365df484d5c66d084813e7dbf8ab4e9eb7a7cc0bb0acf2f8f8' },
};

/** The release archive for a platform, undefined where asm-lsp publishes no binary (Windows, Linux on arm64). */
function release(platform, arch) {
	const archive = archives[`${platform}-${arch}`];
	return archive && { sha256: archive.sha256, url: `https://github.com/bergercookie/asm-lsp/releases/download/v${version}/asm-lsp-${archive.target}.tar.gz` };
}

const installedServer = folder => path.join(folder, executable(`asm-lsp-${version}`));

async function findServer(configured, searchPath, folder) {
	if (configured) {
		return configured;
	}
	const server = installedServer(folder);
	return await findOnPath('asm-lsp', searchPath) ?? (await isExecutable(server) ? server : undefined);
}

async function findOnPath(name, searchPath) {
	for (const dir of searchPath.split(path.delimiter).filter(path.isAbsolute)) {
		const candidate = path.join(dir, executable(name));
		if (await isExecutable(candidate)) {
			return candidate;
		}
	}
	return undefined;
}

async function isExecutable(file) {
	try {
		await fs.access(file, fs.constants.X_OK);
		return (await fs.stat(file)).isFile();
	} catch {
		return false;
	}
}

/** `make` puts the server in the folder it gets and returns its path. The rename means a failed install leaves no server behind. */
async function install(folder, make) {
	await fs.mkdir(folder, { recursive: true });
	const staging = await fs.mkdtemp(path.join(folder, 'install-'));
	try {
		await fs.rename(await make(staging), installedServer(folder));
	} finally {
		await fs.rm(staging, { force: true, recursive: true });
	}
	return installedServer(folder);
}

const download = ({ sha256, url }) => async staging => {
	const response = await fetch(url);
	if (!response.ok) {
		throw new Error(`${url} answered ${response.status}`);
	}
	const archive = Buffer.from(await response.arrayBuffer());
	const digest = crypto.createHash('sha256').update(archive).digest('hex');
	if (digest !== sha256) {
		throw new Error(`${url} has the checksum ${digest}, not ${sha256}`);
	}
	await fs.writeFile(path.join(staging, 'asm-lsp.tar.gz'), archive);
	await run('tar', ['-xzf', 'asm-lsp.tar.gz'], { cwd: staging });
	return path.join(staging, 'asm-lsp');
};

const build = cargo => async staging => {
	await run(cargo, ['install', 'asm-lsp', '--version', version, '--locked', '--quiet', '--root', staging], { cwd: staging });
	return path.join(staging, 'bin', executable('asm-lsp'));
};

module.exports = { build, download, findOnPath, findServer, install, release };
