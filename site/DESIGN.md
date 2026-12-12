---
name: RSCode
description: Visual Studio Code, rebuilt in Rust
colors: {
  accent: "#f3632f", accent-hover: "#e0541f", ink: "#1f0e06", blue: "#48a0c7", markdown: "#519aba", shell: "#8dc149",
  removed: "#f6a6a5", removed-bg: "#471a18", added: "#c4f098", added-bg: "#243c19",
  editor: "#121314", panel: "#191a1b", raised: "#202122", line: "#2a2b2c", hover: "#ffffff14", selected: "#ffffff22", active: "#313233",
  fg: "#bfbfbf", dim: "#8c8c8c", white: "#ffffff" }
typography:
  display: { fontFamily: "Noto Sans Variable, system-ui, sans-serif", fontSize: "69px", fontWeight: 700, lineHeight: 1.1 }
  heading: { fontFamily: "Noto Sans Variable, system-ui, sans-serif", fontSize: "46px", fontWeight: 700, lineHeight: 1.15 }
  peak: { fontFamily: "Noto Sans Mono Variable, ui-monospace, monospace", fontSize: "52px", fontWeight: 700, lineHeight: 1, fontVariation: "'wdth' 62.5" }
  button: { fontFamily: "Noto Sans Variable, system-ui, sans-serif", fontSize: "33px", fontWeight: 500, lineHeight: 1 }
  pane: { fontFamily: "Noto Sans Mono Variable, ui-monospace, monospace", fontSize: "29px", fontWeight: 500, lineHeight: 1 }
  code: { fontFamily: "Noto Sans Mono Variable, ui-monospace, monospace", fontSize: "27px", fontWeight: 400, lineHeight: 1.2 }
  body: { fontFamily: "Noto Sans Variable, system-ui, sans-serif", fontSize: "26px", fontWeight: 400, lineHeight: 1.55 }
  title: { fontFamily: "Noto Sans Variable, system-ui, sans-serif", fontSize: "26px", fontWeight: 600, lineHeight: 1 }
  caption: { fontFamily: "Noto Sans Mono Variable, ui-monospace, monospace", fontSize: "23.5px", fontWeight: 400, lineHeight: 1.5 }
  ui: { fontFamily: "Noto Sans Variable, system-ui, sans-serif", fontSize: "21px", fontWeight: 500, lineHeight: 1 }
rounded: { button: "8px", tab: "10px", card: "13px" }
spacing: { paragraph: "24px", gutter: "37px", block: "40px", section: "80px" }
components:
  button-primary: { backgroundColor: "{colors.accent}", textColor: "{colors.white}", typography: "{typography.button}", rounded: "{rounded.button}", padding: "0 28px", height: "70px" }
  button-primary-hover: { backgroundColor: "{colors.accent-hover}" }
  button-primary-phone: { backgroundColor: "{colors.accent}", textColor: "{colors.ink}" }
  button-secondary: { backgroundColor: "{colors.editor}", textColor: "{colors.white}", typography: "{typography.button}", rounded: "{rounded.button}", padding: "0 28px", height: "70px" }
  button-secondary-hover: { backgroundColor: "{colors.hover}" }
  tab: { backgroundColor: "{colors.panel}", textColor: "{colors.dim}", typography: "{typography.ui}", height: "48px" }
  tab-current: { backgroundColor: "{colors.editor}", textColor: "{colors.fg}" }
  explorer-row: { backgroundColor: "{colors.panel}", textColor: "{colors.fg}", typography: "{typography.ui}", height: "40px" }
  explorer-row-current: { backgroundColor: "{colors.selected}", textColor: "{colors.white}" }
  pane-header: { backgroundColor: "{colors.raised}", textColor: "{colors.white}", typography: "{typography.pane}", height: "66px" }
  diff-line-removed: { backgroundColor: "{colors.removed-bg}", textColor: "{colors.removed}", typography: "{typography.code}", height: "52px" }
  diff-line-added: { backgroundColor: "{colors.added-bg}", textColor: "{colors.added}", typography: "{typography.code}", height: "52px" }
  diff-line-peak: { typography: "{typography.peak}", height: "82px" }
  status-bar: { backgroundColor: "{colors.panel}", textColor: "{colors.dim}", typography: "{typography.ui}", height: "46px" }
---

# Design System: RSCode

## Overview
**Creative North Star: "The Working Tree"**

