import type { AssetSummary } from "@/types";

export type CandidatePages = readonly (readonly AssetSummary[])[];

/** React Query structurally shares unchanged pages. A replacement anywhere in
 * the prefix invalidates positions, including changes to a source version. */
export class CandidateCursor {
  private pages: CandidatePages = [];
  private page = 0;
  private index = 0;

  update(pages: CandidatePages): boolean {
    const appended = this.pages.every((page, index) => pages[index] === page);
    this.pages = pages;
    if (!appended) this.rewind();
    return appended;
  }

  rewind() {
    this.page = 0;
    this.index = 0;
  }

  next(): AssetSummary | undefined {
    while (this.page < this.pages.length) {
      const current = this.pages[this.page];
      if (this.index < current.length) return current[this.index++];
      this.page++;
      this.index = 0;
    }
  }
}
