/** Nested boxes where area is proportional to value (squarified treemap). */

export type Tone = "yours" | "safe" | "check" | "elsewhere" | "keep";

export interface Tile {
  key: string;
  label: string;
  value: number;
  tone: Tone;
  children?: Tile[];
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Box extends Rect {
  tile: Tile;
  depth: number;
  /** Has a title strip with its contents drawn below. */
  framed: boolean;
}

/** Splits `area` between `values`, keeping the boxes as square as possible. Same order back. */
export function squarify(values: number[], area: Rect): Rect[] {
  const out: Rect[] = values.map(() => ({ x: area.x, y: area.y, w: 0, h: 0 }));
  const order = values
    .map((value, index) => ({ value, index }))
    .filter((v) => v.value > 0)
    .sort((a, b) => b.value - a.value);
  const total = order.reduce((sum, v) => sum + v.value, 0);
  if (total <= 0 || area.w <= 0 || area.h <= 0) return out;

  const scale = (area.w * area.h) / total;
  let { x, y, w, h } = area;
  let start = 0;
  while (start < order.length) {
    const side = Math.min(w, h);
    if (side <= 0) break;
    let end = start;
    let sum = 0;
    let worst = Infinity;
    while (end < order.length) {
      const next = sum + order[end]!.value * scale;
      const thickness = next / side;
      const longest = (order[start]!.value * scale) / thickness;
      const shortest = (order[end]!.value * scale) / thickness;
      const ratio = Math.max(
        longest / thickness,
        thickness / longest,
        shortest / thickness,
        thickness / shortest,
      );
      if (ratio > worst) break;
      worst = ratio;
      sum = next;
      end++;
    }
    const thickness = sum / side;
    let along = 0;
    for (let i = start; i < end; i++) {
      const { value, index } = order[i]!;
      const length = (value * scale) / thickness;
      out[index] =
        w >= h
          ? { x, y: y + along, w: thickness, h: length }
          : { x: x + along, y, w: length, h: thickness };
      along += length;
    }
    if (w >= h) {
      x += thickness;
      w -= thickness;
    } else {
      y += thickness;
      h -= thickness;
    }
    start = end;
  }
  return out;
}

const GAP = 2;
const PAD = 3;
const TITLE = 20;
const SMALLEST = 3;

/** Every box to draw, parents before their children. */
export function layout(tiles: Tile[], area: Rect, depth = 0): Box[] {
  const rects = squarify(
    tiles.map((t) => t.value),
    area,
  );
  const boxes: Box[] = [];
  tiles.forEach((tile, i) => {
    const r = rects[i]!;
    const box = { x: r.x, y: r.y, w: r.w - GAP, h: r.h - GAP };
    if (box.w < SMALLEST || box.h < SMALLEST) return;
    const framed = !!tile.children?.length && box.w > 56 && box.h > TITLE + 24;
    boxes.push({ ...box, tile, depth, framed });
    if (framed) {
      const inside = {
        x: box.x + PAD,
        y: box.y + TITLE,
        w: box.w - PAD * 2 + GAP,
        h: box.h - TITLE - PAD + GAP,
      };
      boxes.push(...layout(tile.children!, inside, depth + 1));
    }
  });
  return boxes;
}
