import account from "@vscode/codicons/src/icons/account.svg";
import arrowDown from "@vscode/codicons/src/icons/arrow-down.svg";
import arrowLeft from "@vscode/codicons/src/icons/arrow-left.svg";
import arrowRight from "@vscode/codicons/src/icons/arrow-right.svg";
import arrowUp from "@vscode/codicons/src/icons/arrow-up.svg";
import chevronDown from "@vscode/codicons/src/icons/chevron-down.svg";
import chevronRight from "@vscode/codicons/src/icons/chevron-right.svg";
import close from "@vscode/codicons/src/icons/close.svg";
import debugAlt from "@vscode/codicons/src/icons/debug-alt.svg";
import diffAdded from "@vscode/codicons/src/icons/diff-added.svg";
import diffRemoved from "@vscode/codicons/src/icons/diff-removed.svg";
import download from "@vscode/codicons/src/icons/download.svg";
import ellipsis from "@vscode/codicons/src/icons/ellipsis.svg";
import extensions from "@vscode/codicons/src/icons/extensions.svg";
import files from "@vscode/codicons/src/icons/files.svg";
import githubInverted from "@vscode/codicons/src/icons/github-inverted.svg";
import layoutPanelOff from "@vscode/codicons/src/icons/layout-panel-off.svg";
import layoutSidebarLeft from "@vscode/codicons/src/icons/layout-sidebar-left.svg";
import layoutSidebarRightOff from "@vscode/codicons/src/icons/layout-sidebar-right-off.svg";
import layout from "@vscode/codicons/src/icons/layout.svg";
import markdown from "@vscode/codicons/src/icons/markdown.svg";
import search from "@vscode/codicons/src/icons/search.svg";
import settingsGear from "@vscode/codicons/src/icons/settings-gear.svg";
import sourceControl from "@vscode/codicons/src/icons/source-control.svg";
import splitHorizontal from "@vscode/codicons/src/icons/split-horizontal.svg";
import tag from "@vscode/codicons/src/icons/tag.svg";
import terminalLinux from "@vscode/codicons/src/icons/terminal-linux.svg";

import apple from "./icons/apple.svg";
import windows from "./icons/windows.svg";

const icons = {
  apple,
  windows,
  account,
  "arrow-down": arrowDown,
  "arrow-left": arrowLeft,
  "arrow-right": arrowRight,
  "arrow-up": arrowUp,
  "chevron-down": chevronDown,
  "chevron-right": chevronRight,
  close,
  "debug-alt": debugAlt,
  "diff-added": diffAdded,
  "diff-removed": diffRemoved,
  download,
  ellipsis,
  extensions,
  files,
  "github-inverted": githubInverted,
  layout,
  "layout-panel-off": layoutPanelOff,
  "layout-sidebar-left": layoutSidebarLeft,
  "layout-sidebar-right-off": layoutSidebarRightOff,
  markdown,
  search,
  "settings-gear": settingsGear,
  "source-control": sourceControl,
  "split-horizontal": splitHorizontal,
  tag,
  "terminal-linux": terminalLinux,
};

export function Icon({ name, className = "" }: { name: keyof typeof icons; className?: string }) {
  return (
    <span
      aria-hidden
      className={`icon ${className}`}
      style={{ maskImage: `url("${icons[name]}")` }}
    />
  );
}
