import { createFileRoute } from "@tanstack/react-router";
import { useEffect, useState } from "react";

import mark from "../../../port/assets/icon.png";
import screenshot from "../../../port/assets/screenshot.png";
import { Icon } from "../icon";
import { benchmark, buildCommands, cost, coverage, version } from "../readme";
import { ActivityBar, Breadcrumb, Explorer, repo, StatusBar, Tabs, TitleBar } from "../workbench";

export const Route = createFileRoute("/")({ component: Page });

const latest = `${repo}/releases/latest`;
const macos = { os: "macos", name: "macOS", icon: "apple", href: latest } as const;
const linux = { os: "linux", name: "Linux", icon: "terminal-linux", href: latest } as const;
// Windows ships as a pre-release, which /releases/latest skips.
const windows = {
  os: "windows",
  name: "Windows",
  icon: "windows",
  href: `${repo}/releases`,
} as const;
const [, vscode] = benchmark.editors;

function Page() {
  const active = useActiveSection();
  return (
    <>
      <TitleBar />
      <div className="flex">
        <ActivityBar />
        <Explorer active={active} />
        <div className="min-w-0 flex-1 bg-editor lg:mr-6 lg:mb-6 lg:border-x lg:border-line">
          <div className="sticky top-56 z-10 bg-panel lg:-mx-px">
            <div className="overflow-hidden bg-editor lg:rounded-t-card lg:border lg:border-b-0 lg:border-line">
              <Tabs active={active} />
              <Breadcrumb active={active} />
            </div>
          </div>
          <main>
            <Benchmark />
            <Coverage />
            <Download />
            <Build />
            <Readme />
          </main>
          <div
            aria-hidden
            className="pointer-events-none sticky bottom-52 z-10 -mx-px -mt-13 h-13 rounded-b-card border border-t-0 border-line shadow-[0_0_0_var(--radius-card)_var(--color-panel)] [clip-path:inset(0_-1px_-100px_-1px)] max-lg:hidden"
          />
        </div>
      </div>
      <StatusBar version={version}>
        <a href="#coverage">
          {coverage.matched} of {coverage.covered} parts match VS Code 1:1
        </a>
      </StatusBar>
    </>
  );
}

function useActiveSection() {
  const [active, setActive] = useState("benchmark");
  useEffect(() => {
    // A thin band below the sticky rows: the section crossing it is the open file.
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) if (entry.isIntersecting) setActive(entry.target.id);
      },
      { rootMargin: "-35% 0px -60% 0px" },
    );
    for (const section of document.querySelectorAll("main > section")) observer.observe(section);
    return () => observer.disconnect();
  }, []);
  return active;
}

