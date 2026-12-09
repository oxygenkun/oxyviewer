import { describe, expect, it } from "vitest";
import { remapMigratedPath, remapMigratedWorkspace } from "./folderMigration";

describe("folder migration workspace", () => {
  it("keeps the active nested directory in a relocated root", () => {
    expect(remapMigratedWorkspace({
      activeRoot: "E:\\DCIM",
      currentDirectories: { "E:\\DCIM": "E:\\DCIM\\100MEDIA", "D:\\Other": "D:\\Other" },
      folderSort: "nameAscending",
    }, { source: "E:\\DCIM", destination: "D:\\Photos\\DCIM" })).toEqual({
      activeRoot: "D:\\Photos\\DCIM",
      currentDirectories: { "D:\\Photos\\DCIM": "D:\\Photos\\DCIM\\100MEDIA", "D:\\Other": "D:\\Other" },
      folderSort: "nameAscending",
    });
  });

  it("follows a moved subfolder and keeps a usable directory for its original root", () => {
    expect(remapMigratedWorkspace({
      activeRoot: "/cards",
      currentDirectories: { "/cards": "/cards/photos/shoot/raw" },
    }, { source: "/cards/photos/shoot", destination: "/photos/shoot" })).toEqual({
      activeRoot: "/photos/shoot",
      currentDirectories: { "/cards": "/cards/photos", "/photos/shoot": "/photos/shoot/raw" },
    });
  });

  it("leaves unrelated active directories and similar prefixes alone", () => {
    const move = { source: "/card/DCIM", destination: "/local/DCIM" };
    expect(remapMigratedPath(move, "/card/DCIM-backup/a.jpg")).toBe("/card/DCIM-backup/a.jpg");
    expect(remapMigratedWorkspace({
      activeRoot: "/card",
      currentDirectories: { "/card": "/card/DCIM-backup" },
    }, move)).toEqual({
      activeRoot: "/card",
      currentDirectories: { "/card": "/card/DCIM-backup", "/local/DCIM": "/local/DCIM" },
    });
  });
});
