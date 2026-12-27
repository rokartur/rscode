import { expect, test } from 'bun:test';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import {
	applyServerProductStamp,
	readRemovedBuiltins,
	rehArchiveName,
	resolveTargetArch,
	sysrootConfigForArch,
	validateCommit,
	validatePlatform,
	validateQuality,
	verifyServerProductStamp,
	verifyTarballLayoutEntries,
	writeSha256File,
} from './build-reh-lib.ts';

const repoRoot = join(import.meta.dir, '../../..');
const portProduct = JSON.parse(readFileSync(join(repoRoot, 'port/product.json'), 'utf8'));

// open-remote-ssh downloads the server of the app's `vscode.version` (3-part semver), so build-reh
// refuses any VERSION other than the VS Code tree's version before starting a build.
test('a VERSION other than the app version is refused dynamically', () => {
	const target = mkdtempSync(join(tmpdir(), 'build-reh-test-'));
	try {
		const fakeTreeVersion = '9.88.7';
		const wrongVersion = '9.87.6';
		writeFileSync(join(target, 'package.json'), JSON.stringify({ version: fakeTreeVersion }));
		const run = Bun.spawnSync([process.execPath, join(import.meta.dir, 'build-reh')], {
			env: { PATH: dirname(process.execPath), CARGO_TARGET_DIR: target, VSCODE_SRC: target, VERSION: wrongVersion },
		});
		expect(run.stderr.toString()).toContain(`VERSION ${wrongVersion} is not the app's vscode.version ${fakeTreeVersion}`);
		expect(run.exitCode).toBe(2);
	} finally {
		rmSync(target, { recursive: true, force: true });
	}
});

test('TARGET_ARCH accepts x64 and arm64 and rejects invalid values', () => {
	expect(resolveTargetArch('x64', 'arm64')).toBe('x64');
	expect(resolveTargetArch('arm64', 'x64')).toBe('arm64');
	expect(resolveTargetArch(undefined, 'arm64')).toBe('arm64');
	expect(resolveTargetArch(undefined, 'x64')).toBe('x64');
	expect(() => resolveTargetArch('riscv64', 'x64')).toThrow(/unsupported TARGET_ARCH/);

	expect(sysrootConfigForArch('x64')).toEqual({ sysrootArch: 'amd64', triple: 'x86_64-linux-gnu' });
	expect(sysrootConfigForArch('arm64')).toEqual({ sysrootArch: 'arm64', triple: 'aarch64-linux-gnu' });

	const target = mkdtempSync(join(tmpdir(), 'build-reh-arch-'));
	try {
		writeFileSync(join(target, 'package.json'), JSON.stringify({ version: '1.2.3' }));
		const run = Bun.spawnSync([process.execPath, join(import.meta.dir, 'build-reh')], {
			env: { PATH: dirname(process.execPath), CARGO_TARGET_DIR: target, VSCODE_SRC: target, TARGET_ARCH: 'mips64' },
		});
		expect(run.stderr.toString()).toContain('unsupported TARGET_ARCH "mips64"');
		expect(run.exitCode).toBe(2);
	} finally {
		rmSync(target, { recursive: true, force: true });
	}
});

test('Windows guard fails with actionable Docker/WSL2 instructions', () => {
	expect(() => validatePlatform('win32')).toThrow(/build-reh-docker\.ps1/);
	expect(() => validatePlatform('win32')).toThrow(/WSL2/);
	expect(validatePlatform('linux')).toBe('linux');
	expect(validatePlatform('darwin')).toBe('darwin');

	if (process.platform === 'win32') {
		const target = mkdtempSync(join(tmpdir(), 'build-reh-win-'));
		try {
			writeFileSync(join(target, 'package.json'), JSON.stringify({ version: '1.2.3' }));
			const run = Bun.spawnSync([process.execPath, join(import.meta.dir, 'build-reh')], {
				env: { PATH: dirname(process.execPath), CARGO_TARGET_DIR: target, VSCODE_SRC: target, TARGET_ARCH: 'x64' },
			});
			expect(run.exitCode).toBe(1);
			const stderr = run.stderr.toString();
			expect(stderr).toContain('build-reh-docker.ps1');
			expect(stderr).toContain('WSL2');
		} finally {
			rmSync(target, { recursive: true, force: true });
		}
	}
});

test('archive naming follows serverDownloadUrlTemplate for both architectures and qualities', () => {
	const release = portProduct.release;
	expect(rehArchiveName('linux', 'x64', `1.151.0.${release}`)).toBe(`rscode-reh-linux-x64-1.151.0.${release}.tar.gz`);
	expect(rehArchiveName('linux', 'arm64', `1.151.0.${release}`)).toBe(`rscode-reh-linux-arm64-1.151.0.${release}.tar.gz`);
	expect(rehArchiveName('linux', 'x64', `1.151.0.${release}-insider`)).toBe(`rscode-reh-linux-x64-1.151.0.${release}.tar.gz`);
});

test('product.json stamping sets and verifies commit, quality, release, and server keys', () => {
	const commit = validateCommit('Fe776D60824291F2256F6FED7476B6682165ED00');
	expect(commit).toBe('fe776d60824291f2256f6fed7476b6682165ed00');
	expect(() => validateCommit('not-a-sha')).toThrow(/invalid commit/);
	expect(() => validateCommit('abc123')).toThrow(/invalid commit/);

	expect(validateQuality(undefined, false)).toBe('stable');
	expect(validateQuality(undefined, true)).toBe('insider');
	expect(validateQuality('insider', false)).toBe('insider');
	expect(() => validateQuality('nightly', false)).toThrow(/invalid quality/);

	const stamp = {
		commit,
		quality: 'stable' as const,
		release: Number(portProduct.release),
		serverApplicationName: 'rscode-server',
		serverDataFolderName: '.rscode-server',
	};
	const stamped = applyServerProductStamp({ nameShort: 'Code' }, stamp);
	expect(() => verifyServerProductStamp(stamped, stamp)).not.toThrow();
	expect(stamped.extensionsGallery.serviceUrl).toBe('https://open-vsx.org/vscode/gallery');
	expect(() => verifyServerProductStamp({ ...stamped, commit: 'deadbeef' }, stamp)).toThrow(/commit/);
});

