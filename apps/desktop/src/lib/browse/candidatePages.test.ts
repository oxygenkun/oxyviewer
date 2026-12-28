import { expect, it } from "vitest";
import type { AssetSummary } from "@/types";
import { CandidateCursor } from "./candidatePages";

it("visits each of 100k entries once across appends and rewinds on an interior replacement", () => {
  const pages: AssetSummary[][] = [];
  const cursor = new CandidateCursor();
  let visits = 0;
  for (let i = 0; i < 200; i++) {
    pages.push(Array.from({ length: 500 }, (_, j) => ({ id: String(i * 500 + j) } as AssetSummary)));
    expect(cursor.update([...pages])).toBe(true);
    while (cursor.next()) visits++;
  }
  expect(visits).toBe(100_000);
  pages[15] = [...pages[15]];
  expect(cursor.update([...pages])).toBe(false);
  expect(cursor.next()?.id).toBe("0");
  expect(cursor.update([])).toBe(false);
  expect(cursor.next()).toBeUndefined();
});
