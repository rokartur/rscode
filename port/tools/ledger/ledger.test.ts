import { expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readLedger } from './ledger.ts';

for (const eol of ['\n', '\r\n']) {
	test('readLedger strips ' + (eol === '\n' ? 'LF' : 'CRLF') + ' from work and unit rows', () => {
		const root = mkdtempSync(join(tmpdir(), 'ledger-test-'));
		try {
			mkdirSync(join(root, 'port/ledger/units'), { recursive: true });
			const table = (row: string) => ['| name | status |', '|---|---|', row, ''].join(eol);
			writeFileSync(join(root, 'port/ledger.md'), table('| task | open |'));
			writeFileSync(join(root, 'port/ledger/done.md'), table('| closed task | done |'));
			writeFileSync(join(root, 'port/ledger/units/base.md'), table('| base | verified |'));
			expect(readLedger(root)).toEqual({
				openWork: ['| task | open |'],
				doneWork: ['| closed task | done |'],
				units: ['| base | verified |'],
			});
		} finally {
			rmSync(root, { recursive: true });
		}
	});
}