The site is the VS Code workbench with the product's case open in it. `TitleBar`, `ActivityBar`, `Explorer`, `Tabs`, `Breadcrumb` and `StatusBar` in `src/workbench.tsx` frame the page, and each page section is a file in the Explorer (the `files` list): scrolling the page is opening the next file. The first viewport is `benchmark.md (Working Tree)` as a side-by-side diff, with VS Code's measurements as removed lines and RSCode's as added lines.

The visitor already knows this interface, so the chrome carries no explanation and the content carries the argument. Every figure is parsed from the repository `README.md` by `src/readme.ts`; the page states no number of its own. The built diff labels the VS Code pane with the `diff-removed` codicon where the approved comp drew a VS Code logo: the build is the rule.

**Key Characteristics:**
- Workbench chrome is the navigation: Explorer rows and tabs are the section links, the breadcrumb names the open file.
- Dark only (`color-scheme: dark`), flat, ruled with 1-unit lines. The Explorer and the editor are rounded cards on the shell, as in VS Code's floating layout. One accent, taken from the app icon, on one thing: the detected platform's download button.
- Red and green mean one thing: a VS Code measurement removed, an RSCode measurement added.
- Every size is a multiple of one comp pixel, a fixed unit that puts the chrome at VS Code's own size on every viewport.

## Colors
VS Code's default theme, Dark 2026 (upstream `extensions/theme-defaults/themes/2026-dark.json`), one orange from `port/assets/icon.png`, and the diff editor's red and green.

### Primary
- **Icon Orange** (`accent`): the download button of the visitor's platform. **Pressed Orange** (`accent-hover`) is its hover.
- **Burnt Ink** (`ink`): text and icons on Icon Orange on the phone download button.

