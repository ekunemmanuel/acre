import { ago } from "../src/lib/format";
import { forgotten, site, sleepable, type Tab } from "./tabs";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

async function sleep(tabs: Tab[]) {
  const results = await Promise.allSettled(tabs.map((t) => chrome.tabs.discard(t.id)));
  const failed = results.filter((r) => r.status === "rejected").length;
  $("error").hidden = failed === 0;
  $("error").textContent = `Chrome kept ${failed} of these awake.`;
  await show();
}

async function show() {
  const tabs = await chrome.tabs.query({});
  const awake = sleepable(tabs);
  const old = forgotten(tabs, Date.now());
  const asleep = tabs.filter((t) => t.discarded).length;
  $("summary").textContent = `${tabs.length} tabs open, ${asleep} asleep`;

  const all = $<HTMLButtonElement>("all");
  all.hidden = old.length === 0;
  all.textContent = `Sleep ${old.length} ${old.length === 1 ? "tab" : "tabs"} unused for over an hour`;
  all.onclick = () => void sleep(old);

  $("list").replaceChildren(
    ...awake.map((tab) => {
      const row = document.createElement("li");
      const text = document.createElement("div");
      const title = document.createElement("span");
      const note = document.createElement("span");
      const button = document.createElement("button");
      // Page titles come from websites, so they are only ever set as plain text.
      title.textContent = tab.title || "Untitled";
      note.className = "note";
      note.textContent = [
        site(tab.url),
        tab.lastAccessed ? `used ${ago(tab.lastAccessed / 1000)}` : "",
        tab.pinned ? "pinned" : "",
      ]
        .filter(Boolean)
        .join(" · ");
      button.textContent = "Sleep";
      button.setAttribute("aria-label", `Sleep ${title.textContent}`);
      button.onclick = () => void sleep([tab]);
      text.append(title, note);
      row.append(text, button);
      return row;
    }),
  );
}

void show();
