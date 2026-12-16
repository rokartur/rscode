import { expect, test } from 'bun:test';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { vscodeSrc } from './vscode-src.ts';

// open-remote-ssh downloads the server of the app's `vscode.version` (main.rs `version_for_quality`), so build-reh
// refuses to name one of another version, before it builds anything.
test('a VERSION other than the app version is refused', () => {
	// A target dir of its own and a PATH with bun only: were the version let through, the build stops at its rsync.
	const treeVersion = JSON.parse(readFileSync(join(vscodeSrc, 'package.json'), 'utf8')).version;
	const target = mkdtempSync(join(tmpdir(), 'build-reh-test-'));
	const run = Bun.spawnSync([process.execPath, join(import.meta.dir, 'build-reh')], { env: { HOME: target, PATH: dirname(process.execPath), CARGO_TARGET_DIR: target, VERSION: '0.0.1' } });
	rmSync(target, { recursive: true });
	expect(run.stderr.toString()).toContain(`VERSION 0.0.1 is not the app's vscode.version ${treeVersion}`);
	expect(run.exitCode).toBe(2);
});
