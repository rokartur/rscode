import { expect, test } from 'bun:test';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { render } from './release-notes.ts';

const template = readFileSync(new URL('../../../.github/RELEASE_TEMPLATE.md', import.meta.url), 'utf8');
const draft = template.replace(/\{\{(?!channel|version|upstream|previous|release|assets|compare|chart)[^{}]+\}\}/g, 'example')
	.replaceAll('| | | | | |', '| 1 | 2 | 4 | 3 | 2.5 |').replace('| | | - | - | - |', '| 1 | 2 | - | - | - |');
const tag = 'v1.151.0.1';
const previous = 'v1.150.0.1';

test('the chart reads its metrics from a CRLF release template on disk', async () => {
	// Metrics are read at module load, before render normalizes the draft.
	const root = mkdtempSync(join(tmpdir(), 'release-notes-'));
	try {
		const dir = join(root, 'port/tools/release');
		mkdirSync(dir, { recursive: true });
		mkdirSync(join(root, '.github'));
		writeFileSync(join(root, '.github/RELEASE_TEMPLATE.md'), template.replace(/\r?\n/g, '\r\n'));
		const script = join(dir, 'release-notes.ts');
		copyFileSync(join(import.meta.dir, 'release-notes.ts'), script);
		const fresh = await import(pathToFileURL(script).href);
		expect(fresh.render(draft, tag, previous).svg).toContain('First window (s) in that order: 1, 2, 4, 3, 2.5');
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});

test('the chart and full table use the same medians, with an independent scale for each panel', () => {
	const { notes, svg } = render(draft.replace('1 | 2 | 4 | 3 | 2.5', '0 | 0 | 0 | 0 | 0'), tag, previous);
	expect(notes).toContain('_ · Stable · Based on VS Code 1.151.0\n');
	expect(notes).toContain('/compare/v1.150.0.1...v1.151.0.1');
	expect(notes).toContain('/port/results/releases/v1.151.0.1.svg');
	expect(notes).toContain('| First window (s) | 0 | 0 | 0 | 0 | 0 |');
	expect(svg).toContain('width="0.00"');
	expect(svg).toContain('width="43.00"');
	expect(svg).toContain('>1 MiB</text>');
	expect(svg.match(/>Winc<\/text>/g)).toHaveLength(4);
	expect(svg.match(/>Wu<\/text>/g)).toHaveLength(4);
	expect(svg).toContain('>2.5 MiB</text>');
	expect(svg).not.toContain('NaN');
});

test('a historical three-editor release draft still renders its three measured series', () => {
	const [intro, benchmark] = draft.split(/## Benchmark\r?\n/);
	const historical = benchmark.replace(/^\|.*$/gm, row => row.split('|').slice(0, 5).join('|') + '|');
	const { svg } = render(intro + '## Benchmark\n' + historical, tag, previous);
	expect(svg).toContain('compared with VS Code and Zed</title>');
	expect(svg).not.toContain('Winc');
	expect(svg).not.toContain('Wu');
});

test('downloads name the release and the comparison uses the published baseline', () => {
	const { notes } = render(draft, 'v1.151.0.3', 'v1.151.0.1');
	expect(notes).toContain('[All changes since 1.151.0.1]');
	expect(notes).toContain('/compare/v1.151.0.1...v1.151.0.3');
	expect(notes).toContain('/download/v1.151.0.3/RSCode-1.151.0.3-win32-x64.zip');
	expect(notes).toContain('/download/v1.151.0.3/RSCodeSystemSetup-x64-1.151.0.3.exe)');
});

test('Insiders links target the pre-release, never latest', () => {
	const { notes } = render(draft, tag + '-insider', previous);
	expect(notes).toContain('_ · Insiders · Based on VS Code 1.151.0\n');
	expect(notes).toContain('/download/v1.151.0.1-insider/RSCodeUserSetup-arm64-1.151.0.1-insider.exe');
	expect(notes).not.toContain('/latest');
});

test('incomplete drafts, wrong tags and invalid measurements fail before writing', () => {
	expect(() => render(template, tag, previous)).toThrow('Fill in');
	expect(() => render(draft, tag + '-beta', previous)).toThrow();
	expect(() => render(draft.replace('1 | 2', ' | 2'), tag, previous)).toThrow();
	expect(() => render(draft.replace('1 | 2', '<svg> | 2'), tag, previous)).toThrow();
	expect(() => render(draft.replace('3 | 2.5 |', '3 |'), tag, previous)).toThrow();
	expect(() => render(draft.replace('Wu example', 'Winc example'), tag, previous)).toThrow();
	expect(() => render(draft.replace('Peak RSS', 'Peak footprint'), tag, previous)).toThrow();
});
