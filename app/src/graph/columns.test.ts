import { describe, expect, it } from "vitest";
import { clampColumn, columnLimits, graphColumnSizing, visibleOptionalColumns } from "./columns";
import type { Geometry } from "./geometry";

const geometry: Geometry = {
  row: 28, pitch: 22, gutter: 4, node: 22, mergeNode: 12, line: 2, arc: 11,
  refColumn: 130, refColumnMin: 32, refColumnMax: 300, authorColumn: 130, dateColumn: 130, shaColumn: 100, graphColumn: 56, messageColumnMin: 50, hitMin: 24, laneColors: 10,
};

describe("graph column model", () => {
  it("keeps a two-lane graph at 56px and expands only when more lanes need room", () => {
    expect(graphColumnSizing(geometry, 2, {}).graph).toBe(56);
    expect(graphColumnSizing(geometry, 3, {}).graph).toBe(70);
  });
  it("sizes every column from the tokens, the lanes in use, and the saved widths", () => {
    expect(graphColumnSizing(geometry, 3, {})).toEqual({ refs: 130, graph: 70, author: 130, date: 130, sha: 100 });
    expect(graphColumnSizing(geometry, 9, { refs: 200, sha: 80 })).toEqual({ refs: 200, graph: 4 + 9 * 22, author: 130, date: 130, sha: 80 });
  });

  it("uses a saved graph width without covering the message or clipping active lanes", () => {
    expect(graphColumnSizing(geometry, 2, { graph: 120 }, 160).graph).toBe(120);
    expect(graphColumnSizing(geometry, 2, { graph: 180 }, 160).graph).toBe(160);
    expect(graphColumnSizing(geometry, 3, { graph: 56 }, 160).graph).toBe(70);
    expect(graphColumnSizing(geometry, 9, { graph: 56 }, 160).graph).toBe(202);
    expect(columnLimits("graph", geometry, 3, 160)).toEqual({ min: 70, max: 160 });
    expect(clampColumn("graph", 400, geometry, 2, 160)).toBe(160);
  });

  it("clamps a dragged width to the limits of its column", () => {
    expect(columnLimits("refs", geometry)).toEqual({ min: 32, max: 300 });
    expect(clampColumn("refs", 10, geometry)).toBe(32);
    expect(clampColumn("refs", 999, geometry)).toBe(300);
    expect(clampColumn("author", 20.4, geometry)).toBe(32);
    expect(clampColumn("date", 141.6, geometry)).toBe(142);
  });

  it("fits enabled optional columns to available panel width while respecting saved false and narrow windows", () => {
    const defaultShown = { author: true, date: true, sha: false };
    expect(visibleOptionalColumns(defaultShown, {}, geometry, 2, 800, true)).toEqual({ author: true, date: true, sha: false });
    expect(visibleOptionalColumns({ author: false, date: true, sha: false }, {}, geometry, 2, 800, true)).toEqual({ author: false, date: true, sha: false });
    expect(visibleOptionalColumns(defaultShown, {}, geometry, 2, 800, false)).toEqual({ author: false, date: false, sha: false });
    expect(visibleOptionalColumns(defaultShown, {}, geometry, 2, 420, true)).toEqual({ author: true, date: false, sha: false });
    expect(visibleOptionalColumns(defaultShown, {}, geometry, 2, 350, true)).toEqual({ author: false, date: false, sha: false });
    expect(visibleOptionalColumns(defaultShown, { author: 80, date: 70 }, geometry, 2, 420, true)).toEqual({ author: true, date: true, sha: false });
  });
});
