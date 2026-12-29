import { benchmark, measured } from "./facts";
import { Rows, Section } from "./section";
import { at } from "./stage";

const { rscode, zed, vscode } = benchmark;
const layer = 64;
// World pixels from one cube to the next, and the gap in it. `.cubes` in landing.css draws the same.
const step = 24;
const gap = 3;
const towers = [
  { ...vscode, x: -330, y: -40, fill: "" },
  { ...rscode, x: 0, y: 40, fill: "[--fill:var(--color-spark)]" },
  { ...zed, x: 330, y: 120, fill: "" },
];
const mib = (value: number) => `${value.toLocaleString("en-US")} MiB`;

export function Memory() {
  return (
    <Section
      id="memory"
      title="One cube is one mebibyte."
      lede={`These towers are the peak memory of each editor with the VS Code source open. Every layer holds ${layer} MiB, and RSCode needs a fifth of VS Code's.`}
      note={`Peak footprint of the same runs. RSCode's includes the extension host, ${measured.host} MiB at 90 seconds. Zed uses the least of the three and has no VS Code extension host.`}
    >
      <Rows rows={[vscode, rscode, zed].map(({ name, peak }) => [name, mib(peak)])} />
    </Section>
  );
}

export function MemoryScene() {
  return towers.map(({ name, peak, x, y, fill }) => (
    <div key={name} className={fill}>
      {boxesOf(peak).map(({ level, faces }) => (
        <div
          key={level}
          className="item cubes"
          style={at({ x: x - 96, y: y - 96, z: 3 + level * step, delay: level * 0.014 })}
        >
          {faces
            .filter(([, , , , width, height]) => width && height)
            .map(([side, column, row, up, width, height], index) => (
              <i
                key={index}
                data-side={side}
                style={{
                  width: width * step - gap,
                  height: height * step - (side === "top" ? gap : 0),
                  transform: `translate3d(${edge(column, side === "right")}px, ${edge(row, side === "front" || side === "right")}px, ${up * step - gap}px) var(--rotate)`,
                }}
              />
            ))}
        </div>
      ))}
      <div
        className="item rounded-2xl bg-page px-5 py-3 text-center whitespace-nowrap"
        style={at({ x, y: y + 176, z: 4 })}
      >
        <p className="text-[30px]/tight font-medium tracking-[-0.02em]">{name}</p>
        <p className="text-2xl text-muted tabular-nums">{mib(peak)}</p>
      </div>
    </div>
  ));
}

// A face on the far side of its cubes ends where they do, before the gap.
const edge = (cubes: number, far: boolean) => cubes * step - (far ? gap : 0);

// Side, column, row and height of the corner a face hangs from, then its width and height, all in cubes.
type Face = [side: "top" | "front" | "left" | "right", number, number, number, number, number];

/**
 * The outside of a tower of `count` cubes, in boxes of five layers. The last box carries the unfinished layer.
 * No face is behind another: Firefox paints hidden faces of a stepped tower over the visible ones.
 */
function boxesOf(count: number) {
  const full = Math.floor(count / layer);
  const rows = Math.floor((count % layer) / 8);
  const rest = count % 8;
  const started = rows + (rest ? 1 : 0);
  const base = Math.floor((full - 1) / 5) * 5;
  const boxes: { level: number; faces: Face[] }[] = [];
  for (let level = 0; level <= base; level += 5) {
    const layers = Math.min(5, full - level);
    boxes.push({
      level,
      faces: [
        ["front", 0, 8, layers, 8, layers],
        ["right", 8, 8, layers, 8, layers],
        ["left", 0, 0, layers, 8, layers],
      ],
    });
  }
  const low = full - base;
  const high = low + 1;
  boxes
    .at(-1)!
    .faces.push(
      ["top", 0, started, low, 8, 8 - started],
      ["top", rest, rows, low, rest && 8 - rest, 1],
      ["top", 0, 0, high, 8, rows],
      ["top", 0, rows, high, rest, 1],
      ["front", 0, started, high, rest, 1],
      ["front", rest, rows, high, rows && 8 - rest, 1],
      ["right", 8, rows, high, rows, 1],
      ["right", rest, started, high, rest && 1, 1],
      ["left", 0, 0, high, started, 1],
    );
  return boxes;
}
