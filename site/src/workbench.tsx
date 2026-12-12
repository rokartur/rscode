import { useEffect, useRef } from "react";

import mark from "../../port/assets/icon.png";
import { Icon } from "./icon";

export const repo = "https://github.com/rokartur/rscode";

export const files = [
  { id: "readme", name: "README.md", title: "README.md" },
  { id: "benchmark", name: "benchmark.md", title: "benchmark.md (Working Tree)" },
  { id: "coverage", name: "coverage.md", title: "coverage.md" },
  { id: "download", name: "download.md", title: "download.md" },
  { id: "build", name: "build.sh", title: "build.sh" },
];

export function TitleBar() {
  return (
    <header className="sticky top-0 z-20 flex h-56 items-center bg-panel">
      <a
        href="#benchmark"
        className="flex items-center gap-16 pl-27 text-title font-semibold text-white"
      >
        <img src={mark} alt="" width="256" height="256" className="size-44" />
        RSCode
      </a>
      <p aria-hidden className="ml-88 flex gap-36 text-ui font-medium text-dim max-lg:hidden">
        {["File", "Edit", "Selection", "View", "Go", "Run", "Terminal", "Help"].map((menu) => (
          <span key={menu}>{menu}</span>
        ))}
      </p>
      <p
        aria-hidden
        className="flex min-w-0 flex-1 items-center justify-center gap-22 px-40 text-ui font-medium text-dim max-lg:hidden"
      >
        <Icon name="arrow-left" className="size-26" />
        <Icon name="arrow-right" className="size-26" />
        <span className="flex h-36 max-w-600 flex-1 items-center rounded-tab border border-line pl-14 text-fg">
          RSCode
        </span>
      </p>
      <p aria-hidden className="flex gap-22 pr-22 text-fg max-lg:hidden">
        <Icon name="layout" className="size-26" />
        <Icon name="layout-sidebar-left" className="size-26" />
        <Icon name="layout-panel-off" className="size-26" />
        <Icon name="layout-sidebar-right-off" className="size-26" />
      </p>
    </header>
  );
}

export function ActivityBar() {
  return (
    <div
      aria-hidden
      className="sticky top-56 flex h-[calc(100dvh-var(--spacing)*102)] w-77 shrink-0 flex-col text-dim max-lg:hidden"
    >
      <span className="grid h-73 place-items-center text-fg">
        <span className="grid size-58 place-items-center rounded-tab bg-active">
          <Icon name="files" className="size-38" />
        </span>
      </span>
      {(["search", "source-control", "debug-alt", "extensions"] as const).map((name) => (
        <span key={name} className="grid h-73 place-items-center">
          <Icon name={name} className="size-38" />
        </span>
      ))}
      <span className="mt-auto grid h-68 place-items-center">
        <Icon name="account" className="size-38" />
      </span>
      <span className="grid h-68 place-items-center">
        <Icon name="settings-gear" className="size-38" />
      </span>
    </div>
  );
}

export function Explorer({ active }: { active: string }) {
  return (
    <nav
      aria-label="Sections"
      className="sticky top-56 mr-6 flex h-[calc(100dvh-var(--spacing)*108)] w-228 shrink-0 flex-col rounded-card border border-line text-ui font-medium max-lg:hidden"
    >
      <p
        aria-hidden
        className="flex h-54 shrink-0 items-center justify-between pr-22 pl-24 font-semibold"
      >
        Explorer
        <Icon name="ellipsis" className="size-24" />
      </p>
      <p aria-hidden className="flex h-42 shrink-0 items-center gap-8 pl-12 font-bold text-white">
        <Icon name="chevron-down" className="size-20" />
        RSCode
      </p>
      <ul className="mt-4">
        {files.map((file) => (
          <li key={file.id}>
            <a
              href={`#${file.id}`}
              aria-current={file.id === active ? "true" : undefined}
              className="flex h-40 items-center gap-10 pl-24 hover:bg-hover aria-[current=true]:bg-selected aria-[current=true]:text-white"
            >
              <FileGlyph name={file.name} />
              {file.name}
            </a>
          </li>
        ))}
      </ul>
      {["Outline", "Timeline"].map((view, index) => (
        <p
          key={view}
          aria-hidden
          className={`mx-12 flex h-48 shrink-0 items-center gap-8 border-t border-line font-bold ${index === 0 ? "mt-auto" : ""}`}
        >
          <Icon name="chevron-right" className="size-20" />
          {view}
        </p>
      ))}
    </nav>
  );
}

export function Tabs({ active }: { active: string }) {
  const strip = useRef<HTMLElement>(null);
  useEffect(() => {
    const open = strip.current!.querySelector<HTMLElement>("[aria-current]")!;
    strip.current!.scrollTo({ left: open.offsetLeft });
  }, [active]);
  return (
    <nav
      ref={strip}
      aria-label="Open files"
      className="relative flex h-48 overflow-x-auto bg-panel text-ui font-medium shadow-[inset_0_-1px_var(--color-line)]"
    >
      {files.map((file) => (
        <a
          key={file.id}
          href={`#${file.id}`}
          aria-current={file.id === active ? "true" : undefined}
          className="flex shrink-0 items-center gap-14 border-r border-line px-20 text-dim aria-[current=true]:bg-editor aria-[current=true]:text-fg lg:rounded-tr-tab lg:not-aria-[current=true]:hidden"
        >
          <FileGlyph name={file.name} />
          {file.title}
          <Icon name="close" className="ml-12 size-22 max-lg:hidden" />
        </a>
      ))}
      <span aria-hidden className="ml-auto flex items-center gap-24 pr-22 pl-22 max-lg:hidden">
        <Icon name="arrow-up" className="size-24" />
        <Icon name="arrow-down" className="size-24" />
        <Icon name="split-horizontal" className="ml-12 size-24" />
        <Icon name="ellipsis" className="size-24" />
      </span>
    </nav>
  );
}

export function Breadcrumb({ active }: { active: string }) {
  const file = files.find((file) => file.id === active)!;
  return (
    <p aria-hidden className="flex h-49 items-center gap-12 pl-22 text-ui text-dim max-lg:hidden">
      <FileGlyph name={file.name} />
      {file.name}
      <Icon name="chevron-right" className="size-20" />
      ...
    </p>
  );
}

export function StatusBar({ version, children }: { version: string; children: React.ReactNode }) {
  return (
    <footer className="sticky bottom-0 z-20 flex h-46 items-center bg-panel pl-26 text-ui font-medium text-dim max-lg:border-t max-lg:border-line">
      <Icon name="tag" className="size-24" />
      <span className="ml-14">{version}</span>
      <span className="ml-32 truncate pr-26 hover:text-fg">{children}</span>
    </footer>
  );
}

function FileGlyph({ name }: { name: string }) {
  if (name.endsWith(".sh"))
    return (
      <span aria-hidden className="w-24 text-center font-mono font-bold text-shell">
        $
      </span>
    );
  return <Icon name="markdown" className="size-24 text-markdown" />;
}
