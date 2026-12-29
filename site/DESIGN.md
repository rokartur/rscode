---
name: RSCode
description: Visual Studio Code, rebuilt in Rust
colors: { page: "#120f0d", bezel: "#241f1c", fg: "#f5f0ec", muted: "#a59a92", subtle: "#8f847c", primary: "#f3ece7", on-primary: "#17110d", spark: "#ff7a45", rust: "#f0804c", line: "#ffffff1c", link: "#ffffff8c", hover: "#ffffff1a" }
typography:
  display: { fontFamily: "Geist Variable, -apple-system, sans-serif", fontSize: "80px", fontWeight: 500, letterSpacing: "-0.04em" }
  title: { fontFamily: "Geist Variable, -apple-system, sans-serif", fontSize: "52px", fontWeight: 500, letterSpacing: "-0.035em" }
  body: { fontFamily: "Geist Variable, -apple-system, sans-serif", fontSize: "18px", fontWeight: 400 }
  code: { fontFamily: "Geist Mono Variable, ui-monospace, monospace" }
components:
  button-primary: { backgroundColor: "{colors.primary}", textColor: "{colors.on-primary}", rounded: "9999px", height: "44px" }
  button-secondary: { backgroundColor: "#ffffff14", textColor: "{colors.fg}", rounded: "9999px", height: "44px" }
---

# Design System: RSCode

## Overview

The landing page is an editor window with one world inside it. The sections are tabs in the title bar and the status bar counts lines (`Frame` in `src/landing/frame.tsx`). Between the bars a camera flies along a road of code as the page scrolls, and stops at one scene per section. There is no edge between two sections, because they share one stage.

The owner started from the Monocode landing page of December 2026 and asked for a page that does not look like it. Keep out what made them alike: a navigation notch, light shafts, streams of square pixels, blurred slabs, dot-matrix icons and neutral graphite.

The site is dark only. `/sponsors/`, `/branding/` and the 404 page share the tokens in `src/styles.css`.

## Stage

`Stage` in `src/landing/stage.tsx` is sticky behind the text. Below the `lg` breakpoint it sits above the text, which scrolls under it.

- **Stops**: `stops` holds one camera per section: tilt, turn, the size to keep in frame. A camera rests while its section holds, then moves during the next screen of scroll. The turn changes sides at each stop, and the camera rises on the way.
- **Coverage** is the one stop that looks straight down, so its squares can be pointed at. The road fades out there.
- **Road**: `src/images/minimap.svg`, 100 lines of `native/crates/diff/src/lib.rs` drawn as a minimap, repeated. The orange line is the caret, and the status bar shows its section of the road.
- **Text** fades while the camera travels, so no scene passes behind readable words.
- **Scenes** are `aria-hidden`. Every number in one is also in its section's text or rows.

## Scenes

- `at({ x, y, z })` places an `.item` around its stop, in world pixels.
- **Slab** (`.slab`): real DOM text on a card. Two plates below the face make the thickness, right from every angle. `--side` colors it.
- **Race** (`src/landing/speed.tsx`): starts when the camera arrives and runs in real time. VS Code's bar takes 10.11 seconds.
- **Towers** (`src/landing/memory.tsx`): one cube is 1 MiB, one layer 64 MiB, and the top layer shows the remainder. A tower is only the faces that can be seen (`boxesOf`), and `.cubes` draws the cubes on them, because 1,678 separate cubes would be about 5,000 elements.
- **Coverage** (`src/landing/coverage.tsx`): 442 squares, one per part, in the slant of the icon's eyes. An outline is a part with open gaps. Hover or focus an area to light its squares.

## Colors

- **Spark** (`spark`), from the app icon: RSCode in a comparison, the caret, moving data, and the open gaps. Never a button or body text.
- **Neutrals** are warm, tinted toward the dark end of the icon's gradient.
- **Primary** is the download of the visitor's platform and the title bar's Download. Every other button is white at 8%.
- **Bezel** is the title bar, the frame and the status bar. One shape in the page's color (`.open-tab`) marks the current tab: it slides with the camera and rises out of the page when the hero leaves.

## Components

- **Download button** (`Downloads` in `src/landing/downloads.tsx`): the `detected` variant, from `data-platform`, which the head script built from `platformOf` in `src/platform.ts` writes before first paint, moves the visitor's platform first, fills it with `primary` and prefixes "Download for".
- **Rows** (`Rows` in `src/landing/section.tsx`): facts as a ruled list, term left and value right.
- **Icons**: Iconly Two-Tone paths drawn inline by `Icon` in `src/icon.tsx`. The Rust and GitHub marks are simple-icons' (CC0).
- **Focus**: 2px `fg` outline, 3px offset (`:focus-visible` in `src/styles.css`).

## Motion

One frame loop moves the camera, and it stops when the camera has settled. The camera follows the scroll on a time-based spring (`follow` in `src/landing/stage.tsx`), so it moves the same at 60 and 120 Hz, and its speed has a limit: a flick or a tab click never cuts past a scene. It writes transforms and opacity only. The camera turns up to 2.5 degrees toward the mouse, except over Coverage. Under `prefers-reduced-motion` the camera cuts from stop to stop, the race shows its result and nothing moves on its own.

## Do's and Don'ts

- **Do** keep the line "Not affiliated with Microsoft. Visual Studio Code is a trademark of Microsoft." on the page.
- **Do** keep benchmark and coverage numbers in `src/landing/facts.ts`. `src/landing/facts.test.ts` fails when its coverage differs from `README.md`.
- **Do** say where another editor wins: Zed's memory and Winc's time are on the page.
- **Do** export `src/images/editor.webp` (the window cropped out of `port/assets/readme-editor.png`) and `src/images/icon.webp` (`port/AppIcon.png`) again when their sources change.
- **Don't** draw a mark for RSCode, and don't show a Microsoft or VS Code logo.
- **Don't** put a claim on a slab that the README or the release notes do not make.
