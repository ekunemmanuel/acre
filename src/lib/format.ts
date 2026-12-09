import { isWindows } from "./system";

const UNITS = ["bytes", "KB", "MB", "GB", "TB"];

function scaled(bytes: number, step: number): string {
  let value = Math.max(0, bytes);
  let unit = 0;
  // 999.6 MB would otherwise round to "1000 MB".
  while (value >= step - 0.5 && unit < UNITS.length - 1) {
    value /= step;
    unit++;
  }
  const digits = unit >= 3 && value < 100 ? 1 : 0;
  return `${value.toFixed(digits)} ${UNITS[unit]}`;
}

/** Storage, counted like the computer's own file manager: thousands on a Mac, 1024s on Windows. */
export const diskSize = (bytes: number) => scaled(bytes, isWindows ? 1024 : 1000);

/** Memory, counted in 1024s like Activity Monitor. */
export const memorySize = (bytes: number) => scaled(bytes, 1024);

export const count = (n: number) => n.toLocaleString("en-GB");

export function share(part: number, whole: number): string {
  const percent = whole > 0 ? (part / whole) * 100 : 0;
  return percent > 0 && percent < 1 ? "under 1%" : `${Math.round(percent)}%`;
}

export function duration(seconds: number): string {
  const steps: [number, string][] = [
    [31_536_000, "year"],
    [2_592_000, "month"],
    [86_400, "day"],
    [3600, "hour"],
    [60, "minute"],
  ];
  for (const [size, name] of steps) {
    const n = Math.floor(seconds / size);
    if (n >= 1) return `${n} ${name}${n === 1 ? "" : "s"}`;
  }
  return "less than a minute";
}

export const ago = (unixSeconds: number, now = Date.now() / 1000) =>
  unixSeconds > 0 ? `${duration(Math.max(0, now - unixSeconds))} ago` : "unknown";
