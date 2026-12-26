import { copyFileSync, existsSync, mkdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { rehArchiveName, writeSha256File } from '../build/build-reh-lib.ts';

// Only include the expected server archives. The build output directory may also contain other release files.
export async function bundleWslServers(source: string, app: string, version: string) {
	const target = join(app, 'extensions/wsl/servers');
	let count = 0;
	for (const arch of ['x64', 'arm64'] as const) {
		const name = rehArchiveName('linux', arch, version);
		const file = join(source, name);
		if (!existsSync(file)) continue;
		const expected = readFileSync(file + '.sha256', 'utf8').trim().split(/\s+/)[0];
		mkdirSync(target, { recursive: true });
		const dest = join(target, name);
		copyFileSync(file, dest);
		if ((await writeSha256File(dest)).checksum !== expected) throw Error('WSL server checksum mismatch for ' + name);
		count++;
	}
	if (!count) throw Error('No matching WSL server archives in ' + source);
}
