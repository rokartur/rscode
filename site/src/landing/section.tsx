import type { ReactNode } from "react";

export const textLink = "text-fg/85 underline underline-offset-4 hover:text-fg";

export function Section({
  id,
  title,
  lede,
  note,
  children,
}: {
  id: string;
  title: ReactNode;
  lede: ReactNode;
  note?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <section id={id} data-stop className="stop pointer-events-none">
      <div className="hold mx-auto flex max-w-[1760px] flex-col px-6 py-10 sm:px-12 lg:min-h-svh lg:justify-center lg:px-20 lg:pt-24 lg:pb-16">
        <div className="pointer-events-auto max-w-[32rem] lg:w-[38%]">
          <h2 className="text-[34px]/[1.06] font-medium tracking-[-0.035em] text-balance lg:text-[clamp(36px,3.1vw,52px)]/[1.04]">
            {title}
          </h2>
          <p className="mt-5 text-lg/[1.5] tracking-[-0.012em] text-pretty text-muted">{lede}</p>
          {children}
          {note && <p className="mt-7 text-[13px]/[1.55] text-pretty text-subtle">{note}</p>}
        </div>
      </div>
    </section>
  );
}

export function Rows({ rows }: { rows: [term: string, value: ReactNode][] }) {
  return (
    <dl className="mt-8 border-t border-line text-[15px]">
      {rows.map(([term, value]) => (
        <div key={term} className="flex justify-between gap-6 border-b border-line py-3">
          <dt className="shrink-0 text-muted">{term}</dt>
          <dd className="text-right tabular-nums">{value}</dd>
        </div>
      ))}
    </dl>
  );
}
