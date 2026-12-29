import { useState } from "react";

import icon from "../images/icon.webp";
import { repo } from "../platform";
import { Downloads } from "./downloads";
import { Section, textLink } from "./section";
import { at } from "./stage";

const commands = [
  ["macOS and Linux", "curl -fsSL https://rscode.app/install | python3 -I -"],
  ["Windows PowerShell", "curl.exe -fsSL https://rscode.app/install | py -3 -I -"],
] as const;

export function Install() {
  return (
    <Section
      id="install"
      title="Open your project in RSCode."
      lede="Free and open source for macOS, Linux and Windows. The installer picks the package for your system and checks its SHA‑256 digest."
      note={
        <>
          macOS 13 or later, Debian 13, Ubuntu 24.04 and Fedora. The current Windows build is x64
          only. The installer needs curl and Python 3.10 or later.{" "}
          <a href={`${repo}#install-from-the-terminal`} className={textLink}>
            Homebrew, Scoop, Nix and other packages
          </a>
        </>
      }
    >
      <div className="mt-8">
        <Downloads />
      </div>
      <dl className="mt-10 space-y-5">
        {commands.map(([system, command]) => (
          <div key={system}>
            <dt className="mb-2 text-sm text-muted">{system}</dt>
            <dd className="flex items-center gap-2 rounded-2xl bg-black/40 py-1.5 pr-1.5 pl-3.5 ring-1 ring-white/10 ring-inset">
              <code className="min-w-0 flex-1 overflow-x-auto py-2 text-xs whitespace-nowrap">
                {command}
              </code>
              <Copy text={command} label={`Copy the ${system} command`} />
            </dd>
          </div>
        ))}
      </dl>
    </Section>
  );
}

export function IconScene() {
  return (
    <div
      className="item slab !rounded-[104px] !bg-[#c9471c] [--side:#a8391a]"
      style={at({ z: 60 })}
    >
      <img src={icon} alt="" width="512" height="512" className="block size-[450px] max-w-none" />
    </div>
  );
}

function Copy({ text, label }: { text: string; label: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      aria-label={label}
      onClick={async () => {
        await navigator.clipboard.writeText(text);
        setCopied(true);
        setTimeout(() => setCopied(false), 1600);
      }}
      className="h-9 w-[66px] shrink-0 cursor-pointer rounded-xl bg-white/8 text-sm font-medium transition-[background-color,scale] duration-150 hover:bg-white/14 active:scale-[0.97]"
    >
      <span aria-live="polite">{copied ? "Copied" : "Copy"}</span>
    </button>
  );
}
