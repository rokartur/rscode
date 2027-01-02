_Release date: {{Month day, year}}_ · {{channel}} · Based on VS Code {{upstream}}

**Security update**: {{What the update addresses, which versions it affects and any action to take. Remove this line when there is none.}}

**Downloads for {{version}}**

* **Windows**: [x64]({{assets}}/RSCodeUserSetup-x64-{{version}}.exe) · [Arm64]({{assets}}/RSCodeUserSetup-arm64-{{version}}.exe) · [x64 for all users]({{assets}}/RSCodeSystemSetup-x64-{{version}}.exe) · [x64 .zip]({{assets}}/RSCode-{{version}}-win32-x64.zip) · [Arm64 .zip]({{assets}}/RSCode-{{version}}-win32-arm64.zip)
* **macOS**: [Intel]({{assets}}/RSCode-{{version}}-darwin-x64.dmg) · [Apple silicon]({{assets}}/RSCode-{{version}}-darwin-arm64.dmg)
* **Linux x64**: [.deb]({{assets}}/RSCode-{{version}}-linux-x64.deb) · [.rpm]({{assets}}/RSCode-{{version}}-linux-x64.rpm) · [.tar.gz]({{assets}}/RSCode-{{version}}-linux-x64.tar.gz) · [AppImage]({{assets}}/RSCode-{{version}}-linux-x64.AppImage) · [Arch Linux]({{assets}}/RSCode-{{version}}-linux-x64.pacman) · [Flatpak]({{assets}}/RSCode-{{version}}-linux-x64.flatpak) · [Snap]({{assets}}/RSCode-{{version}}-linux-x64.snap)
* **Linux Arm64**: [.deb]({{assets}}/RSCode-{{version}}-linux-arm64.deb) · [.rpm]({{assets}}/RSCode-{{version}}-linux-arm64.rpm) · [.tar.gz]({{assets}}/RSCode-{{version}}-linux-arm64.tar.gz) · [AppImage]({{assets}}/RSCode-{{version}}-linux-arm64.AppImage) · [Arch Linux]({{assets}}/RSCode-{{version}}-linux-arm64.pacman) · [Flatpak]({{assets}}/RSCode-{{version}}-linux-arm64.flatpak) · [Snap]({{assets}}/RSCode-{{version}}-linux-arm64.snap)

{{Platform requirements, and the signing and notarization status checked on these builds.}} [Verify a Windows download](https://github.com/rokartur/rscode/blob/v{{version}}/SECURITY.md#verify-a-windows-download) · [All files and SHA-256 digests]({{release}})

## Release highlights

{{One sentence on what this release lets you do.}}

* [{{Feature}}](#{{feature-anchor}}): {{What you can do with it, in one sentence.}}

Happy coding!

## {{Area, such as Editor experience, Source control, Terminal or Extensions}}

### <a id="{{feature-anchor}}"></a>{{Feature}}

**Setting**: `{{setting.id}}`

{{What was hard before, what you can do now and where to find it. Add a screenshot when it helps.}} ([#{{number}}](https://github.com/rokartur/rscode/pull/{{number}}))

## Notable fixes

* {{What used to go wrong and what happens now.}} ([#{{number}}](https://github.com/rokartur/rscode/pull/{{number}}))

## Engineering

* {{Packaging, tooling, tests and documentation.}} ([#{{number}}](https://github.com/rokartur/rscode/pull/{{number}}))

## Deprecated features and settings

* {{What is removed or will be, in which version, and what to use instead.}}

## Benchmark

{{chart}}

{{Summarize one improvement and any trade-offs supported by the measurements.}}

<details>
<summary>All measurements and test conditions</summary>

Median of {{runs}} runs after warm-up with `port/tools/perf/bench` on {{machine}}, {{date}}. Build `{{commit}}` opened {{workspace}} with {{cache}} cache. One-minute load {{load}}, memory pressure {{pressure}}.

| Metric | RSCode {{version}} | VS Code {{upstream}} | Zed {{zed}} | Winc {{winc}} | Wu {{wu}} |
|---|---:|---:|---:|---:|---:|
| First window (s) | | | | | |
| Ready (s) | | | | | |
| CPU until ready (s) | | | | | |
| Idle CPU (% of a core) | | | | | |
| Quit (s) | | | | | |
| Peak footprint (MiB) | | | | | |
| Peak RSS (MiB) | | | | | |
| Footprint at 90 s (MiB) | | | | | |
| RSS at 90 s (MiB) | | | | | |
| Extension host footprint (MiB) | | | - | - | - |

</details>

## Thank you

Contributions to `rscode`:

* [@{{login}} ({{Name}})](https://github.com/{{login}}): {{Pull request title}} [PR #{{number}}](https://github.com/rokartur/rscode/pull/{{number}})

---

[All changes since {{previous}}]({{compare}})
