// The app folder of RSCode in the browser, as one file the page fetches and mounts in the in-memory file system
// (native/crates/vfs) under /resources/app before the app starts: product.json (app-files.ts buildProduct), package.json,
// the data files of the shipped built-in extensions (port/tools/shipped-files.ts) and of port/extensions, and the
// codicons the workbench reads. No extension host runs in the browser, so no script and no package is in it.
// A language pack's translation files are not in it: each language is a file of its own, `locales/<language>.bundle`
// next to the out file, which the page fetches for the display language only.
//
// The format: a u32 count, then per file a u32 path length, the path, a u32 length and the bytes; integers little-endian.
//
// Usage: bun port/tools/package-web.ts <out file> [language pack folder...]
// A language pack folder is an unpacked pack that is not in the repository (Microsoft's, from a store): its manifest
// goes into the app bundle, so the display language picker offers it, and its translations into its language's file.
import { mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, normalize, relative } from 'node:path';
import { buildProduct } from './app-files.ts';
import { runtimeFiles, shippedBuiltins } from './shipped-files.ts';
import { vscodeSrc } from './vscode-src.ts';

const root = join(import.meta.dir, '../..');
const app = '/resources/app';
// Read by nothing without an extension host: scripts, their build records and native binaries.
const hostOnly = /\.(js|mjs|cjs|tsbuildinfo|node|wasm|bcmap)$|(^|\/)(dist|out)\//;

const out = process.argv[2];
if (!out) {
	console.error('usage: bun port/tools/package-web.ts <out file> [language pack folder...]');
	process.exit(2);
}

const files = new Map<string, Uint8Array>();
const add = (path: string, bytes: Uint8Array) => files.set(`${app}/${path}`, bytes);
// Language to its translation files.
const locales = new Map<string, Map<string, Uint8Array>>();

add('product.json', new TextEncoder().encode(JSON.stringify(await buildProduct())));
add('package.json', readFileSync(join(vscodeSrc, 'package.json')));

const packs = process.argv.slice(3).map(dir => dir.replace(/\/+$/, ''));
const portExtensions = join(root, 'port/extensions');
const extensions = [
	...packs,
	...shippedBuiltins(join(vscodeSrc, 'extensions')),
	...readdirSync(portExtensions).map(name => join(portExtensions, name)).filter(dir => statSync(dir).isDirectory()),
];
for (const extension of extensions) {
	const name = extension.split('/').pop()!;
	// Translation file to the language of the pack's localization that names it.
	const translations = new Map<string, string>();
	for (const localization of JSON.parse(readFileSync(join(extension, 'package.json'), 'utf8')).contributes?.localizations ?? []) {
		for (const translation of localization.translations ?? []) {
			translations.set(normalize(translation.path), localization.languageId);
		}
	}
	// Of a pack from outside the repository only the manifest and the translations it names.
	const packFiles = () => ['package.json', ...translations.keys()].map(path => join(extension, path));
	for (const file of packs.includes(extension) ? packFiles() : runtimeFiles(extension)) {
		const path = relative(extension, file);
		const language = translations.get(path)?.toLowerCase();
		if (language) {
			if (!locales.has(language)) {
				locales.set(language, new Map());
			}
			locales.get(language)!.set(`${app}/extensions/${name}/${path}`, readFileSync(file));
		} else if (!hostOnly.test(path)) {
			add(`extensions/${name}/${path}`, readFileSync(file));
		}
	}
}

const codicons = 'node_modules/@vscode/codicons/src';
for (const path of [...new Bun.Glob('icons/*.svg').scanSync(join(vscodeSrc, codicons)), 'template/mapping.json']) {
	add(`${codicons}/${path}`, readFileSync(join(vscodeSrc, codicons, path)));
}

const encoder = new TextEncoder();
const u32 = (value: number) => new Uint8Array(new Uint32Array([value]).buffer);
const bundle = (files: Map<string, Uint8Array>) => {
	const parts: Uint8Array[] = [u32(files.size)];
	for (const [path, bytes] of [...files].sort(([a], [b]) => (a < b ? -1 : 1))) {
		const name = encoder.encode(path);
		parts.push(u32(name.length), name, u32(bytes.length), bytes);
	}
	return Buffer.concat(parts);
};
writeFileSync(out, bundle(files));
console.log(`${files.size} files, ${(statSync(out).size / 1e6).toFixed(1)} MB: ${out}`);
const localesDir = join(dirname(out), 'locales');
rmSync(localesDir, { recursive: true, force: true });
mkdirSync(localesDir);
for (const [language, translations] of locales) {
	const file = join(localesDir, `${language}.bundle`);
	writeFileSync(file, bundle(translations));
	console.log(`${language}: ${(statSync(file).size / 1e3).toFixed(0)} kB: ${file}`);
}
