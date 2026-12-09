import { describe, expect, it } from "vite-plus/test";
import { layout, squarify, type Rect, type Tile } from "./treemap";

const area: Rect = { x: 10, y: 20, w: 800, h: 500 };
const overlap = (a: Rect, b: Rect) =>
  Math.max(0, Math.min(a.x + a.w, b.x + b.w) - Math.max(a.x, b.x)) *
  Math.max(0, Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y));
const tile = (key: string, value: number, children?: Tile[]): Tile => ({
  key,
  label: key,
  value,
  tone: "yours",
  children,
});

describe("squarify", () => {
  const values = [3, 60, 1, 22, 9, 0, 5];
  const rects = squarify(values, area);

  it("gives each value its share of the area, in the same order", () => {
    values.forEach((value, i) => {
      const { w, h } = rects[i]!;
      expect(w * h).toBeCloseTo((value / 100) * area.w * area.h, 3);
    });
  });

  it("stays inside the area and never overlaps", () => {
    rects.forEach((r, i) => {
      expect(r.x).toBeGreaterThanOrEqual(area.x - 0.001);
      expect(r.y).toBeGreaterThanOrEqual(area.y - 0.001);
      expect(r.x + r.w).toBeLessThanOrEqual(area.x + area.w + 0.001);
      expect(r.y + r.h).toBeLessThanOrEqual(area.y + area.h + 0.001);
      rects.slice(i + 1).forEach((other) => expect(overlap(r, other)).toBeLessThan(0.01));
    });
  });

  it("copes with nothing to show", () => {
    expect(squarify([], area)).toEqual([]);
    expect(squarify([0, 0], area).every((r) => r.w === 0)).toBe(true);
    expect(squarify([1], { x: 0, y: 0, w: 0, h: 0 })[0]!.w).toBe(0);
  });
});

describe("layout", () => {
  it("draws children inside their parent", () => {
    const boxes = layout([tile("a", 10, [tile("a1", 6), tile("a2", 4)]), tile("b", 5)], area);
    const a = boxes.find((b) => b.tile.key === "a")!;
    expect(a.framed).toBe(true);
    for (const key of ["a1", "a2"]) {
      const child = boxes.find((b) => b.tile.key === key)!;
      expect(child.depth).toBe(1);
      expect(overlap(a, child)).toBeCloseTo(child.w * child.h, 3);
    }
  });

  it("leaves out boxes too small to see", () => {
    expect(layout([tile("big", 1e9), tile("dust", 1)], area)).toHaveLength(1);
  });
});
