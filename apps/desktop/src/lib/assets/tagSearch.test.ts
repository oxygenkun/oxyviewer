// @vitest-environment jsdom
import { expect, it } from "vitest";
import {
  addLibraryRoot, createCustomTag, deleteCustomTag, getTagBrowsePage, getTagBrowseTree, listAssets,
  getAssetDetails, listCustomTags, onAssetTagsUpdated, removeLibraryRoot, setAssetCustomTag, updateCustomTag,
} from "@/lib/api";
import { useWorkspaceStore } from "@/store";

it("combines filename, subtree AND/OR and paging in the browser demo", async () => {
  const query = { sort: "name" as const, direction: "ascending" as const, pageSize: 250 };
  // Use the demo's root filename search to discover its stable fixture paths.
  const all = await listAssets("demo", "/demo", { ...query, searchScope: "root", search: "." });
  expect(all.items.length).toBeGreaterThan(1);
  const [a, b] = all.items;
  const directory = a.path.slice(0, a.path.lastIndexOf("/"));
  const parent = await createCustomTag(undefined, "Search test parent");
  const child = await createCustomTag(parent.id, "Leaf");
  const other = await createCustomTag(undefined, "Search test other");
  await setAssetCustomTag([a.path], child.id, true);
  await setAssetCustomTag([a.path, b.path], other.id, true);
  const scoped = { ...query, searchScope: "root", search: "." } as const;
  const tagged = await listAssets("demo", "/demo", { ...scoped, tagPresence: "tagged" });
  expect(tagged.items).toEqual([a, b]);
  const untagged = await listAssets("demo", "/demo", { ...scoped, tagPresence: "untagged" });
  expect(untagged.items).toEqual(all.items.slice(2));
  const selected = await listAssets("demo", directory, { ...query, tagIds: [parent.id, other.id] });
  expect(selected.items.map((asset) => asset.id)).toEqual([a.id]);
  expect((await listAssets("demo", directory, { ...query, tagIds: [parent.id], search: "does-not-exist" })).total).toBe(0);
  const any = await listAssets("demo", directory, { ...query, tagIds: [parent.id, other.id], tagMatch: "any", pageSize: 1 });
  expect(any.items).toHaveLength(1);
  expect(any.total).toBe([a, b].filter((asset) => asset.path.slice(0, asset.path.lastIndexOf("/")) === directory).length);
  await updateCustomTag(child.id, other.id, "Renamed");
  expect((await listCustomTags()).find((tag) => tag.id === child.id)?.path).toContain("Renamed");
  expect((await listAssets("demo", directory, { ...query, tagIds: [parent.id] })).total).toBe(0);
  expect((await listAssets("demo", directory, { ...query, tagIds: [child.id] })).total).toBe(1);
  await deleteCustomTag(other.id); await deleteCustomTag(parent.id);
  expect((await listAssets("demo", directory, { ...query, tagIds: [child.id] })).total).toBe(0);
});

it("only lists roots with matching photos on the tag tree home page", async () => {
  const root = "/demo/Field Notes";
  const empty = "/demo/Empty";
  await addLibraryRoot(root);
  await addLibraryRoot(empty);
  const tag = await createCustomTag(undefined, "Coast test");
  try {
    await setAssetCustomTag([`${root}/Trips/Coast/proof-select.jpg`], tag.id, true);
    const tree = await getTagBrowseTree();
    expect(tree.roots).toContain(empty);
    const page = await getTagBrowsePage({
      revision: tree.revision, layout: "tree", directory: null, root: null,
      tagKey: tag.path.toLowerCase(), search: null, tagKeys: [], tagMatch: "all",
      sort: "name", direction: "ascending", minimumRating: null, colorLabels: [], pickLabels: [],
    }, 0);
    expect(page).toMatchObject({
      items: [{ type: "folder", folder: { path: root, count: 1 } }], total: 1, nextCursor: null,
    });
  } finally {
    await deleteCustomTag(tag.id);
    await removeLibraryRoot(empty);
    await removeLibraryRoot(root);
  }
});

it("filters newly observed embedded keywords once and preserves rating filters", async () => {
  const root = "/demo/Field Notes";
  const query = { sort: "name", direction: "ascending", pageSize: 250, minimumRating: 3 } as const;
  const before = await listAssets("demo", root, query);
  const photo = before.items.find(asset => asset.kind === "heif")!;
  const updates: (string | null)[] = [];
  const unsubscribe = await onAssetTagsUpdated(path => updates.push(path));
  try {
    await getAssetDetails(photo);
    await getAssetDetails(photo);
    expect(updates).toEqual([photo.path]);
    expect((await listAssets("demo", root, { ...query, tagPresence: "tagged" })).items).toEqual([photo]);
    const after = await listAssets("demo", root, { ...query, tagPresence: "untagged" });
    expect(after.items).toEqual(before.items.filter(asset => asset.id !== photo.id));
    expect((await listAssets("demo", root, query)).items).toEqual(before.items);
  } finally {
    unsubscribe();
  }
});

it("clears only search intent, leaving the second filter row unchanged", () => {
  useWorkspaceStore.setState({ search: "coast", tagIds: [1], minimumRating: 4, colorLabels: ["Red"], pickLabels: ["accepted"] });
  useWorkspaceStore.getState().clearSearch();
  expect(useWorkspaceStore.getState()).toMatchObject({ search: "", tagIds: [], minimumRating: 4, colorLabels: ["Red"], pickLabels: ["accepted"] });
});
