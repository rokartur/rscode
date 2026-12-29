import { repo } from "../platform";
import { areas, parts, verified } from "./facts";
import { textLink } from "./section";
import { at } from "./stage";

type Pick = { area?: string; onPick: (area?: string) => void };

const cells = areas.flatMap(([area, done, open]) =>
  Array.from({ length: done + open }, (_, index) => ({ area, open: index >= done })),
);

export function Coverage({ area: active, onPick }: Pick) {
  return (
    <section id="coverage" data-stop className="stop pointer-events-none">
      <div className="hold mx-auto flex max-w-[1760px] flex-col gap-8 px-6 py-10 sm:px-12 lg:h-svh lg:min-h-[42rem] lg:justify-between lg:px-20 lg:pt-[84px] lg:pb-14">
        <div className="pointer-events-auto grid gap-x-16 gap-y-4 lg:grid-cols-2 lg:items-end">
          <h2 className="text-[34px]/[1.06] font-medium tracking-[-0.035em] text-balance lg:text-[clamp(36px,3.1vw,52px)]/[1.04]">
            {parts} parts of VS Code. {verified} match 1:1.
          </h2>
          <p className="max-w-[36rem] text-lg/[1.5] tracking-[-0.012em] text-pretty text-muted">
            Upstream tests or a named check against VS Code 1.151.0 decide each part. An outlined
            square still has a gap, and{" "}
            <a href={`${repo}/blob/main/port/ledger.md`} className={textLink}>
              the ledger
            </a>{" "}
            lists it.
          </p>
        </div>
        <ul className="pointer-events-auto -mx-3 flex flex-wrap gap-1 text-[15px] lg:justify-center">
          {areas.map(([area, done, open]) => (
            <li key={area}>
              <button
                type="button"
                aria-pressed={active === area}
                onPointerEnter={() => onPick(area)}
                onPointerLeave={() => onPick(undefined)}
                onFocus={() => onPick(area)}
                onBlur={() => onPick(undefined)}
                className="rounded-full px-3 py-1.5 text-muted transition-colors duration-150 aria-pressed:bg-white/8 aria-pressed:text-fg"
              >
                {area}{" "}
                <span className="ml-1 tabular-nums">
                  {done}/{done + open}
                </span>
              </button>
            </li>
          ))}
        </ul>
      </div>
    </section>
  );
}

export function CoverageScene({ area: active, onPick }: Pick) {
  return (
    <div className="item slab px-[38px] py-[34px]" style={at({ z: 30 })}>
      <div className="parts" data-active={active}>
        {cells.map(({ area, open }, index) => (
          <i
            key={index}
            data-open={open || undefined}
            data-on={area === active || undefined}
            onPointerEnter={() => onPick(area)}
            onPointerLeave={() => onPick(undefined)}
          />
        ))}
      </div>
    </div>
  );
}