### Secondary
- **Removed Red** (`removed` on `removed-bg`) and **Added Green** (`added` on `added-bg`): the diff panes. `added` alone also marks RSCode's column in the benchmark table, the "Matches 1:1" column and the `$` of `build.sh`.
- **Link Blue** (`blue`, the theme's `textLink.foreground`): links in prose. **Seti Blue** (`markdown`) and **Seti Green** (`shell`): the file icons, in the colors of VS Code's default icon theme.

### Neutral
- **Editor** (`editor`): the editor card, with its open tab and breadcrumb. **Panel** (`panel`): the shell (title bar, activity bar, status bar and the gaps between cards), the Explorer card, the tab strip, the build command block. **Raised** (`raised`): diff pane headers. **Active** (`active`): the open view's item in the activity bar.
- **Rule** (`line`): every border. **Row Hover** (`hover`) and **Row Selected** (`selected`): Explorer rows and secondary button hover.
- **Text** (`fg`) for body, **Dim** (`dim`) for inactive chrome, the status bar, line numbers and the legal line, **White** (`white`) for headings, labels, active chrome and inline code.

### Named Rules
**The Large White Rule.** White text sits on `accent` only at the desktop button size (`--text-button`, 33 units, bold, so it is large text from the 64rem breakpoint up). Everywhere else on `accent` the text is `ink`, because white on `accent` is 3.2:1. `DownloadAction` switches with `max-lg:detected:text-ink`.

**The Diff Means Measurement Rule.** `removed` and `added` are never decoration, error or success. Red is a VS Code figure, green is an RSCode figure.

## Typography
**Display and Body Font:** Noto Sans Variable (fallback system-ui, sans-serif). **Mono Font:** Noto Sans Mono Variable (fallback ui-monospace, monospace), loaded with its width axis. Sans is the workbench chrome and the prose; mono is anything measured or typed: diff lines, tables of figures, captions under figures, commands. Frontmatter sizes are comp pixels. Each is `calc(var(--spacing) * N)` in the `@theme` block of `src/styles.css`, so on screen it is N units. From 64rem up four roles step up to the frontmatter sizes; below it they are: `display` 56, `peak` 36, `button` 28, `code` 20.

### Hierarchy
- **Display** (`--text-display`, 700): the one `h1`, the README tagline.
- **Heading** (`--text-heading`, 700): one `h2` per file.
- **Peak** (`--text-peak`, mono 700, width 62.5%): the peak memory line of each diff pane, the largest type inside the diff.
- **Button** (`--text-button`, 500, 600 when detected): actions, and at 600 the platform subheadings in `download.md`. **Pane** (`--text-pane`, mono 500) and **Code** (`--text-code`, mono 400): diff pane titles and diff lines.
- **Body** (`--text-body`, 400, max 70ch) and **Caption** (`--text-caption`, mono): prose, and the method line, table figures and commands. **Title** (`--text-title`, 600) and **UI** (`--text-ui`, 500): the product name in the title bar, and all other chrome.

## Layout
**The Comp Pixel Rule.** `--spacing` is one pixel of the approved 1586px comp, which drew VS Code at about 1.6x its size. It is fixed at 0.04rem on every viewport, so the chrome lands at VS Code's own size (title bar 36px, activity bar 49px, menu text 13px) and does not grow with the window. Every size utility, type token and radius is a count of these units. Fixed chrome, in units: title bar 56, tab strip 48, breadcrumb 49, status bar 46, activity bar 77 wide, Explorer 228 wide. The Explorer and the editor are cards, 6 units from each other, from the right edge and from the status bar. All are sticky; the first section is as tall as its content, so the next file follows it on a tall screen. Content has a 37-unit gutter, 80 units above and below each section, 40 between blocks, 24 between paragraphs. The diff is a two-column grid (636fr and 612fr) inside a 13-unit margin.

One breakpoint, 64rem. Below it the activity bar, Explorer, breadcrumb and menu names are hidden, the tab strip shows every file and scrolls sideways (on desktop it shows only the open one), the diff panes stack, and wide tables scroll inside their own box with a sticky first column.

## Elevation & Depth
No shadows. Depth is three greys (`editor`, `panel`, `raised`) and `line` borders; sticky chrome sits above content by `z-index` and an opaque background only. Motion is smooth anchor scrolling under `motion-safe`, nothing else.

## Shapes
Three radii, at VS Code's corner sizes scaled to the comp: cards 13 units (`--radius-card`), the open tab, the command center and the active activity-bar item 10 (`--radius-tab`), buttons 8 (`--radius-button`). Content inside the editor is square. Borders are 1 unit of `line`; the open tab has no accent border and joins the editor below it; the added pane has a 2-unit left rule. Icons are `@vscode/codicons` SVGs and two local ones (`src/icons/apple.svg`, `src/icons/windows.svg`) drawn as CSS masks by `Icon` in `src/icon.tsx`, so they take `currentColor` and size in units. The only raster marks are the app icon and the app screenshot.

## Components
- **Download button** (`DownloadAction`): 70 units high, 28 padding, 16 gap. Every platform renders as a secondary button; the `detected` variant (set from `data-platform`, which the head script built from `platformOf` in `src/platform.ts` writes before first paint) moves the visitor's platform first, fills it with `accent`, swaps its platform icon for `download` and prefixes "Download for". Hover is `accent-hover`.
- **Secondary button** (`Action`): same box, 1-unit border of `fg` at 70%, white text, `hover` background on hover. Used for GitHub and the other platforms.
- **Explorer row and tab**: the current file comes from `useActiveSection` and is marked with `aria-current`; current row is `selected`, current tab is `editor`. `build.sh` gets a `shell` `$`, Markdown files the Markdown codicon in `markdown`.
- **Diff pane** (`Pane`): header on `raised` with a glyph and the editor name, then numbered lines with a `-` or `+` sign column. Lines are 52 units, the peak memory line 82.
- **Tables**: rows ruled with `line`, 14-unit cell padding, header in white mono, RSCode figures in `added`.
- **Title bar**: the product name as the home link, then decoration: menu names, history arrows, the command center with the folder name, the layout controls.
- **Status bar**: `panel` with `dim` text: tag codicon, version, and the coverage count as a link. **Focus**: 2px white outline, 2px offset, on every focusable element (`:focus-visible` in `src/styles.css`).

## Do's and Don'ts
### Do:
- **Do** add a page section as a file: an entry in `files`, a `section` with that id, and a tab and Explorer row follow.
- **Do** read every figure from `src/readme.ts`. A number the README does not hold does not go on the page.
- **Do** use `ink` on `accent` on the phone button; white on `accent` only at `--text-button` on desktop.
- **Do** use `port/assets/icon.png` wherever RSCode needs a mark.
- **Do** keep the line "Not affiliated with Microsoft. Visual Studio Code is a trademark of Microsoft." on the page.

### Don't:
- **Don't** draw a mark for RSCode, and don't show a Microsoft or VS Code logo. VS Code is named in text.
- **Don't** use `removed` or `added` for anything but a VS Code or RSCode measurement.
- **Don't** put `accent` on a second thing. It is the detected download.
- **Don't** add shadows, gradients, a light theme, or a rounded card other than the Explorer and the editor.
- **Don't** add chrome the VS Code workbench does not have, or make decorative chrome (menus, command center, layout controls, activity bar, tab actions) focusable.

