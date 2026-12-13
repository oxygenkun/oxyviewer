// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, it } from "vitest";
import html from "../index.html?raw";
import config from "../src-tauri/tauri.conf.json";

it("starts hidden with the same dark background before and after the app stylesheet loads", () => {
  const [main] = config.app.windows;
  expect(main.visible).toBe(false);
  expect(main.backgroundColor).toBe("#1c1c1e");

  const page = new DOMParser().parseFromString(html, "text/html");
  expect(page.querySelector('meta[name="color-scheme"]')?.getAttribute("content")).toBe("dark");
  expect(page.head.querySelector("style")?.textContent).toContain(`var(--bg, ${main.backgroundColor})`);
  const foundation = readFileSync(join(import.meta.dirname, "styles/foundation.css"), "utf8");
  expect(foundation).toContain(`--color-deepest: ${main.backgroundColor}`);
  expect(foundation).toContain("--bg: var(--color-deepest)");
});
