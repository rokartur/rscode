# Benchmark

BetterCode against VS Code 1.148.0, both packaged release builds, opening the VS Code 1.148.0 checkout (21627 files, a git repository with its `node_modules`), measured from outside with `port/tools/bench`. Median of 5 runs after one warm-up run per app, runs alternating between the apps.

| | BetterCode | VS Code 1.148.0 |
|---|---|---|
| Window with the folder | 0.66 s | 0.67 s |
| Ready (CPU settled) | 2.89 s | 5.13 s |
| CPU time until ready | 2.42 s | 7.75 s |
| Peak memory (footprint, all processes) | 488 MiB | 1042 MiB |
| Peak memory (RSS, all processes) | 755 MiB | 1753 MiB |
| Memory at 90 s (footprint, all processes) | 223 MiB | 584 MiB |
| of which the extension host | 78 MiB | 108 MiB |
| Memory at 90 s (RSS, all processes) | 362 MiB | 1288 MiB |
| Sum of each process's peak footprint | 614 MiB | 1376 MiB |
| Sum of each process's peak RSS | 940 MiB | 2178 MiB |
| Idle CPU, 60 to 90 s after launch | 0.5 % of a core | 0.2 % of a core |
| Quit | 0.13 s | 0.23 s |

Setup:

- Machine: Mac Studio, Apple M1 Max (10 cores), 32 GB, macOS 27.2.1. The Studio is shared with other build and test jobs: its load did not fall under 10 in the 20 minutes before the runs, and the highest 1-minute load average of each run was 22 to 62. Memory pressure stayed normal (level 1) in every run, the compressor held 3.8 to 7.6 GiB of other processes' memory and swap was 562 to 578 MiB, so neither app was squeezed; single runs vary with the load, the medians are steadier.
- BetterCode: `port/tools/package-app` of `bettercode/main` at 7f83fce8753 (a release build, ad-hoc signed, the reference's built-in extensions).
- VS Code: the official 1.148.0 darwin-arm64 build from `update.code.visualstudio.com`, started with `--disable-extension GitHub.copilot-chat`: the port leaves Copilot Chat out by decision (`port/notes.md`), so both run the same built-in extensions.
- Both: default settings except `"chat.disableAIFeatures": true` (without it VS Code opens its Copilot sign-in dialog on every start of a fresh profile and keeps a core busy drawing it), `--disable-workspace-trust` (otherwise both open the folder in Restricted Mode, without git and most extensions), an empty extensions folder, and one user data folder per app for all its runs, so caches are warm after the warm-up.

Method (`port/tools/bench`, header): window is launch to the first on-screen window of the launched process; ready is launch to the start of the first 2 s after the window in which the process tree used under 10% of a core in each 0.5 s; CPU time is the tree's at ready, without processes that exited before; idle CPU is the tree's from 60 s to 90 s after launch; quit is the quit Apple event until every process of the tree is gone.

Memory, plainly:

- Peak or snapshot: both. `port/tools/bench-memory.swift` reads every process of the tree with `proc_pid_rusage` (`RUSAGE_INFO_V4`) from launch to the end of the idle window, 90 s after launch: every 250 ms, and at once when a process of the tree forks or exits. Peak memory is the largest tree sum of one such scan, a sum at one instant. Memory at 90 s is the last scan, the settled snapshot. The sums of each process's peak add every process's own maximum, whenever it happened, so they are higher than any instant: the kernel's lifetime peak footprint (`ri_lifetime_max_phys_footprint`) per process, and the largest RSS seen per process (the kernel keeps no RSS peak).
- Footprint or RSS: both. Footprint (`ri_phys_footprint`) is what Activity Monitor calls Memory and `footprint(1)` prints: the process's own dirty, compressed and GPU memory. RSS (`ri_resident_size`) is Activity Monitor's Real Memory: resident pages, with shared pages (frameworks, Electron's mapped files) counted again in every process that maps them, so the RSS sums overstate the memory a tree takes.
- Subprocesses: included. The tree is the launched process and every descendant, git, ripgrep, tsserver and the extension host among them; a process stays counted after its parent exits, and a child that exits between two scans is read once more as a zombie when it exits, so its kernel peak counts.
- Cache: warm. Each app's user data folder keeps its caches across runs, after one warm-up run, and the file cache is not emptied. `COLD=1` runs `sudo -n purge` before every run for cold starts; that needs passwordless sudo for `purge`, which the Studio does not have, so no cold numbers here.
- Compression: footprint counts a process's compressed pages at their uncompressed size, RSS does not count them. Per run the bench records the machine's memory pressure level, compressor size, swap used and 1-minute load average (the highest of each over the run), in the samples below.

Read with care:

- BetterCode's tree peaks at about twice its settled footprint (488 against 223 MiB), VS Code's at about 1.8 times (1042 against 584 MiB). When in the 90 s the peaks happen was not traced.
- VS Code's ready is bimodal (a 2 s pause at about 5 s passes as settled: 4.58 to 5.13 s in 3 runs, 11.79 and 16.02 s in 2); BetterCode's run 5 (window 2.00 s, ready 8.96 s) ran at a load of 62. All stay in the samples.

Samples (s, %, MiB), in run order:

| metric | BetterCode | VS Code 1.148.0 |
|---|---|---|
| window | 0.62 0.57 0.66 1.41 2.00 | 0.67 0.51 0.44 0.78 1.12 |
| ready | 2.89 2.26 2.31 4.52 8.96 | 4.58 16.02 11.79 4.71 5.13 |
| CPU until ready | 2.93 2.42 2.34 3.30 2.18 | 6.92 9.77 8.73 7.29 7.75 |
| idle CPU | 0.4 0.4 0.7 0.5 0.6 | 0.2 0.2 0.2 0.3 1.2 |
| peak footprint | 460 492 506 485 488 | 1031 1050 1002 1123 1042 |
| peak RSS | 717 759 773 744 755 | 1760 1753 1732 1671 1837 |
| footprint at 90 s | 223 233 225 219 221 | 580 584 575 627 609 |
| extension host | 78 79 80 75 71 | 107 109 107 113 108 |
| RSS at 90 s | 361 363 362 361 367 | 1439 1288 1434 1088 1202 |
| sum of process peak footprints | 614 643 640 573 590 | 1338 1402 1332 1376 1420 |
| sum of process peak RSS | 935 1032 1059 932 940 | 2178 2205 2153 2127 2229 |
| quit | 0.12 0.13 0.13 0.13 0.20 | 0.19 0.19 0.44 1.42 0.23 |
| memory pressure level | 1 1 1 1 1 | 1 1 1 1 1 |
| compressor | 4076 4025 4090 3904 7043 | 4032 4276 4019 7754 6090 |
| swap used | 578 578 578 578 578 | 578 578 578 578 562 |
| 1-minute load | 35.8 22.0 24.6 34.1 62.2 | 28.1 36.8 32.5 28.8 38.4 |

To rerun, on the Studio after a release build and `port/tools/package-app`, with the VS Code build unpacked in `/tmp/vscode` (add `COLD=1` for cold starts):

```
FOLDER=$HOME/Developer/vscode-ref-1.148.0 SETTINGS='{"chat.disableAIFeatures": true}' \
APPS='bettercode=native/target/BetterCode.app/Contents/MacOS/bettercode;vscode="/tmp/vscode/Visual Studio Code.app/Contents/MacOS/Code" --disable-extension GitHub.copilot-chat' \
port/tools/bench
```

Earlier memory-only numbers (milestones 1 and 2: an idle empty window, a dev build of the reference) and the snapshot-only numbers before peaks were measured are in this file's git history.
