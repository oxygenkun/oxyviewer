import type { AssetSummary } from "@/types";

export type CandidatePages = readonly (readonly AssetSummary[])[];

/** React Query structurally shares unchanged pages. A jump can replace the
 * distant pages without changing any of the sequential prefix. */
export class CandidateCursor {
  private pages: CandidatePages = [];
  private page = 0;
  private index = 0;

  get pageIndex() { return this.page; }

  /** Return the number of unchanged leading pages, including unread ones. */
  update(pages: CandidatePages): number {
    let shared = 0;
    while (shared < this.pages.length && this.pages[shared] === pages[shared]) shared++;
    this.pages = pages;
    if (this.page >= shared) {
      this.page = shared;
      this.index = 0;
    }
    return shared;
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
