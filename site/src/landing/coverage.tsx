import { repo } from "../platform";
import { areas, parts, verified } from "./facts";
import { lede, textLink, title } from "./section";
import { at } from "./stage";

type Highlight = { area?: string; onHover: (area?: string) => void };

const cells = areas.flatMap(([area, done, open]) =>
  Array.from({ length: done + open }, (_, index) => ({ area, open: index >= done })),
);

export function Coverage({
  area: active,
  onHover,
  onFocusArea,
}: Highlight & { onFocusArea: (area?: string) => void }) {
  return (
    <section id="coverage" data-stop className="stop pointer-events-none">
      <div className="hold mx-auto flex max-w-[1760px] flex-col gap-8 px-6 py-10 sm:px-12 lg:h-svh lg:min-h-[42rem] lg:justify-between lg:px-20 lg:pt-[84px] lg:pb-14">
        <div className="pointer-events-auto space-y-1.5">
          <h2 className={title}>
            {parts} parts of VS Code. {verified} match 1:1.
          </h2>
          <p className={`max-w-[44rem] ${lede}`}>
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
                onPointerEnter={() => onHover(area)}
                onPointerLeave={() => onHover(undefined)}
                onFocus={() => onFocusArea(area)}
                onBlur={() => onFocusArea(undefined)}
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

export function CoverageScene({ area: active, onHover }: Highlight) {
  return (
    <div className="item slab px-[38px] py-[34px]" style={at({ z: 30 })}>
      <div className="parts" data-active={active}>
        {cells.map(({ area, open }, index) => (
          <i
            key={index}
            data-open={open || undefined}
            data-on={area === active || undefined}
            onPointerEnter={() => onHover(area)}
            onPointerLeave={() => onHover(undefined)}
          />
        ))}
      </div>
    </div>
  );
}
