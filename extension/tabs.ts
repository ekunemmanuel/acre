export type Tab = Pick<
  chrome.tabs.Tab,
  "id" | "title" | "url" | "active" | "audible" | "pinned" | "discarded" | "lastAccessed"
>;

const HOUR = 3_600_000;

/** Tabs that could sleep, longest unused first. Never the one in view or one playing sound. */
export function sleepable(tabs: Tab[]): Tab[] {
  return tabs
    .filter((t) => t.id !== undefined && !t.active && !t.audible && !t.discarded)
    .sort((a, b) => (a.lastAccessed ?? Infinity) - (b.lastAccessed ?? Infinity));
}

/** The ones safe to offer all at once: unused for over an hour and not pinned. */
export function forgotten(tabs: Tab[], now: number): Tab[] {
  return sleepable(tabs).filter(
    (t) => !t.pinned && t.lastAccessed !== undefined && now - t.lastAccessed > HOUR,
  );
}

export function site(url = ""): string {
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return "";
  }
}
