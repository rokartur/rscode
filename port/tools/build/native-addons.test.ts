import { expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

// Bun ends the process when zeromq opens its first socket (rscode#1530). The host refuses to load it, so an extension
// gets an error it can handle, as Jupyter does.
test.skipIf(process.platform === 'win32')('the Bun host refuses the zeromq addons and loads others', () => {
	const temp = realpathSync(tmpdir());
	const root = mkdtempSync(join(temp, 'rscode-native-addons-'));
	try {
		const applied = Bun.spawnSync(['git', 'apply', join(import.meta.dir, '../../patches/src-bunNativeAddons.patch')], { cwd: root });
		expect(applied.exitCode).toBe(0);
		for (const name of ['zeromq', 'zeromqold', 'other']) {
			const folder = join(root, 'node_modules', name);
			mkdirSync(folder, { recursive: true });
			// No real addon: a load that is not refused fails in the system's loader.
			writeFileSync(join(folder, 'addon.node'), 'not an addon');
			writeFileSync(join(folder, 'index.js'), "module.exports = require('./addon.node');");
		}
		writeFileSync(join(root, 'main.cjs'), `require('./src/vs/base/node/bunNativeAddons.ts');
for (const name of ['zeromq', 'zeromqold', 'other']) {
	try { require(name); } catch (error) { console.log(name, /cannot run .*uv_poll_init_socket/.test(error.message)); }
}`);
		const result = Bun.spawnSync([process.execPath, '--no-env-file', join(root, 'main.cjs')], { cwd: root });
		expect(result.stderr.toString()).toBe('');
		expect(result.stdout.toString().trim().split('\n')).toEqual(['zeromq true', 'zeromqold true', 'other false']);
	} finally {
		if (dirname(realpathSync(root)) === temp) {
			rmSync(root, { recursive: true });
		}
	}
});
