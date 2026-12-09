import { expect, it } from "vite-plus/test";
import { isTheme, resolve } from "./theme";

it("follows the Mac only on auto", () => {
  expect(resolve("auto", true)).toBe("dark");
  expect(resolve("auto", false)).toBe("light");
  expect(resolve("light", true)).toBe("light");
  expect(resolve("dark", false)).toBe("dark");
});

it("ignores a saved value it doesn't know", () => {
  expect(isTheme("dark")).toBe(true);
  expect(isTheme("sepia")).toBe(false);
  expect(isTheme(null)).toBe(false);
});