function Benchmark() {
  return (
    <section id="benchmark">
      <div className="pt-31 pb-60 lg:min-h-[calc(100dvh-var(--spacing)*199)]">
        <h1 className="px-37 text-display font-bold text-white">
          Visual Studio Code, rebuilt in Rust
        </h1>
        <p className="mt-22 flex flex-wrap gap-20 px-37">
          <DownloadAction platform={macos} />
          <DownloadAction platform={linux} />
          <DownloadAction platform={windows} />
          <Action href={repo} icon="github-inverted">
            GitHub
          </Action>
        </p>
        <div className="mx-13 mt-45 grid border border-line lg:grid-cols-[minmax(0,636fr)_minmax(0,612fr)]">
          <Pane
            title={vscode}
            column={1}
            tone={removed}
            glyph={<Icon name="diff-removed" className="size-44 text-removed" />}
          />
          <Pane
            title="RSCode"
            column={0}
            tone={added}
            glyph={<img src={mark} alt="" width="256" height="256" className="size-46" />}
          />
        </div>
        <p className="mt-28 px-33 font-mono text-caption">
          Opening the VS Code source, {benchmark.files} files, median of {benchmark.runs} runs.{" "}
          <a href={`${repo}/blob/main/port/results/benchmark.md`} className={link}>
            Method and raw samples
          </a>
          .
        </p>
      </div>
      <div className="border-t border-line px-37 py-80">
        <h2 className={heading}>Every measurement, against VS Code and Zed</h2>
        <p className={`${prose} mt-24`}>{benchmark.setup}.</p>
        <div
          tabIndex={0}
          role="region"
          aria-label="Every measurement"
          className="mt-40 overflow-x-auto"
        >
          <table className="w-full font-mono text-caption max-lg:text-ui max-lg:leading-snug">
            <thead>
              <tr className="border-b border-line text-left text-white">
                <td />
                {benchmark.editors.map((editor) => (
                  <th
                    key={editor}
                    scope="col"
                    className="py-14 pl-32 font-medium max-lg:pl-14 lg:whitespace-nowrap"
                  >
                    {editor}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {benchmark.rows.map((row) => (
                <tr key={row.label} className="border-b border-line">
                  <th
                    scope="row"
                    className="sticky left-0 bg-editor py-14 text-left font-normal max-lg:max-w-200"
                  >
                    {row.label}
                  </th>
                  {row.values.map((value, column) => (
                    <td
                      key={column}
                      className={`py-14 pl-32 max-lg:pl-14 lg:whitespace-nowrap ${column === 0 ? "text-added" : ""}`}
                    >
                      {value}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        <p className={`${prose} mt-40`}>
          Release builds of all three with default settings, on one Mac Studio, each measured from
          outside the same way. The machine ran other jobs, so the times are slower than on a quiet
          machine, for all three alike.
        </p>
      </div>
    </section>
  );
}

const removed = { sign: "-", band: "bg-removed-bg text-removed", edge: "" };
const added = {
  sign: "+",
  band: "bg-added-bg text-added",
  edge: "border-line max-lg:border-t lg:border-l-2",
};

function Pane({
  title,
  column,
  tone,
  glyph,
}: {
  title: string;
  column: number;
  tone: typeof removed;
  glyph: React.ReactNode;
}) {
  return (
    <div role="group" aria-label={title} className={tone.edge}>
      <p className="flex h-66 items-center gap-27 border-b border-line bg-raised pl-22 font-mono text-pane font-medium text-white">
        {glyph}
        {title}
      </p>
      <ol className="py-9 font-mono">
        {benchmark.lead.map((row, line) => (
          <li key={row.label} className="flex">
            <span aria-hidden className="grid w-50 place-items-center text-code text-dim">
              {line + 1}
            </span>
            <span
              className={`flex flex-1 items-center border-b border-editor/40 pl-16 ${tone.band} ${
                row.label === "Peak memory"
                  ? "h-82 text-peak font-bold whitespace-nowrap font-stretch-[62.5%]"
                  : "h-52 text-code"
              }`}
            >
              <span aria-hidden className="w-38">
                {tone.sign}
              </span>
              {row.label} {row.values[column]}
            </span>
          </li>
        ))}
      </ol>
    </div>
  );
}

function Coverage() {
  return (
    <section id="coverage" className={panel}>
      <h2 className={heading}>
        {coverage.matched} of {coverage.covered} parts match VS Code 1:1
      </h2>
      <p className={`${prose} mt-24`}>
        A part is one upstream folder: a feature, a service or a built-in extension. It matches 1:1
        when upstream's tests or a named check against VS Code pass. {coverage.leftOut} more parts
        are left out on purpose: AI features, Microsoft services, telemetry, remote and tunnels, and
        the Electron layers the native app replaces.
      </p>
      <figure className="mt-40">
        <img
          src={screenshot}
          alt="RSCode with the VS Code source open, dark theme"
          width="1600"
          height="877"
          loading="lazy"
          className="w-full border border-line"
        />
      </figure>
      <div
        tabIndex={0}
        role="region"
        aria-label="Coverage by area"
        className="mt-40 overflow-x-auto"
      >
        <table className="w-full text-body">
          <thead>
            <tr className="border-b border-line text-left font-mono text-caption text-white">
              <th scope="col" className="py-14 font-medium">
                Area
              </th>
              <th scope="col" className="py-14 pl-32 text-right font-medium lg:whitespace-nowrap">
                Matches 1:1
              </th>
              <th scope="col" className="py-14 pl-32 text-right font-medium lg:whitespace-nowrap">
                Left out
              </th>
            </tr>
          </thead>
          <tbody>
            {coverage.areas.map((area) => (
              <tr key={area.name} className="border-b border-line">
                <th scope="row" className="py-14 text-left font-normal">
                  <span className="text-white">{area.name}</span>
                  {area.examples && (
                    <span className="text-dim max-lg:hidden">: {area.examples}</span>
                  )}
                </th>
                <td className="py-14 pl-32 text-right font-mono text-caption text-added">
                  {area.matches}
                </td>
                <td className="py-14 pl-32 text-right font-mono text-caption">{area.leftOut}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}

function Download() {
  return (
    <section id="download" className={panel}>
      <h2 className={heading}>Download</h2>
      <ul className="mt-40 border-t border-line">
        <li className="grid items-center gap-x-60 gap-y-24 border-b border-line py-32 lg:grid-cols-[1fr_auto]">
          <div>
            <h3 className={subheading}>macOS</h3>
            <p className={`${prose} mt-12`}>
              <code className={code}>darwin-arm64</code> for Apple silicon,{" "}
              <code className={code}>darwin-x64</code> for Intel. Signed, notarized, updates itself.
            </p>
          </div>
          <p className="flex">
            <DownloadAction platform={macos} />
          </p>
        </li>
        <li className="grid items-center gap-x-60 gap-y-24 border-b border-line py-32 lg:grid-cols-[1fr_auto]">
          <div>
            <h3 className={subheading}>Linux, a preview</h3>
            <p className={`${prose} mt-12`}>
              <code className={code}>linux-x64</code> and <code className={code}>linux-arm64</code>,
              as <code className={code}>.tar.gz</code> and <code className={code}>.AppImage</code>.
              Needs glibc 2.39 or newer (Ubuntu 24.04, Debian 13) with WebKitGTK 4.1, GTK 3 and
              OpenSSL 3. Webviews work in X11 sessions only, and it does not update itself.
            </p>
          </div>
          <p className="flex">
            <DownloadAction platform={linux} />
          </p>
        </li>
        <li className="grid items-center gap-x-60 gap-y-24 border-b border-line py-32 lg:grid-cols-[1fr_auto]">
          <div>
            <h3 className={subheading}>Windows, a pre-release</h3>
            <p className={`${prose} mt-12`}>
              <code className={code}>x64</code> and <code className={code}>arm64</code>, as a
              per-user installer (<code className={code}>.exe</code>) and a portable{" "}
              <code className={code}>.zip</code>. The installers are not signed, so SmartScreen
              warns on first run.
            </p>
          </div>
          <p className="flex">
            <DownloadAction platform={windows} />
          </p>
        </li>
      </ul>
      <p className={`${prose} mt-40`}>
        Nix: <code className={code}>nix run github:rokartur/rscode</code>.
      </p>
    </section>
  );
}

function Build() {
  return (
    <section id="build" className={panel}>
      <h2 className={heading}>Build it from source</h2>
      <p className={`${prose} mt-24`}>
        The workbench, editor and services are Rust on{" "}
        <a href="https://www.gpui.rs" className={link}>
          GPUI
        </a>
        ; extensions run unchanged in VS Code's own extension host, on Bun. Not a fork: the
        repository holds the port only, and VS Code is a plain checkout of its release tag that the
        build reads and never edits.
      </p>
      <pre
        tabIndex={0}
        aria-label="Build commands"
        className="mt-40 overflow-x-auto border border-line bg-panel py-16 font-mono text-caption"
      >
        <code>
          {buildCommands.map((command, line) => (
            <span key={command} className="block pr-32">
              <span aria-hidden className="inline-block w-48 text-center text-dim select-none">
                {line + 1}
              </span>
              {command}
            </span>
          ))}
        </code>
      </pre>
      <p className={`${prose} mt-40`}>
        Needs Rust, cargo-gc, Bun, Node.js and Zig; the README names the versions. The port was
        written by AI agents in {cost.sessions} sessions: {cost.tokens} billion tokens, {cost.total}
        .
      </p>
      <p className="mt-32 flex">
        <Action href={repo} icon="github-inverted">
          Open the repository
        </Action>
      </p>
    </section>
  );
}

function Readme() {
  return (
    <section id="readme" className={panel}>
      <h2 className={heading}>What RSCode is</h2>
      <p className={`${prose} mt-24`}>
        VS Code {version} rebuilt as a native app in Rust. Same look, keyboard, mouse, settings and
        extension API, checked part by part against the upstream source. Extensions come from Open
        VSX, and more VS Code galleries can be added as stores.
      </p>
      <p className={`${prose} mt-24`}>
        <a href={`${repo}/blob/main/LICENSE.txt`} className={link}>
          Apache-2.0
        </a>
        : the port by Artur Rok, derived from VS Code by Microsoft (MIT). Icons: Codicons by
        Microsoft, CC BY 4.0.
      </p>
      <p className="mt-24 max-w-[70ch] text-caption text-dim">
        Not affiliated with Microsoft. Visual Studio Code is a trademark of Microsoft.
      </p>
    </section>
  );
}

function DownloadAction({ platform }: { platform: typeof macos | typeof linux | typeof windows }) {
  return (
    <a
      href={platform.href}
      data-os={platform.os}
      aria-label={`Download for ${platform.name}`}
      className={`${action} detected:order-first detected:border-accent detected:bg-accent detected:font-bold detected:hover:bg-accent-hover max-lg:detected:text-ink`}
    >
      <Icon name={platform.icon} className="size-38 in-detected:hidden" />
      <Icon name="download" className="hidden size-38 in-detected:inline-block" />
      <span>
        <span className="hidden in-detected:inline">Download for </span>
        {platform.name}
      </span>
    </a>
  );
}

function Action({
  href,
  icon,
  children,
}: {
  href: string;
  icon: React.ComponentProps<typeof Icon>["name"];
  children: React.ReactNode;
}) {
  return (
    <a href={href} className={action}>
      <Icon name={icon} className="size-38" />
      {children}
    </a>
  );
}

const action =
  "flex h-70 items-center gap-16 rounded-button border whitespace-nowrap border-fg/70 px-22 text-button font-medium text-white hover:bg-hover";
const panel = "border-t border-line px-37 py-80";
const heading = "text-heading font-bold text-white";
const subheading = "text-button font-semibold text-white";
const prose = "max-w-[70ch] text-body";
const link = "text-blue underline underline-offset-4 hover:text-white";
const code = "font-mono text-[0.92em] text-white";
