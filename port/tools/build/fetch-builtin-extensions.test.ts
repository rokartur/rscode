import { expect, test } from 'bun:test';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';

const missingTool = ['bash', 'jq', 'zip', 'unzip'].some(tool => !Bun.which(tool));

test.skipIf(missingTool)('retargeting a built-in cache fetches the same version for the new platform', () => {
	const root = mkdtempSync(join(tmpdir(), 'rscode-builtins-'));
	try {
		const checkout = join(root, 'checkout');
		const build = join(checkout, 'port/tools/build');
		const lib = join(checkout, 'port/tools/lib');
		const upstream = join(root, 'reference');
		const archives = join(root, 'archives');
		const extension = join(archives, 'extension');
		const bin = join(root, 'bin');
		const cache = join(root, 'shared cache');
		for (const dir of [build, lib, upstream, extension, bin]) mkdirSync(dir, { recursive: true });
		copyFileSync(join(import.meta.dir, 'fetch-builtin-extensions'), join(build, 'fetch-builtin-extensions'));
		copyFileSync(join(import.meta.dir, '../lib/vscode-src.sh'), join(lib, 'vscode-src.sh'));
		writeFileSync(join(upstream, 'product.json'), '{}');
		writeFileSync(join(checkout, 'port/product.json'), JSON.stringify({
			portBuiltInExtensions: [{ name: 'example.tombi', version: '1.0.0', activationEvents: ['onLanguage:toml'] }],
		}));
		writeFileSync(join(extension, 'package.json'), '{"version":"1.0.0"}');
		for (const platform of ['linux-x64', 'linux-arm64']) {
			writeFileSync(join(extension, 'platform'), platform);
			expect(Bun.spawnSync(['zip', '-q', '-r', platform + '.vsix', 'extension'], { cwd: archives }).exitCode).toBe(0);
		}
		// Only the registry is faked; the fetcher still downloads, unpacks, rewrites and reads on-disk manifests.
		writeFileSync(join(bin, 'curl'), `#!/bin/sh
set -eu
if [ "$1" = -sf ]; then
  printf '%s\\n' '{"downloads":{"linux-x64":"linux-x64","linux-arm64":"linux-arm64"}}'
else
  cp "$FIXTURE_ARCHIVES/$4.vsix" "$3"
  printf '%s\\n' "$4" >> "$FIXTURE_ARCHIVES/downloads"
fi
`, { mode: 0o755 });
		const run = (target: string) => {
			const result = Bun.spawnSync(['bash', join(build, 'fetch-builtin-extensions'), cache, target], {
				env: { ...process.env, VSCODE_SRC: upstream, FIXTURE_ARCHIVES: archives, PATH: bin + delimiter + process.env.PATH },
			});
			expect(result.stderr.toString()).toBe('');
			expect(result.exitCode).toBe(0);
			return readFileSync(join(cache, 'example.tombi/platform'), 'utf8');
		};
		expect(run('linux-x64')).toBe('linux-x64');
		expect(run('linux-arm64')).toBe('linux-arm64');
		expect(run('linux-arm64')).toBe('linux-arm64');
		expect(readFileSync(join(archives, 'downloads'), 'utf8')).toBe('linux-x64\nlinux-arm64\n');
		expect(JSON.parse(readFileSync(join(cache, 'example.tombi/package.json'), 'utf8')).activationEvents).toEqual(['onLanguage:toml']);
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});
