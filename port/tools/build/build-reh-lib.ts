// Shared helpers for port/tools/build/build-reh, build-reh-stamp.ts, and build-reh.test.ts.
import { createHash } from 'node:crypto';
import { createReadStream, readFileSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';

export type TargetArch = 'x64' | 'arm64';
export type BuildQuality = 'stable' | 'insider';

export interface RehProductStamp {
	commit: string;
	quality: BuildQuality;
	release: number;
	serverApplicationName: string;
	serverDataFolderName: string;
}

export const OPEN_VSX_GALLERY = {
	serviceUrl: 'https://open-vsx.org/vscode/gallery',
	itemUrl: 'https://open-vsx.org/vscode/item',
	resourceUrlTemplate: 'https://open-vsx.org/vscode/unpkg/{publisher}/{name}/{version}/{path}',
};

export function resolveTargetArch(requested: string | undefined, hostArch: string = process.arch): TargetArch {
	const value = requested?.trim();
	if (!value) {
		return hostArch === 'arm64' ? 'arm64' : 'x64';
	}
	if (value === 'x64' || value === 'arm64') {
		return value;
	}
	throw new Error(`build-reh: unsupported TARGET_ARCH "${value}" (expected "x64" or "arm64")`);
}

export function validateCommit(commit: string): string {
	const trimmed = commit.trim();
	if (!/^[0-9a-f]{7,40}$/i.test(trimmed)) {
		throw new Error(`build-reh: invalid commit "${commit}" (expected 7–40 hex characters matching desktop product.json)`);
	}
	return trimmed.toLowerCase();
}

export function validateQuality(quality: string | undefined, prerelease: boolean): BuildQuality {
	const value = quality?.trim() || (prerelease ? 'insider' : 'stable');
	if (value === 'stable' || value === 'insider') {
		return value;
	}
	throw new Error(`build-reh: invalid quality "${value}" (expected "stable" or "insider")`);
}

export function validatePlatform(platform: NodeJS.Platform = process.platform): 'linux' | 'darwin' {
	if (platform === 'linux' || platform === 'darwin') {
		return platform;
	}
	if (platform === 'win32') {
		throw new Error(
			'build-reh runs on Linux or macOS, not directly on Windows.\n' +
			'Use the Docker helper script to build Linux x64 and ARM64 REH tarballs:\n' +
			'  pwsh port/tools/build/build-reh-docker.ps1 -Arch both\n' +
			'Or run inside WSL2 (Ubuntu-24.04) with Linux Node 24, Bun, and build tools:\n' +
			'  TARGET_ARCH=x64 bun port/tools/build/build-reh\n' +
			'  TARGET_ARCH=arm64 bun port/tools/build/build-reh'
		);
	}
	throw new Error(`build-reh: unsupported host platform "${platform}" (expected "linux" or "darwin")`);
}

export function sysrootConfigForArch(arch: TargetArch): { sysrootArch: 'amd64' | 'arm64'; triple: string } {
	return arch === 'x64'
		? { sysrootArch: 'amd64', triple: 'x86_64-linux-gnu' }
		: { sysrootArch: 'arm64', triple: 'aarch64-linux-gnu' };
}

export function rehArchiveName(os: 'linux' | 'darwin', arch: TargetArch, displayVersionStr: string): string {
	const clean = displayVersionStr.replace(/-insider$/, '');
	return `rscode-reh-${os}-${arch}-${clean}.tar.gz`;
}

export function readRemovedBuiltins(repoRoot: string): string[] {
	const scanPath = join(repoRoot, 'native/crates/exthost/src/scan.rs');
	const scanSource = readFileSync(scanPath, 'utf8');
	const matches = [...scanSource.matchAll(/REMOVED_BUILTINS:\s*\[&str;\s*\d+\]\s*=\s*\[([^\]]*)\]/g)];
	return matches.flatMap(match => [...match[1].matchAll(/"([^"]+)"/g)].map(entry => entry[1]));
}

export function applyServerProductStamp<T extends Record<string, unknown>>(productJson: T, stamp: RehProductStamp): T & RehProductStamp {
	return {
		...productJson,
		commit: stamp.commit,
		quality: stamp.quality,
		release: stamp.release,
		serverApplicationName: stamp.serverApplicationName,
		serverDataFolderName: stamp.serverDataFolderName,
		extensionsGallery: OPEN_VSX_GALLERY,
	};
}

export function verifyServerProductStamp(productJson: Record<string, unknown>, expected: RehProductStamp): void {
	const mismatches: string[] = [];
	for (const key of ['commit', 'quality', 'release', 'serverApplicationName', 'serverDataFolderName'] as const) {
		if (productJson[key] !== expected[key]) {
			mismatches.push(`${key}: got ${JSON.stringify(productJson[key])}, expected ${JSON.stringify(expected[key])}`);
		}
	}
	if (mismatches.length) {
		throw new Error(`build-reh: server product.json stamp mismatch: ${mismatches.join('; ')}`);
	}
}

export function archiveRoot(entries: string[]) {
	const normalized = entries
		.map(entry => entry.trim().replace(/^\.\//, ''))
		.filter(Boolean);
	if (!normalized.length) {
		throw new Error('build-reh: archive is empty');
	}
	const topDirs = new Set(normalized.map(entry => entry.split('/')[0]).filter(Boolean));
	if (topDirs.size !== 1) {
		throw new Error(`build-reh: archive must have a single top-level directory, found: ${[...topDirs].join(', ')}`);
	}
	const [topDir] = [...topDirs];
	if (topDir === '..' || topDir.startsWith('-')) throw new Error('build-reh: invalid archive root');
	return { topDir, normalized };
}

export function verifyTarballLayoutEntries(
	entries: string[],
	serverApplicationName: string,
	removedBuiltins: string[],
): { topDir: string } {
	const { topDir, normalized } = archiveRoot(entries);
	const entrySet = new Set(normalized.map(entry => entry.replace(/\/$/, '')));
	const required = [`${topDir}/bin/${serverApplicationName}`, `${topDir}/product.json`, `${topDir}/package.json`];
	for (const path of required) {
		if (!entrySet.has(path)) {
			throw new Error(`build-reh: archive missing required entry ${path}`);
		}
	}
	const extensions = new Set(
		normalized
			.map(entry => entry.split('/'))
			.filter(parts => parts[0] === topDir && parts[1] === 'extensions' && parts[2])
			.map(parts => parts[2]),
	);
	const shippedRemoved = removedBuiltins.filter(name => extensions.has(name));
	if (shippedRemoved.length) {
		throw new Error(`build-reh: archive contains removed built-in extensions: ${shippedRemoved.join(', ')}`);
	}
	if (!extensions.has('git')) {
		throw new Error('build-reh: archive is missing required built-in extension "git"');
	}
	return { topDir };
}

export async function writeSha256File(archivePath: string): Promise<{ checksum: string; checksumPath: string }> {
	const hash = createHash('sha256');
	await new Promise<void>((resolve, reject) => {
		const stream = createReadStream(archivePath);
		stream.on('data', chunk => hash.update(chunk));
		stream.on('error', reject);
		stream.on('end', resolve);
	});
	const checksum = hash.digest('hex');
	const checksumPath = `${archivePath}.sha256`;
	writeFileSync(checksumPath, `${checksum}  ${basename(archivePath)}\n`, 'utf8');
	return { checksum, checksumPath };
}
