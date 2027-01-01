import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const iss = readFileSync(join(import.meta.dir, 'code.iss'), 'utf8');
const packaging = readFileSync(join(import.meta.dir, 'package-windows'), 'utf8');

// One [Registry] row as its fields, quotes unescaped. Comments and [Code] are not rows,
// so a word in a comment can neither satisfy nor break an assertion about a write.
const registry = iss.split('\n').filter(line => line.startsWith('Root: ')).map(line => {
	const fields: Record<string, string> = {};
	for (const match of line.matchAll(/(Root|Subkey|ValueType|ValueName|ValueData|Flags|Tasks|Check):\s*("(?:[^"]|"")*"|[^;]+)/g)) {
		fields[match[1]] = match[2].startsWith('"') ? match[2].slice(1, -1).replaceAll('""', '"') : match[2].trim();
	}
	return fields;
});
// Registration rows only: withdrawal rows name the same subkeys and values.
const rows = (subkey: string, valueName?: string) =>
	registry.filter(row => row.Check !== 'WithdrawFileAssociations' && row.Subkey === subkey && (valueName === undefined || row.ValueName === valueName));

// The extensions offered in Open with, each as its RSCode ProgID value.
const extensions = registry
	.filter(row => /^Software\\Classes\\\.[^\\]+\\OpenWithProgids$/.test(row.Subkey) && row.ValueType === 'string')
	.map(row => row.Subkey.split('\\')[2])
	.sort();

test('the installer registers RSCode for programming file types', () => {
	expect(iss.split('\n').find(line => line.includes('Name: "associatewithfiles"'))).not.toContain('unchecked');
	expect(extensions).toHaveLength(162);
	for (const ext of ['.dxt', '.java', '.kt', '.rs', '.ts', '.txt']) {
		expect(extensions).toContain(ext);
	}
	for (const ext of extensions) {
		const openWith = rows(`Software\\Classes\\${ext}\\OpenWithProgids`, `{#RegValueName}${ext}`);
		expect(openWith).toHaveLength(1);
		expect(openWith[0]).toMatchObject({ Root: 'HKA', Tasks: 'associatewithfiles' });
		expect(openWith[0].Flags).toContain('uninsdeletevalue');
		const command = rows(`Software\\Classes\\{#RegValueName}${ext}\\shell\\open\\command`, '');
		expect(command).toHaveLength(1);
		expect(command[0].ValueData).toBe('"{app}\\{#ApplicationName}.exe" "%1"');
	}
});

// OpenWithProgids and Capabilities offer RSCode in Open with and Default apps.
// Writing an extension key default value, or UserChoice, would replace the user's default.
test('registration never replaces the default handler', () => {
	const extensionKeyWrites = registry.filter(row => {
		const match = row.Subkey.match(/^Software\\Classes\\(\.[^\\]+)(\\.*)?$/);
		return match !== null && match[2] !== '\\OpenWithProgids';
	});
	expect(extensionKeyWrites).toEqual([]);
	expect(registry.filter(row => row.Subkey.includes('UserChoice') || row.ValueName?.includes('UserChoice'))).toEqual([]);
});

test('Default apps lists RSCode through RegisteredApplications and Capabilities', () => {
	const registered = rows('Software\\RegisteredApplications', '{#RegValueName}');
	expect(registered).toHaveLength(1);
	expect(registered[0]).toMatchObject({
		Root: 'HKA',
		ValueData: 'Software\\{#RegValueName}\\Capabilities',
		Tasks: 'associatewithfiles',
	});
	expect(registered[0].Flags).toContain('uninsdeletevalue');
	const capabilities = rows('Software\\{#RegValueName}\\Capabilities');
	expect(capabilities.map(row => row.ValueName).sort()).toEqual(['ApplicationDescription', 'ApplicationIcon', 'ApplicationName']);
	for (const row of capabilities) {
		expect(row).toMatchObject({ Root: 'HKA', Tasks: 'associatewithfiles' });
	}
	expect(capabilities.find(row => row.ValueName === 'ApplicationName')?.Flags).toContain('uninsdeletekey');

	// One FileAssociations value per Open with extension, pointing at the same ProgID.
	const associations = rows('Software\\{#RegValueName}\\Capabilities\\FileAssociations');
	expect(associations.map(row => row.ValueName).sort()).toEqual(extensions);
	for (const row of associations) {
		expect(row).toMatchObject({ Root: 'HKA', ValueData: `{#RegValueName}${row.ValueName}`, Tasks: 'associatewithfiles' });
		expect(row.Flags).toContain('uninsdeletevalue');
	}
});

// Rerunning with the task cleared withdraws this scope's registrations. HKA is this
// install's hive only, so the other scope's surviving registration is not removed.
// A Tasks row would be skipped exactly when cleared, so withdrawal rows use Check.
test('clearing the task on a rerun withdraws only this scope', () => {
	expect(iss).toContain("Result := not WizardIsTaskSelected('associatewithfiles');");
	const withdrawal = registry.filter(row => row.Check === 'WithdrawFileAssociations');
	expect(withdrawal).toHaveLength(2 + 3 * extensions.length);
	for (const row of withdrawal) {
		expect(row.Root).toBe('HKA');
		expect(row.Tasks).toBeUndefined();
		expect(row.ValueType).toBe('none');
		expect(['deletekey', 'deletevalue']).toContain(row.Flags);
	}
	expect(withdrawal).toContainEqual(expect.objectContaining({
		Subkey: 'Software\\RegisteredApplications', ValueName: '{#RegValueName}', Flags: 'deletevalue',
	}));
	expect(withdrawal).toContainEqual(expect.objectContaining({
		Subkey: 'Software\\{#RegValueName}\\Capabilities', Flags: 'deletekey',
	}));
	for (const ext of extensions) {
		expect(withdrawal).toContainEqual(expect.objectContaining({
			Subkey: `Software\\Classes\\${ext}\\OpenWithProgids`, ValueName: `{#RegValueName}${ext}`, Flags: 'deletevalue',
		}));
		expect(withdrawal).toContainEqual(expect.objectContaining({
			Subkey: `Software\\Classes\\${ext}\\OpenWithProgids`, ValueName: '{#RegValueName}', Flags: 'deletevalue',
		}));
		expect(withdrawal).toContainEqual(expect.objectContaining({
			Subkey: `Software\\Classes\\{#RegValueName}${ext}`, Flags: 'deletekey',
		}));
	}
});

// Every icon a ProgID points at is a file the packaging copy loop copies:
// the '*.ico' glob over upstream resources/win32, into resources/app/resources/win32,
// which is the {app} path the DefaultIcon rows name.
test('the packaged icons are the files the ProgIDs point at', () => {
	expect(packaging).toContain("for (const icon of new Bun.Glob('*.ico').scanSync(join(vscodeSrc, 'resources/win32'))) {");
	expect(packaging).toContain("cpSync(join(vscodeSrc, 'resources/win32', icon), join(app, 'resources/win32', icon));");
	const icons = new Set<string>();
	for (const row of registry.filter(row => row.Subkey.endsWith('\\DefaultIcon'))) {
		const match = row.ValueData.match(/^\{app\}\\resources\\app\\resources\\win32\\([^\\]+\.ico)$/);
		expect(match).not.toBeNull();
		icons.add(match![1]);
	}
	expect(icons.size).toBeGreaterThan(0);
	for (const icon of ['default.ico', 'java.ico', 'typescript.ico']) {
		expect(icons).toContain(icon);
	}
});
