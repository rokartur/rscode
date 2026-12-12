import readme from "../../README.md?raw";

// README.md is the one source of the site's numbers: a renamed table or sentence fails the build here.
const tables = parseTables(readme);
const [benchmarkHead, ...benchmarkRows] = tableWith("RSCode");
const costRows = tableWith("Cost");
const [, ...areaRows] = tableWith("Matches 1:1");

export const version = match(/VS Code (\d+\.\d+\.\d+) rebuilt/)[1];

// The five rows the first viewport leads with, under the short labels its diff has room for.
const leadLabels = [
  "Window with the folder",
  "Ready (CPU settled)",
  "Peak memory (footprint, all processes)",
  "Idle CPU, 60 to 90 s after launch",
  "Quit",
];

export const benchmark = {
  editors: benchmarkHead.slice(1),
  rows: benchmarkRows.map(([label, ...values]) => ({ label, values })),
  lead: benchmarkRows
    .filter(([label]) => leadLabels.includes(label))
    .map(([label, ...values]) => ({
      label: label.split(/ \(|,/)[0],
      values: values.map((value) => value.replace(" of a core", "")),
    })),
  setup: sentence(/^Opening the VS Code .+ runs:$/m).slice(0, -1),
  files: match(/\(([\d,]+) files\)/)[1],
  runs: match(/median of (\d+) runs/)[1],
};

export const buildCommands = match(/```sh\n([\s\S]+?)\n```/)[1].split("\n");

export const cost = {
  sessions: match(/in ([\d,]+) sessions/)[1],
  tokens: match(/([\d.]+) billion tokens/)[1],
  total: costRows[costRows.length - 1][6],
};

const [, matched, covered] = match(/(\d+) of the (\d+) parts/);
export const coverage = {
  matched,
  covered,
  leftOut: match(/(\d+) more parts are left out/)[1],
  areas: areaRows
    .filter(([what]) => what !== "All")
    .map(([what, matches, , leftOut]) => {
      const [name, examples] = what.split(": ");
      return { name, examples, matches, leftOut };
    }),
};

export function parseTables(markdown: string) {
  const found: string[][][] = [];
  let table: string[][] | undefined;
  for (const line of markdown.split("\n")) {
    if (!line.startsWith("|")) {
      table = undefined;
      continue;
    }
    if (!table) {
      table = [];
      found.push(table);
    }
    const cells = line
      .split("|")
      .slice(1, -1)
      .map((cell) => cell.replaceAll("**", "").trim());
    if (!cells.every((cell) => /^:?-+:?$/.test(cell))) table.push(cells);
  }
  return found;
}

function tableWith(column: string) {
  const table = tables.find(([head]) => head.includes(column));
  if (!table) throw new Error(`README.md has no table with a "${column}" column`);
  return table;
}

function match(pattern: RegExp) {
  const found = readme.match(pattern);
  if (!found) throw new Error(`README.md has no text matching ${pattern}`);
  return found;
}

function sentence(pattern: RegExp) {
  return match(pattern)[0];
}
