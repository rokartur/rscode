import { afterEach, beforeEach, expect, spyOn, test } from 'bun:test';
import { createHash } from 'node:crypto';
import { chmod, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';
import { build, download, findOnPath, findServer, install, release } from './lib.js';

const unix = process.platform !== 'win32';
const name = unix ? 'asm-lsp' : 'asm-lsp.exe';
let root: string;

beforeEach(async () => {
	root = await mkdtemp(join(tmpdir(), 'asm-lsp-'));
});
afterEach(() => rm(root, { force: true, recursive: true }));

async function executable(dir: string, file = name) {
	await mkdir(dir, { recursive: true });
	await writeFile(join(dir, file), '#!/bin/sh\n');
	await chmod(join(dir, file), 0o755);
	return join(dir, file);
}

test('the setting wins over the PATH, and the PATH over the installed server', async () => {
	const folder = join(root, 'storage');
	expect(await findServer('', join(root, 'bin'), folder)).toBeUndefined();
	const installed = await executable(folder, unix ? 'asm-lsp-0.10.1' : 'asm-lsp-0.10.1.exe');
	expect(await findServer('', join(root, 'bin'), folder)).toBe(installed);
	const onPath = await executable(join(root, 'bin'));
	expect(await findServer('', ['', '.', join(root, 'bin')].join(delimiter), folder)).toBe(onPath);
	expect(await findServer('/opt/asm-lsp', join(root, 'bin'), folder)).toBe('/opt/asm-lsp');
});

test.if(unix)('a folder and a file that does not run are not the server', async () => {
	await mkdir(join(root, 'dir', name), { recursive: true });
	await mkdir(join(root, 'plain'));
	await writeFile(join(root, 'plain', name), '');
	expect(await findServer('', [join(root, 'dir'), join(root, 'plain')].join(delimiter), root)).toBeUndefined();
});

test('only the platforms asm-lsp publishes a binary for have a release', () => {
	expect(release('darwin', 'arm64')?.url).toBe('https://github.com/bergercookie/asm-lsp/releases/download/v0.10.1/asm-lsp-aarch64-apple-darwin.tar.gz');
	expect(release('linux', 'arm64')).toBeUndefined();
	expect(release('win32', 'x64')).toBeUndefined();
});

test.if(unix)('an install checks the archive and leaves only the server', async () => {
	await executable(root);
	Bun.spawnSync(['tar', '-czf', 'asm.tgz', name], { cwd: root });
	const archive = await readFile(join(root, 'asm.tgz'));
	const fetched = spyOn(globalThis, 'fetch').mockImplementation((async () => new Response(archive)) as unknown as typeof fetch);
	const folder = join(root, 'storage');
	try {
		await expect(install(folder, download({ sha256: '0'.repeat(64), url: 'https://example.org/asm.tgz' }))).rejects.toThrow('checksum');
		expect(await findServer('', '', folder)).toBeUndefined();
		const server = await install(folder, download({ sha256: createHash('sha256').update(archive).digest('hex'), url: 'https://example.org/asm.tgz' }));
		expect(await findServer('', '', folder)).toBe(server);
		expect(await readdir(folder)).toEqual(['asm-lsp-0.10.1']);
	} finally {
		fetched.mockRestore();
	}
});

test.if(unix)('without a release the server is built with the cargo on the PATH', async () => {
	const bin = join(root, 'bin');
	const cargo = await executable(bin, 'cargo');
	expect(await findOnPath('cargo', bin)).toBe(cargo);
	const folder = join(root, 'storage');
	await writeFile(cargo, '#!/bin/sh\necho "no linker" >&2\nexit 1\n');
	await expect(install(folder, build(cargo))).rejects.toThrow('no linker');
	expect(await readdir(folder)).toEqual([]);
	await writeFile(cargo, '#!/bin/sh\n[ "$1 $2 $3 $4 $5" = "install asm-lsp --version 0.10.1 --locked" ] || exit 1\nfor root; do :; done\nmkdir "$root/bin" && cp "$0" "$root/bin/asm-lsp"\n');
	expect(await install(folder, build(cargo))).toBe(join(folder, 'asm-lsp-0.10.1'));
	expect(await findServer('', '', folder)).toBe(join(folder, 'asm-lsp-0.10.1'));
});
