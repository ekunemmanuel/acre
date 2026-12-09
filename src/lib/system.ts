/** Which computer Acre is on, and what things are called there. */
export const isWindows =
  typeof navigator !== "undefined" && navigator.userAgent.includes("Windows");

export const words = isWindows
  ? { computer: "PC", system: "Windows", files: "File Explorer", trash: "Recycle Bin" }
  : { computer: "Mac", system: "macOS", files: "Finder", trash: "Trash" };