test('tarball layout contract enforces single top dir, launcher, product.json, git, and removed builtins', () => {
	const removed = readRemovedBuiltins(repoRoot);
	expect(removed).toContain('github-authentication');

	const valid = [
		'vscode-reh-linux-x64/',
		'vscode-reh-linux-x64/bin/rscode-server',
		'vscode-reh-linux-x64/product.json',
		'vscode-reh-linux-x64/package.json',
		'vscode-reh-linux-x64/extensions/git/package.json',
	];
	expect(verifyTarballLayoutEntries(valid, 'rscode-server', removed)).toEqual({ topDir: 'vscode-reh-linux-x64' });

	expect(() => verifyTarballLayoutEntries([...valid, 'other-top/file'], 'rscode-server', removed)).toThrow(/single top-level/);
	expect(() => verifyTarballLayoutEntries(valid.filter(e => !e.includes('bin/')), 'rscode-server', removed)).toThrow(/rscode-server/);
	expect(() => verifyTarballLayoutEntries(valid.filter(e => !e.includes('product.json')), 'rscode-server', removed)).toThrow(/product\.json/);
	expect(() => verifyTarballLayoutEntries([...valid, 'vscode-reh-linux-x64/extensions/github-authentication/package.json'], 'rscode-server', removed)).toThrow(/removed built-in/);
	expect(() => verifyTarballLayoutEntries(valid.filter(e => !e.includes('extensions/git')), 'rscode-server', removed)).toThrow(/git/);
});

test('writeSha256File writes standard sha256sum format alongside archive', async () => {
	const dir = mkdtempSync(join(tmpdir(), 'build-reh-sha-'));
	try {
		const archive = join(dir, 'rscode-reh-linux-x64-1.151.0.5.tar.gz');
		writeFileSync(archive, 'hello reh');
		const { checksum, checksumPath } = await writeSha256File(archive);
		expect(checksum).toMatch(/^[0-9a-f]{64}$/);
		expect(checksumPath).toBe(`${archive}.sha256`);
		expect(readFileSync(checksumPath, 'utf8')).toBe(`${checksum}  rscode-reh-linux-x64-1.151.0.5.tar.gz\n`);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});

for (const launcher of ['custom-server', 'rscode-server']) {
	test.skipIf(process.platform === 'win32')(`restamp preserves ${launcher} and rejects changes of quality`, async () => {
		const dir = mkdtempSync(join(tmpdir(), 'reh-stamp-'));
		try {
			const archive = join(dir, 'server.tar.gz');
			const stamp = join(import.meta.dir, 'build-reh-stamp.ts');
			await Bun.$`mkdir -p ${dir}/server/bin ${dir}/server/extensions/git`;
			writeFileSync(join(dir, 'server/bin', launcher), '');
			writeFileSync(join(dir, 'server/package.json'), JSON.stringify({ version: '1.151.0' }));
			writeFileSync(join(dir, 'server/product.json'), JSON.stringify({ quality: 'stable', release: 1, serverApplicationName: launcher }));
			await Bun.$`tar -C ${dir} -czf ${archive} server`;
			await Bun.$`${process.execPath} ${stamp} ${archive} deadbeef`.quiet();
			const product = JSON.parse(await Bun.$`tar -xOzf ${archive} server/product.json`.text());
			expect(product).toMatchObject({ commit: 'deadbeef', serverApplicationName: launcher });
			const before = readFileSync(archive);
			const result = await Bun.$`${process.execPath} ${stamp} ${archive} deadbeef --quality insider`.quiet().nothrow();
			expect(result.exitCode).not.toBe(0);
			expect(readFileSync(archive)).toEqual(before);
		} finally {
			rmSync(dir, { recursive: true, force: true });
		}
	});
}

test.skipIf(process.platform !== 'linux')('verification rejects a truncated ELF native module', async () => {
	const dir = mkdtempSync(join(tmpdir(), 'reh-verify-'));
	try {
		const archive = join(dir, 'server.tar.gz');
		const verify = join(import.meta.dir, 'build-reh-verify.sh');
		await Bun.$`mkdir -p ${dir}/server/bin ${dir}/server/extensions/git`;
		await Bun.$`ln -s ${Bun.which('node')!} ${dir}/server/node`;
		writeFileSync(join(dir, 'server/bin/rscode-server'), '#!/bin/sh\necho --start-server\n', { mode: 0o755 });
		writeFileSync(join(dir, 'server/product.json'), JSON.stringify({
			commit: 'deadbeef', quality: 'stable', release: 1, serverApplicationName: 'rscode-server', serverDataFolderName: '.rscode-server',
		}));
		writeFileSync(join(dir, 'server/broken.node'), '\x7fELF');
		await Bun.$`tar -C ${dir} -czf ${archive} server`;
		const run = await Bun.$`bash ${verify} ${archive}`.quiet().nothrow();
		expect(run.exitCode).not.toBe(0);
		expect(run.stderr.toString()).toContain('broken.node');
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});
