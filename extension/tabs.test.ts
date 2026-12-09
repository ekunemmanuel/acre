import { expect, it } from "vite-plus/test";
import { forgotten, site, sleepable, type Tab } from "./tabs";

const NOW = 1_000_000_000;
const tab = (id: number, minutesAgo: number, more: Partial<Tab> = {}): Tab => ({
  id,
  active: false,
  audible: false,
  pinned: false,
  discarded: false,
  lastAccessed: NOW - minutesAgo * 60_000,
  ...more,
});
const ids = (tabs: Tab[]) => tabs.map((t) => t.id);

it("leaves out tabs in view, playing sound or already asleep", () => {
  const tabs = [
    tab(1, 5),
    tab(2, 300),
    tab(3, 400, { active: true }),
    tab(4, 400, { audible: true }),
    tab(5, 400, { discarded: true }),
  ];
  expect(ids(sleepable(tabs))).toEqual([2, 1]);
});

it("offers only old, unpinned tabs all at once", () => {
  const tabs = [
    tab(1, 59),
    tab(2, 61),
    tab(3, 500, { pinned: true }),
    tab(4, 0, { lastAccessed: undefined }),
  ];
  expect(ids(forgotten(tabs, NOW))).toEqual([2]);
});

it("shortens addresses", () => {
  expect(site("https://www.example.com/a?b=c")).toBe("example.com");
  expect(site("not a url")).toBe("");
});
