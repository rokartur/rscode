import { RustMark } from "../icon";
import editor from "../images/editor.webp";
import { latest, repo } from "../platform";
import { Downloads } from "./downloads";
import { textLink } from "./section";
import { at } from "./stage";

export function Hero() {
  return (
    <section id="top" data-stop className="stop pointer-events-none">
      <div className="hold mx-auto flex max-w-[1760px] flex-col px-6 pt-4 pb-10 sm:px-12 lg:min-h-svh lg:justify-center lg:px-20 lg:pt-20 lg:pb-12">
        <div className="pointer-events-auto lg:w-[40%]">
          <h1 className="max-w-[9em] text-[42px]/[1.02] font-medium tracking-[-0.04em] sm:text-[56px]/[1] lg:text-[clamp(44px,4.5vw,80px)]/[0.98]">
            Visual Studio Code, rebuilt in{" "}
            <span className="group/rust inline-flex items-baseline gap-[0.12em] whitespace-nowrap text-rust">
              <RustMark className="size-[0.8em] self-center transition-transform duration-700 ease-out-expo group-hover/rust:rotate-90 motion-reduce:transition-none" />
              Rust
            </span>
          </h1>
          <p className="mt-6 max-w-[21em] text-lg/[1.5] tracking-[-0.012em] text-pretty text-muted">
            Your VS Code extensions, settings and shortcuts in a native app. It opens in{" "}
            <b className="font-medium text-fg">under a second</b> and uses{" "}
            <b className="font-medium text-fg">a fifth of the peak memory</b>.
          </p>
          <div className="mt-8">
            <Downloads />
          </div>
          <p className="mt-6 max-w-[34em] text-sm text-muted">
            <a href={`${repo}#install-from-the-terminal`} className={textLink}>
              Terminal commands
            </a>
            <span className="px-2">·</span>
            <a href={latest} className={textLink}>
              All downloads
            </a>
            <span className="px-2">·</span>
            Free and open source, Apache-2.0
          </p>
        </div>
      </div>
    </section>
  );
}

// The road starts under the window's code column, as if the file ran on out of it.
export function EditorScene() {
  return (
    <div className="item slab" style={at({ x: -120, z: 60 })}>
      <img
        src={editor}
        alt=""
        width="2047"
        height="1169"
        className="block w-[1100px] max-w-none rounded-[22px]"
      />
    </div>
  );
}
