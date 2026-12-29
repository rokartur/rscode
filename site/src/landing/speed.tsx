import { useEffect, useRef, type CSSProperties } from "react";

import { Icon } from "../icon";
import { repo } from "../platform";
import { benchmark, measured, release } from "./facts";
import { Rows, Section, textLink } from "./section";
import { at } from "./stage";

const { rscode, zed, vscode } = benchmark;
const lanes = [rscode, zed, vscode];
const slowest = vscode.ready;

export function Speed({ onReplay }: { onReplay: () => void }) {
  return (
    <Section
      id="speed"
      title="Ready before VS Code has settled."
      lede={`Open the VS Code source tree and RSCode is ready in ${rscode.ready} seconds. Zed needs ${zed.ready} seconds and VS Code needs ${vscode.ready}. The race runs in real time.`}
      note={
        <>
          Time until the CPU settles, median of 6 runs on an Apple M1 Max. Winc was ready sooner,{" "}
          {`in ${measured.wincReady} s`}, and runs no extension host.{" "}
          <a href={`${repo}/releases/tag/v${release}`} className={textLink}>
            All editors and the method
          </a>
        </>
      }
    >
      <Rows
        rows={[
          ["First window", `${measured.firstWindow} s`],
          ["CPU at idle", `${measured.idle}% of a core`],
        ]}
      />
      <button
        type="button"
        onClick={onReplay}
        className="group/replay mt-6 flex h-10 cursor-pointer items-center gap-2 rounded-full bg-white/8 px-4 text-[15px] font-medium transition-[background-color,scale] duration-150 hover:bg-white/14 active:scale-[0.97] motion-reduce:hidden"
      >
        <Icon
          name="refresh"
          className="size-4 transition-transform duration-500 ease-out-expo group-hover/replay:-rotate-180"
        />
        Run It Again
      </button>
    </Section>
  );
}

export function RaceScene({ run }: { run: number }) {
  const board = useRef<HTMLDivElement>(null);

  // Runs in real time: one second on the page is one second of the benchmark.
  useEffect(() => {
    const motion = matchMedia("(prefers-reduced-motion: reduce)");
    const slabs = [...board.current!.children] as HTMLElement[];
    const show = (elapsed: number) =>
      lanes.forEach(({ ready }, index) => {
        const time = Math.min(elapsed, ready);
        slabs[index].dataset.done = String(elapsed >= ready);
        slabs[index].style.setProperty("--share", String(time / slowest));
        slabs[index].querySelector("[data-time]")!.textContent = `${time.toFixed(2)} s`;
      });
    let frame = 0;
    const finishIfReduced = () => {
      if (!motion.matches) return;
      cancelAnimationFrame(frame);
      show(slowest);
    };
    if (motion.matches) finishIfReduced();
    else {
      show(0);
      if (run) {
        const began = performance.now();
        frame = requestAnimationFrame(function tick(now) {
          const elapsed = Math.max(0, now - began) / 1000;
          show(elapsed);
          if (elapsed < slowest) frame = requestAnimationFrame(tick);
        });
      }
    }
    motion.addEventListener("change", finishIfReduced);
    return () => {
      cancelAnimationFrame(frame);
      motion.removeEventListener("change", finishIfReduced);
    };
  }, [run]);

  return (
    <div ref={board}>
      {lanes.map(({ name, version, ready }, index) => (
        <div
          key={name}
          data-done="true"
          className="group/lane item slab w-[860px] px-9 pt-6 pb-8"
          style={
            {
              ...at({ y: (index - 1) * 232, z: index === 0 ? 110 : 40, delay: index * 0.09 }),
              "--share": ready / slowest,
            } as CSSProperties
          }
        >
          <div className="mb-5 flex items-baseline gap-4">
            <span className="text-[36px] font-medium tracking-[-0.025em]">{name}</span>
            <span className="font-mono text-lg text-muted">{version}</span>
            <span className="ml-auto text-2xl text-muted">
              <span className="hidden group-data-[done=true]/lane:inline">Ready</span>
              <span className="group-data-[done=true]/lane:hidden">Opening</span>
            </span>
            <span
              data-time
              className={`w-[150px] text-right text-[36px] font-medium tabular-nums ${index === 0 ? "text-spark" : ""}`}
            >
              {ready.toFixed(2)} s
            </span>
          </div>
          <i className={`ticks ${index === 0 ? "[--fill:var(--color-spark)]" : ""}`} />
        </div>
      ))}
    </div>
  );
}
