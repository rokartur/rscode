import { expect, test } from "vitest";

import { benchmark, buildCommands, cost, coverage, parseTables, version } from "./readme";

test("parseTables drops the separator row and the bold marks", () => {
  const [table] = parseTables("text\n| | A |\n|---|---:|\n| Row | **1 s** |\nmore");
  expect(table).toEqual([
    ["", "A"],
    ["Row", "1 s"],
  ]);
});

test("README.md still holds the benchmark the page leads with", () => {
  expect(benchmark.editors[0]).toBe("RSCode");
  expect(benchmark.editors).toHaveLength(3);
  const window = benchmark.rows.find((row) => row.label === "Window with the folder");
  expect(window?.values[0]).toMatch(/^\d+\.\d+ s$/);
  expect(benchmark.setup).toMatch(/^Opening the VS Code .+ median of \d+ runs$/);
  expect(benchmark.files).toMatch(/^[\d,]+$/);
  expect(benchmark.runs).toMatch(/^\d+$/);
});

test("the first viewport's diff has its five rows, short labels and bare units", () => {
  expect(benchmark.lead.map((row) => row.label)).toEqual([
    "Window with the folder",
    "Ready",
    "Peak memory",
    "Idle CPU",
    "Quit",
  ]);
  for (const row of benchmark.lead)
    for (const value of row.values) expect(value).toMatch(/^[\d.]+ (s|MiB|%)$/);
});

test("README.md still holds the version, the build commands and the cost", () => {
  expect(version).toMatch(/^\d+\.\d+\.\d+$/);
  expect(buildCommands.at(-1)).toBe("native/target/release/rscode");
  expect(cost.sessions).toMatch(/^[\d,]+$/);
  expect(cost.tokens).toMatch(/^[\d.]+$/);
  expect(cost.total).toMatch(/^\$[\d,]+$/);
});

test("README.md still holds the coverage counts", () => {
  expect(Number(coverage.matched)).toBeGreaterThan(0);
  expect(Number(coverage.leftOut)).toBeGreaterThan(0);
  expect(coverage.areas.find((area) => area.name === "Window parts")?.matches).toMatch(/^\d+$/);
});
