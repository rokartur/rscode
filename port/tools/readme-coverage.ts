#!/usr/bin/env bun
// Writes the coverage block of README.md (between the `coverage` markers) from port/ledger.md's Units table.
// Run after a ledger recount: bun port/tools/readme-coverage.ts
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const root = join(import.meta.dir, '../..');
const areaNames: Record<string, string> = {
	'workbench contribution': 'Workbench features: debug, Git, terminal, search, settings, extensions view',
	'src/vs/platform': 'Platform services: files, configuration, keybindings, windows, updates',
	'built-in extension': 'Built-in extensions: languages, themes, Git, Markdown, npm',
	'MainThread* shape (Rust side)': 'Extension API: the calls extensions make into the editor',
	'workbench service': 'Workbench services: editors, views, layout, themes, storage',
	'src/vs/editor/contrib': 'Editor features: find, folding, suggest, hover, multi-cursor',
	'workbench part': 'Window parts: title bar, activity bar, side bar, panel, status bar',
	'extension host seam': 'Extension host: runs unmodified VS Code extensions',
	'cross-cutting check': 'Whole-app checks: look, memory, no telemetry, Open VSX gallery',
	'src/vs/editor': 'Text editor core: model, view, cursor',
	'src/vs/base': 'Base library',
	'port feature': 'Port-only features: settings import from VS Code',
};
const empty = () => ({ verified: 0, ported: 0, stub: 0, todo: 0, removed: 0, 'n/a': 0 });
const areas = new Map<string, ReturnType<typeof empty>>();
const openRows: { id: string; gaps: number }[] = [];
const units = readFileSync(join(root, 'port/ledger.md'), 'utf8').split('\n## Units')[1];
for (const line of units.split('\n')) {
	const cells = line.split(' | ');
	if (!line.startsWith('| ') || cells.length < 6 || cells[3] === 'status' || cells[3].startsWith('-')) {
		continue;
	}
	const [id, area, , status, gaps] = cells;
	if (!(area in areaNames)) {
		throw new Error(`readme-coverage.ts has no plain name for the ledger area "${area}"`);
	}
	const counts = areas.get(area) ?? empty();
	counts[status as keyof typeof counts]++;
	areas.set(area, counts);
	if (status !== 'verified' && status !== 'removed' && status !== 'n/a') {
		openRows.push({ id: id.slice(2), gaps: gaps.match(/\[[^\]]+ [SML]\]/g)?.length ?? 0 });
	}
}

const total = empty();
for (const counts of areas.values()) {
	for (const status in counts) {
		total[status as keyof typeof total] += counts[status as keyof typeof counts];
	}
}

const inScope = (c: typeof total) => c.verified + c.ported + c.stub + c.todo;
const leftOut = (c: typeof total) => c.removed + c['n/a'];
const percent = (c: typeof total) => Math.floor((c.verified / inScope(c)) * 100);
const bar = (c: typeof total) => {
	if (inScope(c) === 0) {
		return 'all left out';
	}
	const filled = Math.floor(percent(c) / 5);
	return `\`${'█'.repeat(filled)}${'░'.repeat(20 - filled)}\` ${percent(c)}%`;
};

const lines = [
	`**${total.verified} of the ${inScope(total)} parts of VS Code 1.147.0 the port covers match upstream 1:1 (${percent(total)}%).** The other ${inScope(total) - total.verified} work, with open gaps listed below. ${leftOut(total)} more are left out on purpose. A part is one upstream folder: a feature, a service or a built-in extension, counted from [port/ledger.md](port/ledger.md).`,
	'',
	'```mermaid',
	'pie showData',
	`    "Matches VS Code 1:1" : ${total.verified}`,
	`    "Works, with open gaps" : ${inScope(total) - total.verified}`,
	`    "Left out on purpose" : ${leftOut(total)}`,
	'```',
	'',
	'| What | Matches 1:1 | With gaps | Left out | Done |',
	'|---|---:|---:|---:|---|',
];
for (const [area, c] of [...areas].sort((a, b) => inScope(b[1]) + leftOut(b[1]) - inScope(a[1]) - leftOut(a[1]))) {
	lines.push(`| ${areaNames[area]} | ${c.verified} | ${inScope(c) - c.verified} | ${leftOut(c)} | ${bar(c)} |`);
}
lines.push(`| **All** | **${total.verified}** | **${inScope(total) - total.verified}** | **${leftOut(total)}** | ${bar(total)} |`);
lines.push('', '"Matches 1:1" means upstream\'s tests or a named check against VS Code pass. Parts that work with open gaps, by gap count:', '');
openRows.sort((a, b) => b.gaps - a.gaps || a.id.localeCompare(b.id));
lines.push(openRows.map(row => `\`${row.id}\` ${row.gaps}`).join(', ') + '.');

const readmePath = join(root, 'README.md');
const readme = readFileSync(readmePath, 'utf8');
const start = '<!-- coverage:start -->';
const end = '<!-- coverage:end -->';
if (!readme.includes(start) || !readme.includes(end)) {
	throw new Error(`README.md has no ${start} ... ${end} block`);
}
writeFileSync(readmePath, readme.slice(0, readme.indexOf(start) + start.length) + '\n' + lines.join('\n') + '\n' + readme.slice(readme.indexOf(end)));
