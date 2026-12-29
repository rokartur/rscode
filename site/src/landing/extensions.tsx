import { api, measured } from "./facts";
import { Rows, Section } from "./section";
import { at } from "./stage";

const calls = [
  ["registerHoverProvider", "Editor"],
  ["createTreeView", "Side Bar"],
  ["createSourceControl", "Source Control"],
  ["startDebugging", "Run and Debug"],
] as const;
const row = 74;

export function Extensions() {
  return (
    <Section
      id="extensions"
      title="Your extensions run unchanged."
      lede="RSCode runs VS Code's own extension host, on Bun. An extension calls the API it always called, and a Rust workbench answers."
      note={`${api[1]} of the ${api[1] + api[2]} Extension API parts match VS Code 1.151.0. The ledger lists the gaps.`}
    >
      <Rows
        rows={[
          ["Default gallery", "Open VSX"],
          ["More stores", "VS Code galleries, Zed themes"],
          ["Import from VS Code", "Settings, shortcuts, extensions"],
        ]}
      />
    </Section>
  );
}

export function HostScene() {
  return (
    <>
      <div className="item slab w-[560px] px-9 pt-8 pb-4" style={at({ x: -285, z: 70 })}>
        <p className="text-[34px]/tight font-medium tracking-[-0.025em]">Extension host</p>
        <p className="mb-6 text-xl text-muted">Bun, {measured.host} MiB at 90 seconds</p>
        {calls.map(([call]) => (
          <p
            key={call}
            style={{ height: row }}
            className="flex items-center border-t border-white/10 font-mono text-[25px]"
          >
            {call}
          </p>
        ))}
      </div>
      {calls.map(([call], index) => (
        <div
          key={call}
          className="item wire"
          style={at({ x: 70, y: -48 + index * row, z: 70, delay: 0.25 + index * 0.2 })}
        />
      ))}
      <div
        className="item slab w-[390px] px-9 pt-8 pb-4"
        style={at({ x: 340, z: 70, delay: 0.15 })}
      >
        <p className="text-[34px]/tight font-medium tracking-[-0.025em]">Workbench</p>
        <p className="mb-6 text-xl text-muted">Rust and GPUI</p>
        {calls.map(([call, answer]) => (
          <p
            key={call}
            style={{ height: row }}
            className="flex items-center border-t border-white/10 text-[26px] tracking-[-0.015em]"
          >
            {answer}
          </p>
        ))}
      </div>
    </>
  );
}
