#!/usr/bin/env bun
// Fast commit restamper for an existing REH .tar.gz archive.
// Updates <top>/product.json's "commit" (and optionally "release") without rebuilding gulp/native modules,
// verifies the tarball layout contract, and rewrites <archive>.sha256.
//   bun port/tools/build/build-reh-stamp.ts <archive.tar.gz> <commit-sha> [--quality stable|insider] [--release <n>]
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import {
	applyServerProductStamp,
	archiveRoot,
	readRemovedBuiltins,
	validateCommit,
	validateQuality,
	verifyServerProductStamp,
	verifyTarballLayoutEntries,
	writeSha256File,
} from './build-reh-lib.ts';

const args = process.argv.slice(2);
if (args.length < 2 || args.includes('-h') || args.includes('--help')) {
	console.log('Usage: bun port/tools/build/build-reh-stamp.ts <archive.tar.gz> <commit-sha> [--quality stable|insider] [--release <n>]');
	process.exit(args.includes('-h') || args.includes('--help') ? 0 : 2);
}

const archivePath = resolve(args[0]);
const commit = validateCommit(args[1]);
let qualityOverride: string | undefined;
let releaseOverride: number | undefined;
for (let i = 2; i < args.length; i++) {
	if (args[i] === '--quality' && args[i + 1]) {
		qualityOverride = args[++i];
	} else if (args[i] === '--release' && args[i + 1]) {
		releaseOverride = Number(args[++i]);
		if (!Number.isInteger(releaseOverride) || releaseOverride < 0) {
			throw new Error(`build-reh-stamp: invalid --release value`);
		}
	} else {
		console.error(`build-reh-stamp: unknown option ${args[i]}`);
		process.exit(2);
	}
}

if (!existsSync(archivePath)) {
	throw new Error(`build-reh-stamp: archive not found: ${archivePath}`);
}

const root = join(import.meta.dir, '../../..');
const removedBuiltins = readRemovedBuiltins(root);
const work = mkdtempSync(join(tmpdir(), 'build-reh-stamp-'));
try {
	const entries = (await Bun.$`tar -tzf ${archivePath}`.text()).split('\n').filter(Boolean);
	const { topDir } = archiveRoot(entries);

	await Bun.$`tar -xzf ${archivePath} -C ${work}`;
	const productPath = join(work, topDir, 'product.json');
	const current = JSON.parse(readFileSync(productPath, 'utf8'));
	const serverApplicationName = current.serverApplicationName ?? 'rscode-server';
	verifyTarballLayoutEntries(entries, serverApplicationName, removedBuiltins);
	const quality = validateQuality(current.quality, false);
	if (qualityOverride !== undefined && validateQuality(qualityOverride, false) !== quality) {
		throw new Error('build-reh-stamp: changing quality requires rebuilding the server');
	}
	const { version } = JSON.parse(readFileSync(join(work, topDir, 'package.json'), 'utf8'));
	if (typeof version !== 'string' || version.endsWith('-insider') !== (quality === 'insider')) {
		throw new Error('build-reh-stamp: package.json version does not match the server quality');
	}
	const stamp = {
		commit,
		quality,
		release: releaseOverride ?? Number(current.release),
		serverApplicationName,
		serverDataFolderName: String(current.serverDataFolderName ?? '.rscode-server'),
	};
	const updated = applyServerProductStamp(current, stamp);
	writeFileSync(productPath, JSON.stringify(updated, null, '\t'));
	verifyServerProductStamp(JSON.parse(readFileSync(productPath, 'utf8')), stamp);

	const nextEntries = (await Bun.$`tar -C ${work} -czf ${archivePath}.tmp ${topDir}`.quiet()).exitCode === 0
		? (await Bun.$`tar -tzf ${archivePath}.tmp`.text()).split('\n').filter(Boolean)
		: [];
	verifyTarballLayoutEntries(nextEntries, stamp.serverApplicationName, removedBuiltins);
	await Bun.$`mv -f ${archivePath}.tmp ${archivePath}`;

	const packedProduct = JSON.parse(await Bun.$`tar -xOzf ${archivePath} ${topDir}/product.json`.text());
	verifyServerProductStamp(packedProduct, stamp);
	const { checksum, checksumPath } = await writeSha256File(archivePath);
	console.log(`build-reh-stamp: ${archivePath} -> commit=${commit} quality=${stamp.quality} release=${stamp.release} sha256=${checksum} (${checksumPath})`);
} finally {
	rmSync(work, { recursive: true, force: true });
}
