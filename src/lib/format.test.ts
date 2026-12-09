import { expect, it } from "vite-plus/test";
import { ago, diskSize, duration, memorySize, share } from "./format";

it("formats sizes", () => {
  expect(diskSize(0)).toBe("0 bytes");
  expect(diskSize(1_500_000_000)).toBe("1.5 GB");
  expect(diskSize(139_000_000_000)).toBe("139 GB");
  expect(diskSize(999_700_000)).toBe("1.0 GB");
  expect(memorySize(16 * 1024 ** 3)).toBe("16.0 GB");
  expect(memorySize(262 * 1024 ** 2)).toBe("262 MB");
});

it("formats shares and times", () => {
  expect(share(1, 1000)).toBe("under 1%");
  expect(share(0, 0)).toBe("0%");
  expect(duration(59)).toBe("less than a minute");
  expect(duration(7200)).toBe("2 hours");
  expect(ago(0)).toBe("unknown");
  expect(ago(100, 100 + 86_400)).toBe("1 day ago");
});
