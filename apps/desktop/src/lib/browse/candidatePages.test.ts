import { expect, it } from "vitest";
import type { AssetSummary } from "@/types";
import { CandidateCursor } from "./candidatePages";

it("visits each of 100k entries once across appends and resumes at the first changed page", () => {
  const pages: AssetSummary[][] = [];
  const cursor = new CandidateCursor();
  let visits = 0;
  for (let i = 0; i < 200; i++) {
    pages.push(Array.from({ length: 500 }, (_, j) => ({ id: String(i * 500 + j) } as AssetSummary)));
    expect(cursor.update([...pages])).toBe(i);
    while (cursor.next()) visits++;
  }
  expect(visits).toBe(100_000);
  pages[15] = [...pages[15]];
  expect(cursor.update([...pages])).toBe(15);
  expect(cursor.next()?.id).toBe("7500");
  expect(cursor.update([])).toBe(0);
  expect(cursor.next()).toBeUndefined();
});

it("keeps a partial page across jumps and checks the replacement when the cursor reaches it", () => {
  const prefix = Array.from({ length: 50_000 }, (_, id) => ({ id: String(id) } as AssetSummary));
  const distant = [{ id: "90000" } as AssetSummary];
  const replacement = [{ id: "80000" } as AssetSummary];
  const cursor = new CandidateCursor();
  cursor.update([prefix, distant]);
  for (let i = 0; i < prefix.length - 1; i++) cursor.next();
  expect(cursor.update([prefix, replacement])).toBe(1);
  expect(cursor.next()).toBe(prefix.at(-1));
  expect(cursor.next()).toBe(replacement[0]);
  expect(cursor.update([prefix, distant])).toBe(1);
  expect(cursor.next()).toBe(distant[0]);
  expect(cursor.next()).toBeUndefined();
  expect(cursor.update([prefix])).toBe(1);
  expect(cursor.next()).toBeUndefined();
  cursor.rewind();
  expect(cursor.next()).toBe(prefix[0]);
});
