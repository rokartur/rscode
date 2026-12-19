#!/usr/bin/env bun
// Run from the repo root after building native/target/debug/rscode, the extension host and upstream extensions.
import { buildProduct, copyAppFiles } from '../package/app-files.ts';
import { vscodeSrc } from '../lib/vscode-src.ts';
import { cpSync, mkdirSync, mkdtempSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { relative } from 'node:path';

if (process.platform !== 'linux' || process.arch !== 'x64') throw new Error('Linux x64 only');
const target = 'native/target';
const name = 'RustCoderAgent-linux-x64';
const stage = mkdtempSync(`${target}/agent-preview-`);
const out = `${stage}/${name}`;
const app = `${out}/resources/app`;
const archive = 'RustCoderAgent-preview-linux-x64.tar.gz';
try {
    mkdirSync(app, {recursive: true});
    const product = await buildProduct();
    Object.assign(product, { nameShort: 'RustCoderAgent', nameLong: 'RustCoderAgent Preview', applicationName: 'rustcoderagent', dataFolderName: '.rustcoderagent', linuxDesktopName: 'rustcoderagent', linuxIconName: 'rustcoderagent', updateUrl: '' });
    writeFileSync(`${app}/product.json`, JSON.stringify(product, null, 2));
    cpSync(realpathSync(Bun.which('bun')!), `${out}/bun`);
    cpSync('port/AppIcon.png', `${out}/rustcoderagent.png`);
    await copyAppFiles(app, `${vscodeSrc}/extensions`, 'linux', 'x64');
    await Bun.$`bash port/tools/linux/noble-addons.sh ${out}`;
    cpSync(`${target}/debug/rscode`, `${out}/rustcoderagent`);
    await Bun.$`strip --strip-debug ${out}/rustcoderagent`;
    await Bun.$`${out}/rustcoderagent --version`;
    await Bun.$`tar -C ${stage} -czf ${stage}/${archive} ${name}`;
    await Bun.$`gzip -t ${stage}/${archive}`;
    // A rebuilt archive must not inherit checksums for previous installers.
    const manifest = archive.replace(/\.tar\.gz$/, '.sha256');
    const digest = await Bun.$`sha256sum ${archive}`.cwd(stage).quiet().text();
    writeFileSync(`${stage}/${manifest}`, digest);
    renameSync(`${stage}/${archive}`, `${target}/${archive}`);
    renameSync(`${stage}/${manifest}`, `${target}/${manifest}`);
    console.log(relative(process.cwd(), `${target}/${archive}`));
} finally {
    rmSync(stage, {recursive: true, force: true});
}
