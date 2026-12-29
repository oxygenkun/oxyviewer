import type { RootRelocationPlan, RootRelocationResult } from "@/types";
import type { TagBrowseFolder, TagBrowsePage, TagBrowseQuery, TagBrowseTree, TagScanStatus } from "@/types";
import { filterAndSortAssets, matchesAssetMarkings } from "@/lib/assets/assetFiltering";

import type { FolderMigrationStatus, InputConfig } from "@/generated/contracts";
import type { GlobalPerson,PersonTuple,FolderPeopleWorkspace,PersonBox } from "@/types";

const demoGlobalPeople:GlobalPerson[]=[];
const demoGlobalWorkspaces=new Map<string,FolderPeopleWorkspace>();
export async function getGlobalPersonFolders(personId: string, offset = 0, limit = 24): Promise<import("./peopleContracts").GlobalPersonFolders> {
  if (isTauri()) return invoke("get_global_person_folders", { personId, offset, limit });
  const folders = [...demoGlobalWorkspaces.values()].map(w => {
    const tuples = [...new Map(w.groups.flatMap(g => g.members).filter(t => t.personId === personId && t.decision === "belongs").map(t => [t.id, t])).values()];
    return { folderPath: w.folderPath, coverAssetPath: tuples.map(t => t.assetPath).sort()[0] ?? "", photoCount: new Set(tuples.map(t => t.assetPath)).size, instanceCount: tuples.length };
  }).filter(f => f.instanceCount > 0).sort((a, b) => a.folderPath < b.folderPath ? -1 : a.folderPath > b.folderPath ? 1 : 0);
  return { folders: folders.slice(offset, offset + Math.max(1, Math.min(60, limit))), total: folders.length };
}
export async function getGlobalPersonGallery(personId: string, offset = 0, limit = 24): Promise<import("./peopleContracts").GlobalPersonGallery> {
  if (isTauri()) return invoke("get_global_person_gallery", { personId, offset, limit });
  const tuples = [...new Map([...demoGlobalWorkspaces.values()].flatMap(w => w.groups.flatMap(g => g.members)).filter(t => t.personId === personId && t.decision === "belongs").map(t => [t.id, t])).values()];
  return { tuples: structuredClone(tuples.slice(offset, offset + Math.max(1, Math.min(60, limit)))), total: tuples.length, folderCount: new Set(tuples.map(t => t.assetPath.replace(/[\\/][^\\/]+$/, ""))).size };
}
export async function listGlobalPeople():Promise<GlobalPerson[]>{return isTauri()?invoke("list_global_people"):structuredClone(demoGlobalPeople);}
export async function getFolderPeopleWorkspace(folderPath:string):Promise<FolderPeopleWorkspace>{
  if(isTauri())return invoke("get_folder_people_workspace",{folderPath});
  return structuredClone(demoGlobalWorkspaces.get(folderPath)??{folderPath,revision:"demo",groups:[],unknownCount:0,knownCount:0,noFaceCount:0,unavailableCount:0,hasAnalysis:false,notice:"在桌面应用中运行本地识别；人物资料全 App 共用。"});
}
export async function saveGlobalPerson(displayName:string,person?:GlobalPerson):Promise<GlobalPerson>{
  if(isTauri())return invoke("save_global_person",{input:{id:person?.id??null,displayName,expectedRevision:person?.revision??0,requestId:crypto.randomUUID()}});
  const result={id:person?.id??crypto.randomUUID(),displayName,revision:(person?.revision??0)+1,referenceInstanceIds:person?.referenceInstanceIds??[],tagId:person?.tagId??null};
  const at=demoGlobalPeople.findIndex(p=>p.id===result.id);if(at<0)demoGlobalPeople.push(result);else demoGlobalPeople[at]=result;return structuredClone(result);
}
export async function reviewPersonTuples(workspace:FolderPeopleWorkspace,tuples:PersonTuple[],personId:string,decision:PersonReviewDecision,replaceConfirmed=false):Promise<number>{
  if(!isTauri())throw new Error("请在桌面应用中审阅本地人物实例");
  return invoke("review_person_tuples",{input:{folderPath:workspace.folderPath,workspaceRevision:workspace.revision,tuples,personId,decision,replaceConfirmed,requestId:crypto.randomUUID()}});
}
export async function setGlobalPersonReference(person:GlobalPerson,instanceId:string,enabled:boolean):Promise<void>{
  if(!isTauri())throw new Error("请在桌面应用中设置人物参考");
  return invoke("set_global_person_reference",{input:{personId:person.id,instanceId,enabled,expectedRevision:person.revision,requestId:crypto.randomUUID()}});
}
export async function setGlobalPersonTag(person:GlobalPerson,tagId:number|null):Promise<void>{
  if(!isTauri())throw new Error("请在桌面应用中同步人物标签");
  return invoke("set_global_person_tag",{input:{personId:person.id,tagId,expectedRevision:person.revision,requestId:crypto.randomUUID()}});
}
export async function getGlobalPersonReferences(personId:string):Promise<PersonTuple[]>{return isTauri()?invoke("get_global_person_references",{personId}):[];}
export async function startPeopleGrouping(sessionId:string,folderPath:string,personIds:string[]|null,similarity:number,refreshFeatures=false):Promise<void>{
  if(!isTauri())throw new Error("请在桌面应用中运行人物分组");
  return invoke("start_people_grouping",{sessionId,refreshFeatures,input:{folderPath,personIds,similarity,requestId:crypto.randomUUID()}});
}
export async function getPersonTupleAsset(path:string):Promise<AssetSummary>{
  if(!isTauri()){const asset=demoAssets.find(a=>a.path===path);if(asset)return asset;throw new Error("照片不可用");}
  return invoke("get_person_tuple_asset",{path});
}
export async function savePersonTupleGeometry(folderPath:string,asset:AssetSummary,faceBox:PersonBox|null,bodyBox:PersonBox|null,tuple?:PersonTuple):Promise<PersonTuple>{
  if(!isTauri())throw new Error("请在桌面应用中标记本地人物实例");
  return invoke("save_person_tuple_geometry",{input:{folderPath,assetPath:asset.path,instanceId:tuple?.id??null,expectedRevision:tuple?.revision??0,sourceRevision:`${asset.sizeBytes}:${asset.modifiedAtMs}`,faceBox,bodyBox,requestId:crypto.randomUUID()}});
}
import type { PersonModelStatus, PersonOperationStatus } from "@/types";

export async function getPersonModels(): Promise<PersonModelStatus[]> {
  if (!isTauri()) return [{ id: "demo", name: "人物识别模型", sizeBytes: 0, installed: false, downloadAvailable: false, sourceUrl: "", usage: "请在桌面应用中下载模型并识别本地照片。", error: null }];
  return invoke("get_person_models");
}

export async function getPersonOperation(): Promise<PersonOperationStatus | null> {
  if (!isTauri()) return null;
  return invoke("get_person_operation");
}

export async function downloadPersonModel(modelId: string): Promise<void> {
  if (!isTauri()) throw new Error("请在桌面应用中下载模型");
  await invoke("start_person_model_download", { modelId, requestId: crypto.randomUUID() });
}

export async function importPersonModel(modelId: string): Promise<boolean> {
  if (!isTauri()) throw new Error("请在桌面应用中导入模型");
  const path = await open({ multiple: false, directory: false, filters: [{ name: "ONNX", extensions: ["onnx"] }] });
  if (!path) return false;
  await invoke("import_person_model", { modelId, path, requestId: crypto.randomUUID() });
  return true;
}

export async function cancelPersonOperation(operationId: string): Promise<void> {
  if (isTauri()) await invoke("cancel_person_operation", { operationId });
}
import { embeddedOnlyTagPaths, normalizeCustomTag } from "@/lib/assets/tagTree";
import { retainMediaResource, releaseUnretainedMediaResource } from "@/lib/cache/mediaResourceLease";
import { Channel } from "@tauri-apps/api/core";
import { invoke } from "./desktopInvoke";
import type { HeifBaseReady } from "@/types";
import { beginAssetDragSession } from "@/lib/assets/assetDragSession";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  PersonReviewDecision,
  AboutLink,
  AppInfo,
  ExternalAppSettings,
  ExternalOpenResult,
  RawDecoderStatus,
  UpdateStatus,
  AssetDetails,
  AssetKind,
  AssetQuery,
  AssetSummary,
  BurstGroup,
  CacheSettings,
  DirectorySearchResult,
  DirectoryBrowseProgress,
  DirectorySummary,
  DirectoryTreeNode,
  DirectoryTreeSnapshot,
  FolderSession,
  HeifCapabilities,
  HeifFullPresentation,
  ImageProjection,
  LibraryIndexUpdate,
  ExiftoolStatus,
  EmbeddedSyncProgress,
  EmbeddedSyncResult,
  FileDeletionMode,
  MetadataPatch,
  MetadataProjection,
  MetadataRequestPriority,
  Page,
  PerfScenario,
  PreviewPriority,
  PreviewOmittedPolicy,
  PreviewResult,
  PreviewScheduleIntent,
  RenderLevel,
  SchedulePlacement,
  AssetTagAssignment,
  AssetTagAssignmentsByPath,
  CustomTag,
  DebugQueueSnapshot,
  TagDeleteImpact,
  TagSyncStatus,
  WindowDragEvent,
} from "@/types";

function demoEffectiveTagIds(path: string): Set<number> {
  return new Set(demoAssetTags.get(path) ?? []);
}

import {
  getFolderThumbnail, getFolderThumbnailGeneration, joinFolderThumbnailLoad, startFolderThumbnailLoad,
} from "@/lib/cache/folderThumbnailCache";
import { browserPreloadQueue, orderedPriorityWeight } from "@/lib/preview/previewQueue";
import { acceptImageProjection, getImageProjection, noteSelectedFullResponse, type FullSource } from "@/lib/projection/imageProjection";
import { imageSourceKey } from "@/lib/preview/preview";
import { mediaProtocolUrl } from "@/lib/media/mediaProtocolUrl";
import { acceptMetadataProjection } from "@/lib/projection/metadataProjection";
import { isPerfActive, perfMark, zoomSelectionFor } from "@/lib/diagnostics/perfProbe";
import { recordBrowseTiming } from "@/lib/diagnostics/browseDiagnostics";
import { beginPreviewDebug } from "@/lib/diagnostics/previewDebug";
import { sharedThumbnailRequests } from "@/lib/preview/sharedThumbnailRequests";

function cancelGeneratedPreviewRequest(
  asset: AssetSummary,
  level: RenderLevel,
  requestId: string,
): void {
  void invoke("cancel_preview_request", {
    path: asset.path,
    level,
    requestId,
  }).catch(() => undefined);
}

const demoNames: Array<[string, AssetKind, number]> = [
  ["DSC_4281.NEF", "raw", 42_840_312],
  ["coastline-dawn.CR3", "raw", 51_220_840],
  ["quiet-corner.jpg", "jpeg", 8_340_120],
  ["IMG_7844.HEIC", "heif", 5_892_401],
  ["field-notes.ARW", "raw", 46_270_032],
  ["studio-portrait.jpg", "jpeg", 12_420_119],
  ["night-platform.DNG", "raw", 62_992_811],
  ["water-study.jpg", "jpeg", 9_871_421],
  ["IMG_7912.HEIC", "heif", 6_228_830],
  ["IMG_7920.HIF", "heif", 6_520_440],
  ["market-light.RAF", "raw", 53_009_210],
  ["silver-grain.jpg", "jpeg", 11_084_120],
  ["still-life.ORF", "raw", 24_340_091],
  ["blue-hour.RW2", "raw", 37_771_400],
  ["archive-scan.tiff", "tiff", 88_770_100],
  ["contact-sheet.webp", "webp", 3_120_889],
  ["proof-select.jpg", "jpeg", 10_840_204],
  ["mountain-air.NEF", "raw", 41_128_991],
  ["window-light.jpg", "jpeg", 7_029_402],
];

const demoRoot = "/demo/Field Notes";
const demoDirectories: DirectorySummary[] = [
  { path: `${demoRoot}/Portraits`, name: "Portraits", hasChildren: true },
  { path: `${demoRoot}/Trips`, name: "Trips", hasChildren: true },
  { path: `${demoRoot}/Trips/Coast`, name: "Coast", hasChildren: true },
];
let demoTreeRevision = 0;
const demoDirectoryTrees = new Map<string, DirectoryTreeSnapshot>();
let demoTagId = 3;
let demoTags: CustomTag[] = [
  { id: 1, name: "人物", path: "人物", sortOrder: 0 },
  { id: 2, parentId: 1, name: "家人", path: "人物|家人", sortOrder: 0 },
];
const demoAssetTags = new Map<string, Set<number>>();

function demoTreeChildren(path: string, previous: DirectoryTreeNode[] = []): DirectoryTreeNode[] {
  const previousByPath = new Map(previous.map((node) => [node.entry.path, node]));
  return demoDirectories
    .filter((entry) => entry.path.slice(0, entry.path.lastIndexOf("/")) === path)
    .map((entry) => previousByPath.get(entry.path) ?? {
      entry,
      expanded: false,
      children: null,
    });
}

function findDemoTreeNode(node: DirectoryTreeNode, path: string): DirectoryTreeNode | undefined {
  if (node.entry.path === path) return node;
  return node.children?.map((child) => findDemoTreeNode(child, path)).find(Boolean);
}

function cloneDemoTree(snapshot: DirectoryTreeSnapshot): DirectoryTreeSnapshot {
  const cloneNode = (node: DirectoryTreeNode): DirectoryTreeNode => ({
    entry: { ...node.entry },
    expanded: node.expanded,
    children: node.children?.map(cloneNode) ?? null,
  });
  return { ...snapshot, root: cloneNode(snapshot.root) };
}

function createDemoTree(session: FolderSession): DirectoryTreeSnapshot {
  const snapshot: DirectoryTreeSnapshot = {
    sessionId: session.id,
    revision: ++demoTreeRevision,
    root: {
      entry: { path: session.rootPath, name: session.displayName, hasChildren: true },
      expanded: false,
      children: null,
    },
  };
  demoDirectoryTrees.set(session.id, snapshot);
  return snapshot;
}

const demoAssets: AssetSummary[] = demoNames.map(([name, kind, sizeBytes], index) => ({
  id: `demo-${index}`,
  path: `${index < 10 ? demoRoot : index < 15 ? `${demoRoot}/Portraits` : `${demoRoot}/Trips/Coast`}/${name}`,
  name,
  extension: name.split(".").at(-1)?.toUpperCase() ?? "",
  kind,
  sizeBytes,
  modifiedAtMs: Date.now() - index * 3_600_000,
  hasSidecar: kind === "raw" && index % 3 !== 1,
  rating: index % 6 || undefined,
  colorLabel: ["Red", "Yellow", "Green", "Blue", "Purple"][index % 7],
  pickLabel: index % 5 === 0 ? "accepted" : index % 7 === 0 ? "rejected" : undefined,
}));

export const isTauri = () => "__TAURI_INTERNALS__" in window;

export async function chooseFolder(): Promise<string | null> {
  if (!isTauri()) return "/demo/Field Notes";
  const selection = await open({ directory: true, multiple: false });
  return typeof selection === "string" ? selection : null;
}

// Development fixture: change the query flag before refreshing to simulate a reconnect.
function isUnavailableDemoFolder(path: string): boolean {
  return path === "/demo/Unavailable" && !(__OXY_DEBUG__ && typeof window !== "undefined" &&
    new URLSearchParams(window.location.search).has("folderRecoveryOnline"));
}

export async function openFolder(path: string): Promise<FolderSession> {
  if (!isTauri() && isUnavailableDemoFolder(path)) throw new Error("Folder is unavailable");
  if (!isTauri()) {
    // The browser demo can open more than one folder, so the session must be
    // keyed by path rather than a single shared id.
    const displayName = path.replace(/[\\/]+$/, "").split(/[\\/]/).at(-1) || "Field Notes";
    const session: FolderSession = {
      id: `demo-${path}`,
      rootPath: path,
      displayName,
      openedAtMs: Date.now(),
      deletionMode: "trash",
    };
    createDemoTree(session);
    return session;
  }
  perfMark("folder:open-requested", { path });
  const session = await invoke("open_folder", { path });
  perfMark("folder:open-returned", { sessionId: session.id });
  return session;
}

export async function listAssets(
  sessionId: string,
  directory: string,
  query: AssetQuery,
  cursor?: number | null,
  snapshotRevision?: number,
): Promise<Page<AssetSummary>> {
  if (!isTauri()) {
    const needle = query.search?.trim().toLowerCase();
    const scope = !query.personTupleFilter && (needle || query.tagIds?.length) ? query.searchScope : undefined;
    const base = scope === "root" ? demoDirectoryTrees.get(sessionId)?.root.entry.path ?? demoRoot : directory;
    const tagGroups = (query.tagIds ?? []).map((id) => {
      const root = demoTags.find((tag) => tag.id === id);
      return new Set(root ? demoTags.filter((tag) => tag.id === id || tag.path.startsWith(`${root.path}|`)).map((tag) => tag.id) : []);
    });
    const filtered = [...demoAssets]
      .filter((asset) => {
        if (!query.tagPresence || query.tagPresence === "all") return true;
        const embedded = demoTagObserved.has(asset.path) ? demoEmbeddedKeywords(asset) : undefined;
        const tagged = Boolean(demoAssetTags.get(asset.path)?.size || embedded?.flat.length || embedded?.hierarchical.length);
        return tagged === (query.tagPresence === "tagged");
      })
      .filter((asset) => !tagGroups.length || (query.tagMatch === "any"
        ? tagGroups.some((group) => [...demoEffectiveTagIds(asset.path)].some((id) => group.has(id)))
        : tagGroups.every((group) => [...demoEffectiveTagIds(asset.path)].some((id) => group.has(id)))))
      .filter((asset) => !query.personTupleFilter || Boolean(demoGlobalWorkspaces.get(directory)?.groups.find(g=>g.id===query.personTupleFilter?.groupId)?.members.some(t=>t.assetPath===asset.path&&(!query.personTupleFilter?.decision||t.decision===query.personTupleFilter.decision))))
      .filter(asset => scope === "root" || scope === "subtree"
        ? asset.path.startsWith(base + "/")
        : asset.path.slice(0, asset.path.lastIndexOf("/")) === directory)
      .filter((asset) => !query.kind || asset.kind === query.kind)
      .filter((asset) => !query.minimumRating || (asset.rating ?? 0) >= query.minimumRating)
      .filter((asset) => !query.colorLabels?.length ||
        query.colorLabels.some((label) => asset.colorLabel?.toLowerCase() === label.toLowerCase()))
      .filter((asset) => !query.pickLabels?.length ||
        query.pickLabels.some((label) => asset.pickLabel?.toLowerCase() === label.toLowerCase()))
      .filter(asset => !needle || asset.path.slice(base.length + 1).toLowerCase().includes(needle))
      .sort((left, right) => {
        const multiplier = query.direction === "ascending" ? 1 : -1;
        const primary = query.sort === "size" ? left.sizeBytes - right.sizeBytes
          : query.sort === "modified" ? left.modifiedAtMs - right.modifiedAtMs
          : query.sort === "kind" ? left.kind.localeCompare(right.kind)
          : left.name.toLowerCase().localeCompare(right.name.toLowerCase());
        return (primary || left.name.localeCompare(right.name) || left.path.localeCompare(right.path)) * multiplier;
      });
    const start = cursor ?? 0;
    const end = Math.min(start + query.pageSize, filtered.length);
    return {
      items: filtered.slice(start, end),
      searchStatus: "complete",
      nextCursor: end < filtered.length ? end : undefined,
      total: filtered.length,
    };
  }
  const started = performance.now();
  const page = await invoke("list_assets", {
    sessionId,
    directory,
    query,
    cursor,
    snapshotRevision,
  });
  if (!cursor) {
    recordBrowseTiming("first-page-returned", { ipcMs: performance.now() - started, ...page.progress });
    perfMark("assets:first-page-returned", { total: page.total, ipcMs: performance.now() - started, ...page.progress });
  }
  return page;
}

export async function onLibraryIndexUpdated(
  callback: (update: LibraryIndexUpdate) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<LibraryIndexUpdate>("library-index-updated", (event) => callback(event.payload));
}

/**
 * Native drag-and-drop from the OS. Tauri intercepts the platform drop
 * (`dragDropEnabled` defaults to on), so HTML5 drag events never carry a real
 * path; this is the only channel that sees the dropped folders.
 */
export async function onWindowDragDrop(
  callback: (event: WindowDragEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return getCurrentWebview().onDragDropEvent((event) => {
    const payload = event.payload;
    if (payload.type === "enter" || payload.type === "drop") {
      callback({
        type: payload.type,
        paths: payload.paths,
        position: { x: payload.position.x, y: payload.position.y },
      });
      return;
    }
    if (payload.type === "over") {
      callback({ type: "over", position: { x: payload.position.x, y: payload.position.y } });
      return;
    }
    callback({ type: "leave" });
  });
}

export async function onDirectoryBrowseProgress(callback: (progress: DirectoryBrowseProgress) => void): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<DirectoryBrowseProgress>("directory-browse-progress", (event) => callback(event.payload));
}

export async function onLibraryDirectoryIndexUpdated(
  callback: (update: LibraryIndexUpdate) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<LibraryIndexUpdate>("library-directory-index-updated", (event) => callback(event.payload));
}

export async function onLibraryDirectoryIndexFailed(
  callback: (update: LibraryIndexUpdate) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<LibraryIndexUpdate>("library-directory-index-failed", (event) => callback(event.payload));
}

export async function onDirectoryTreeUpdated(
  callback: (snapshot: DirectoryTreeSnapshot) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<DirectoryTreeSnapshot>("directory-tree-updated", (event) => callback(event.payload));
}

export async function getDirectoryTree(session: FolderSession): Promise<DirectoryTreeSnapshot> {
  if (!isTauri()) {
    const snapshot = demoDirectoryTrees.get(session.id) ?? createDemoTree(session);
    return cloneDemoTree(snapshot);
  }
  return invoke("get_directory_tree", { sessionId: session.id });
}

export async function setDirectoryExpanded(
  sessionId: string,
  directory: string,
  expanded: boolean,
): Promise<DirectoryTreeSnapshot> {
  if (!isTauri()) {
    const snapshot = demoDirectoryTrees.get(sessionId);
    if (!snapshot) throw new Error(`Unknown folder session: ${sessionId}`);
    const node = findDemoTreeNode(snapshot.root, directory);
    if (!node) throw new Error(`Unknown directory tree node: ${directory}`);
    const knownLeaf = node.children?.length === 0;
    node.expanded = expanded && !knownLeaf;
    if (node.expanded && node.children === null) {
      node.children = demoTreeChildren(directory);
      node.entry.hasChildren = node.children.length > 0;
      if (node.children.length === 0) node.expanded = false;
    }
    snapshot.revision = ++demoTreeRevision;
    return cloneDemoTree(snapshot);
  }
  return invoke("set_directory_expanded", {
    sessionId,
    directory,
    expanded,
  });
}

export async function collapseDirectoryTree(sessionId: string): Promise<DirectoryTreeSnapshot> {
  if (!isTauri()) {
    const snapshot = demoDirectoryTrees.get(sessionId);
    if (!snapshot) throw new Error(`Unknown folder session: ${sessionId}`);
    const collapseNode = (node: DirectoryTreeNode) => {
      node.expanded = false;
      node.children?.forEach(collapseNode);
    };
    collapseNode(snapshot.root);
    snapshot.revision = ++demoTreeRevision;
    return cloneDemoTree(snapshot);
  }
  return invoke("collapse_directory_tree", { sessionId });
}

export async function setActiveDirectory(sessionId: string, directory: string, searchScope?: AssetQuery["searchScope"]): Promise<void> {
  if (!isTauri()) {
    if (!demoDirectoryTrees.has(sessionId)) {
      throw new Error(`Unknown folder session: ${sessionId}`);
    }
    void directory;
    return;
  }
  await invoke("set_active_directory", { sessionId, directory, searchScope });
}

export async function searchDirectories(
  sessionId: string,
  search: string,
): Promise<DirectorySearchResult> {
  if (!isTauri()) {
    const needle = search.trim().toLocaleLowerCase();
    if (!needle) return { matches: [], status: "complete", error: null };
    const matches = demoDirectories
      .filter((entry) => entry.name.toLocaleLowerCase().includes(needle))
      .map((directory) => {
        const relativeParts = directory.path
          .slice(demoRoot.length)
          .split("/")
          .filter(Boolean);
        let ancestorPath = demoRoot;
        const ancestors = relativeParts.slice(0, -1).map((name) => {
          ancestorPath = `${ancestorPath}/${name}`;
          return { path: ancestorPath, name, hasChildren: true };
        });
        return { directory, ancestors };
      });
    return { matches, status: "complete", error: null };
  }
  return invoke("search_directories", { sessionId, search });
}

export async function retrySearchIndex(sessionId: string): Promise<void> {
  if (!isTauri()) {
    if (!demoDirectoryTrees.has(sessionId)) throw new Error(`Unknown folder session: ${sessionId}`);
    return;
  }
  await invoke("retry_search_index", { sessionId });
}

export async function refreshDirectory(
  sessionId: string,
  directory: string,
): Promise<DirectoryTreeSnapshot> {
  if (!isTauri()) {
    const snapshot = demoDirectoryTrees.get(sessionId);
    if (!snapshot) throw new Error(`Unknown folder session: ${sessionId}`);
    const refreshNode = (node: DirectoryTreeNode) => {
      node.children = demoTreeChildren(node.entry.path, node.children ?? []);
      node.children.forEach(refreshNode);
      node.entry.hasChildren = node.children.length > 0;
      if (node.children.length === 0) node.expanded = false;
    };
    refreshNode(snapshot.root);
    snapshot.revision = ++demoTreeRevision;
    return cloneDemoTree(snapshot);
  }
  return invoke("refresh_directory", { sessionId, directory });
}

export async function deletePaths(paths: string[], mode: FileDeletionMode): Promise<void> {
  if (!isTauri()) {
    for (let index = demoAssets.length - 1; index >= 0; index -= 1) {
      if (paths.some((path) => demoAssets[index].path === path || demoAssets[index].path.startsWith(`${path}/`))) {
        demoAssets.splice(index, 1);
      }
    }
    for (let index = demoDirectories.length - 1; index >= 0; index -= 1) {
      if (paths.some((path) => demoDirectories[index].path === path || demoDirectories[index].path.startsWith(`${path}/`))) {
        demoDirectories.splice(index, 1);
      }
    }
    return;
  }
  await invoke("execute_file_operation", {
    operation: { type: mode === "permanent" ? "deletePermanently" : "trash", paths },
  });
}

export async function listFileOperationRecovery(): Promise<import("../generated/contracts").FileOperationRecovery[]> {
  return isTauri() ? invoke("list_file_operation_recovery") : [];
}

export async function recoverFileOperationState(id: number): Promise<void> {
  if (!isTauri()) throw new Error("请在桌面应用中恢复文件操作的资料记录");
  await invoke("recover_file_operation_state", { id });
}

export async function copyText(text: string): Promise<void> {
  if (navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text);
    return;
  }

  const input = document.createElement("textarea");
  input.value = text;
  input.style.position = "fixed";
  input.style.opacity = "0";
  document.body.append(input);
  input.select();
  const copied = document.execCommand("copy");
  input.remove();
  if (!copied) throw new Error("Unable to copy path to the clipboard");
}

export async function openInFileManager(path: string): Promise<void> {
  if (!isTauri()) return;
  await invoke("open_in_file_manager", { path });
}

export async function getInputConfig(): Promise<InputConfig> {
  if (isTauri()) return invoke("get_input_config");
  return { path: "", bindings: [], issues: [] };
}

export async function editInputConfig(): Promise<void> {
  if (isTauri()) return invoke("edit_input_config");
  throw new Error("Editing input.toml requires the desktop app.");
}

export async function watchInputConfig(apply: (config: InputConfig) => void): Promise<UnlistenFn> {
  let generation = 0;
  let stopped = false;
  const refresh = async () => {
    const request = ++generation;
    try {
      const config = await getInputConfig();
      if (!stopped && request === generation) apply(config);
    } catch (error) {
      console.warn("Could not load input.toml", error);
    }
  };
  // Subscribe before reading so a save during bootstrap cannot be lost.
  const unlisten = isTauri()
    ? await listen("input-config-changed", refresh).catch(error => {
        console.warn("Could not watch input.toml", error);
        return undefined;
      })
    : undefined;
  await refresh();
  return () => {
    stopped = true;
    unlisten?.();
  };
}

export async function getExternalAppSettings(): Promise<ExternalAppSettings> {
  if (isTauri()) return invoke("get_external_app_settings");
  const saved = localStorage.getItem("oxyviewer.demo.externalApps");
  return saved ? JSON.parse(saved) : { apps: [], defaultAppId: null };
}

export async function updateExternalAppSettings(settings: ExternalAppSettings): Promise<ExternalAppSettings> {
  if (isTauri()) return invoke("update_external_app_settings", { settings });
  localStorage.setItem("oxyviewer.demo.externalApps", JSON.stringify(settings));
  return settings;
}

export async function chooseExternalApplication(): Promise<string | null> {
  if (!isTauri()) return null;
  const selected = await open({ multiple: false, directory: false, filters: navigator.userAgent.includes("Windows")
    ? [{ name: "Application", extensions: ["exe"] }] : undefined });
  return typeof selected === "string" ? selected : null;
}

export async function openAssetWithApplication(path: string, appId: string): Promise<ExternalOpenResult> {
  if (!isTauri()) throw new Error("Opening external applications requires the desktop app");
  return invoke("open_asset_with_application", { path, appId });
}

export async function openAssetWithSystemDialog(path: string): Promise<ExternalOpenResult> {
  if (!isTauri()) throw new Error("Opening external applications requires the desktop app");
  return invoke("open_asset_with_system_dialog", { path });
}

export async function startAssetDrag(paths: string[], previewPath = paths[0]): Promise<void> {
  if (!isTauri()) throw new Error("Dragging local files requires the desktop app");
  const finish = beginAssetDragSession();
  try {
    await invoke("start_asset_drag", { paths, previewPath });
  } finally {
    finish();
  }
}

// Seed from the document start so a WebView reload can supersede earlier IPC.
let mediaSelectionGeneration = Math.floor(performance.timeOrigin * 1000);

export async function setMediaSelection(path?: string): Promise<void> {
  if (!isTauri()) return;
  await invoke("set_media_selection", { path: path ?? null, generation: ++mediaSelectionGeneration });
}

export async function getAssetDetails(asset: AssetSummary): Promise<AssetDetails> {
  if (!isTauri()) {
    const embedded = observeDemoKeywords(asset);
    return {
      asset,
      width: 6_240,
      height: 4_160,
      metadata: {
        rating: asset.rating ?? null,
        colorLabel: asset.colorLabel ?? null,
        pickLabel: asset.pickLabel ?? null,
        title: null,
        description: null,
        creator: "OxyViewer Demo",
        copyright: "Personal archive",
        keywords: ["field-notes", asset.kind],
        hierarchicalKeywords: [],
      },
      embeddedKeywords: embedded.flat,
      embeddedHierarchicalKeywords: embedded.hierarchical,
      metadataCapability: {
        provider: asset.kind === "raw" ? "sidecar" : "native",
        readable: true,
        writable: true,
      },
      sidecarPath: asset.hasSidecar ? asset.path.replace(/\.[^.]+$/, ".xmp") : null,
      captureMetadata: {
        aperture: "f/2.8",
        exposureTime: "1/250 s",
        focalLength: "50 mm",
        iso: "100",
        exposureCompensation: "+0.3 EV",
        capturedAt: "2026:08:24 17:42:18",
        cameraMake: "Sony",
        cameraModel: "ILCE-7RM5",
        lensMake: "Sony",
        lensModel: "FE 50mm F1.4 GM",
        chromaSubsampling: asset.kind === "heif" ? "4:2:0" : "4:2:2",
        colorTemperature: "Auto",
        tint: "0",
        dynamicRangeOptimizer: "Auto",
        releaseMode: null,
        sequenceNumber: null,
      },
      focusInfo: ["raw", "heif", "jpeg"].includes(asset.kind) ? {
        coordinateWidth: 6_240,
        coordinateHeight: 4_160,
        regions: [{
          centerX: 1_400 + (Number(asset.id.replace("demo-", "")) % 4) * 1_150,
          centerY: 1_350 + (Number(asset.id.replace("demo-", "")) % 3) * 620,
          width: asset.kind === "raw" ? undefined : 240,
          height: asset.kind === "raw" ? undefined : 240,
        }],
      } : undefined,
    };
  }
  const result = await invoke("get_asset_details", { path: asset.path });
  acceptMetadataProjection(result.metadataProjection);
  perfMark("metadata:details", { assetName: asset.name });
  return result.details;
}

export async function requestMetadata(
  paths: string[],
  priority: MetadataRequestPriority,
): Promise<MetadataProjection[]> {
  if (!isTauri()) {
    return demoAssets.filter((asset) => paths.includes(asset.path)).map((asset, index) => ({
      path: asset.path,
      sourceRevision: `${asset.modifiedAtMs}:${asset.sizeBytes}:${asset.hasSidecar ? 1 : 0}`,
      stateRevision: Date.now() + index,
      validAt: Date.now() + index,
      status: "ready",
      rating: asset.rating ?? null,
      colorLabel: asset.colorLabel ?? null,
      pickLabel: asset.pickLabel ?? null,
    }));
  }
  return invoke("request_metadata", { paths, priority });
}

/**
 * Groups the given assets into continuous-shooting bursts.
 *
 * Pass the whole current listing in browse order: the scanner parses only the
 * paths it has not seen, so each call costs just the newest page.
 */
export async function scanBurstGroups(paths: string[]): Promise<BurstGroup[]> {
  // The browser demo has no maker notes to read.
  if (!isTauri() || !paths.length) return [];
  return invoke("scan_burst_groups", { paths });
}

export async function onMetadataProjectionUpdated(
  callback: (projection: MetadataProjection) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<MetadataProjection>("metadata-projection-updated", (event) => callback(event.payload));
}

export async function onAssetTagsUpdated(callback: (path: string | null) => void): Promise<UnlistenFn> {
  if (!isTauri()) {
    demoTagListeners.add(callback);
    return () => { demoTagListeners.delete(callback); };
  }
  return listen<string | null>("asset-tags-updated", (event) => callback(event.payload));
}

/** The mirror queue publishes its own snapshots, so the shell need not poll it. */
export async function onTagSyncStatusChanged(
  callback: (status: TagSyncStatus) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<TagSyncStatus>("tag-sync-status-changed", (event) => callback(event.payload));
}

export async function onImageProjectionUpdated(
  callback: (projection: ImageProjection) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<ImageProjection>("image-projection-updated", (event) => callback(event.payload));
}

export async function patchMetadata(paths: string[], patch: MetadataPatch): Promise<string> {
  if (!isTauri()) {
    // Replace (not mutate) entries so React Query structural sharing sees the
    // change and re-renders, matching the fresh projections Tauri pushes.
    for (let index = 0; index < demoAssets.length; index += 1) {
      const asset = demoAssets[index];
      if (!paths.includes(asset.path)) continue;
      demoAssets[index] = {
        ...asset,
        ...("rating" in patch ? { rating: patch.rating ?? undefined } : {}),
        ...("colorLabel" in patch ? { colorLabel: patch.colorLabel ?? undefined } : {}),
        ...("pickLabel" in patch ? { pickLabel: patch.pickLabel ?? undefined } : {}),
        hasSidecar: true,
      };
    }
    return "demo-metadata-job";
  }
  return invoke("patch_metadata", { paths, patch });
}

function refreshDemoTagPaths(): void {
  const byId = new Map(demoTags.map((tag) => [tag.id, tag]));
  const pathFor = (tag: CustomTag): string => {
    const parent = tag.parentId === undefined ? undefined : byId.get(tag.parentId);
    return parent ? `${pathFor(parent)}|${tag.name}` : tag.name;
  };
  demoTags = demoTags.map((tag) => ({ ...tag, path: pathFor(tag) }));
}

export async function listCustomTags(): Promise<CustomTag[]> {
  if (!isTauri()) return demoTags.map((tag) => ({ ...tag }));
  return (await invoke("list_custom_tags")).map(normalizeCustomTag);
}

function demoTagUsageCount(tagId: number): number {
  return [...demoAssetTags.keys()].filter((path) => demoEffectiveTagIds(path).has(tagId)).length;
}

const demoTagLastUsed = new Map<number, number>();

export async function getAssetTagAssignments(paths: string[]): Promise<AssetTagAssignment[]> {
  if (!isTauri()) {
    return demoTags.map((tag) => ({
      tag: { ...tag,
        usageCount: demoTagUsageCount(tag.id),
        lastUsedAt: demoTagLastUsed.get(tag.id),
      },
      assignedCount: paths.filter((path) => demoEffectiveTagIds(path).has(tag.id)).length,
      assetCount: paths.length,
    }));
  }
  return (await invoke("get_asset_tag_assignments", { paths }))
    .map((assignment) => ({ ...assignment, tag: normalizeCustomTag(assignment.tag) }));
}

export async function getAssetTagSourceKinds(path: string, tagId: number): Promise<string[]> {
  if (isTauri()) return invoke("get_asset_tag_source_kinds", { path, tagId });
  const kinds: string[] = [];
  if (demoAssetTags.get(path)?.has(tagId)) kinds.push("manual");
  return kinds;
}

export async function getAssetTagAssignmentsByPath(paths: string[]): Promise<AssetTagAssignmentsByPath[]> {
  if (!isTauri()) return Promise.all(paths.map(async (path) => ({
    path,
    assignments: (await getAssetTagAssignments([path])).filter((assignment) => assignment.assignedCount > 0),
  })));
  return (await invoke("get_asset_tag_assignments_by_path", { paths }))
    .map((entry) => ({ ...entry, assignments: entry.assignments.map((assignment) => ({
      ...assignment, tag: normalizeCustomTag(assignment.tag),
    })) }));
}

export async function createCustomTag(parentId: number | undefined, name: string): Promise<CustomTag> {
  if (!isTauri()) {
    const siblings = demoTags.filter((tag) => tag.parentId === parentId);
    const tag: CustomTag = { id: demoTagId++, parentId, name: name.trim(), path: "", sortOrder: siblings.length };
    demoTags.push(tag);
    refreshDemoTagPaths();
    return { ...demoTags.find((item) => item.id === tag.id)! };
  }
  return normalizeCustomTag(await invoke("create_custom_tag", { parentId: parentId ?? null, name }));
}

export async function updateCustomTag(
  id: number,
  parentId: number | undefined,
  name: string,
): Promise<CustomTag> {
  if (!isTauri()) {
    demoTags = demoTags.map((tag) => tag.id === id ? { ...tag, parentId, name: name.trim() } : tag);
    refreshDemoTagPaths();
    return { ...demoTags.find((tag) => tag.id === id)! };
  }
  return normalizeCustomTag(await invoke("update_custom_tag", { id, parentId: parentId ?? null, name }));
}

export async function getCustomTagDeleteImpact(id: number): Promise<TagDeleteImpact> {
  if (!isTauri()) {
    const descendants = new Set([id]);
    for (let changed = true; changed;) {
      changed = false;
      for (const tag of demoTags) {
        if (tag.parentId !== undefined && descendants.has(tag.parentId) && !descendants.has(tag.id)) {
          descendants.add(tag.id);
          changed = true;
        }
      }
    }
    const paths = new Set([...demoAssets.map(asset => asset.path), ...demoAssetTags.keys()]);
    const assetCount = [...paths].filter(path => [...descendants].some(tagId => demoEffectiveTagIds(path).has(tagId))).length;
    return { tagCount: descendants.size, assetCount };
  }
  return invoke("get_custom_tag_delete_impact", { id });
}

export async function deleteCustomTag(id: number): Promise<TagDeleteImpact> {
  if (!isTauri()) {
    const impact = await getCustomTagDeleteImpact(id);
    const remove = new Set<number>();
    const collect = (tagId: number) => {
      remove.add(tagId);
      demoTags.filter((tag) => tag.parentId === tagId).forEach((tag) => collect(tag.id));
    };
    collect(id);
    demoTags = demoTags.filter((tag) => !remove.has(tag.id));
    for (const ids of demoAssetTags.values()) for (const tagId of remove) ids.delete(tagId);
    return impact;
  }
  return invoke("delete_custom_tag", { id });
}

export async function setAssetCustomTag(paths: string[], tagId: number, assigned: boolean): Promise<void> {
  if (!isTauri()) {
    if (assigned && paths.length) demoTagLastUsed.set(tagId, Date.now());
    for (const path of paths) {
      const ids = demoAssetTags.get(path) ?? new Set<number>();
      if (assigned) ids.add(tagId); else ids.delete(tagId);
      demoAssetTags.set(path, ids);
    }
    return;
  }
  await invoke("set_asset_custom_tag", { paths, tagId, assigned });
}

export async function getTagSyncStatus(): Promise<TagSyncStatus> {
  if (!isTauri()) return { pendingCount: 0, failedCount: 0, lastError: null };
  return invoke("get_tag_sync_status");
}

export async function retryTagXmpSync(): Promise<void> {
  if (!isTauri()) return;
  await invoke("retry_tag_xmp_sync");
}

const demoEmbeddedListeners = new Set<(progress: EmbeddedSyncProgress) => void>();
const demoEmbeddedJobs = new Map<string, { cancelled: boolean }>();
const demoEmbeddedValues = new Map<string, string>();

export async function onEmbeddedSyncProgress(callback: (progress: EmbeddedSyncProgress) => void): Promise<UnlistenFn> {
  if (isTauri()) return listen<EmbeddedSyncProgress>("embedded-sync-progress", event => callback(event.payload));
  demoEmbeddedListeners.add(callback);
  return () => { demoEmbeddedListeners.delete(callback); };
}

export async function cancelMetadataSync(jobId: string): Promise<boolean> {
  if (isTauri()) return invoke("cancel_job", { jobId });
  const job = demoEmbeddedJobs.get(jobId);
  if (job) job.cancelled = true;
  return Boolean(job);
}

export async function syncEmbeddedMetadataBatch(paths: string[], requestId: string): Promise<EmbeddedSyncResult> {
  if (isTauri()) return invoke("sync_metadata_to_embedded", { paths, requestId });
  const unique = [...new Set(paths)];
  const jobId = `demo-embedded-${requestId}`;
  const job = { cancelled: false };
  demoEmbeddedJobs.set(jobId, job);
  const result: EmbeddedSyncResult = { jobId, total: unique.length, completed: 0, updated: 0,
    unchanged: 0, skipped: 0, cancelled: false, failures: [] };
  const publish = () => {
    const progress: EmbeddedSyncProgress = { requestId, jobId, total: result.total,
      completed: result.completed, updated: result.updated, unchanged: result.unchanged, skipped: result.skipped };
    demoEmbeddedListeners.forEach(listener => listener(progress));
  };
  try {
    publish();
    for (const path of unique) {
      await new Promise<void>(resolve => window.setTimeout(resolve, 0));
      if (job.cancelled) { result.cancelled = true; break; }
      const asset = demoAssets.find(candidate => candidate.path === path);
      if (!asset) result.failures.push({ path, error: "Photo unavailable", uncertain: false });
      else if (!asset.hasSidecar || asset.kind !== "jpeg" && asset.kind !== "heif") result.skipped += 1;
      else {
        const value = JSON.stringify([asset.rating ?? 0, asset.colorLabel ?? null,
          asset.pickLabel ?? null, [...demoEffectiveTagIds(path)].sort()]);
        if (demoEmbeddedValues.get(path) === value) result.unchanged += 1;
        else { demoEmbeddedValues.set(path, value); result.updated += 1; }
      }
      result.completed += 1;
      publish();
    }
    return result;
  } finally { demoEmbeddedJobs.delete(jobId); }
}

export async function syncMetadataToEmbedded(paths: string[]): Promise<string> {
  const result = await syncEmbeddedMetadataBatch(paths, crypto.randomUUID());
  if (result.failures.length) throw new Error(result.failures.map(failure => `${failure.path}: ${failure.error}`).join("\n"));
  if (result.cancelled || result.completed < result.total) throw new Error("Embedded metadata sync stopped before all files were processed");
  return result.jobId;
}

export async function getExiftoolStatus(): Promise<ExiftoolStatus> {
  if (!isTauri()) return { available: true, source: "path", version: "demo", executablePath: null, detail: null };
  return invoke("get_exiftool_status");
}

export async function installExiftool(): Promise<ExiftoolStatus> {
  if (!isTauri()) return { available: true, source: "managed", version: "demo", executablePath: null, detail: null };
  return invoke("install_exiftool");
}

export async function chooseAndConfigureExiftool(): Promise<ExiftoolStatus | null> {
  if (!isTauri()) return { available: true, source: "user", version: "demo", executablePath: null, detail: null };
  const selection = await open({
    directory: false,
    multiple: false,
    title: "Select ExifTool executable",
  });
  if (typeof selection !== "string") return null;
  return invoke("configure_exiftool", { path: selection });
}

const demoRoots: string[] = __OXY_DEBUG__ && typeof window !== "undefined" && new URLSearchParams(window.location.search).has("folderRecoveryDemo") ? ["/demo/Unavailable"] : [];

export async function addLibraryRoot(path: string): Promise<string[]> {
  if (!isTauri()) {
    if (!demoRoots.includes(path)) demoRoots.push(path);
    return [...demoRoots];
  }
  return invoke("add_library_root", { path });
}

export async function removeLibraryRoot(path: string): Promise<string[]> {
  if (!isTauri()) {
    const index = demoRoots.indexOf(path);
    if (index >= 0) demoRoots.splice(index, 1);
    return [...demoRoots];
  }
  return invoke("remove_library_root", { path });
}

export async function listLibraryRoots(): Promise<string[]> {
  if (!isTauri()) return [...demoRoots];
  return invoke("list_library_roots");
}

export async function reorderLibraryRoots(paths: string[]): Promise<string[]> {
  if (!isTauri()) {
    if (paths.length !== demoRoots.length || paths.some((path) => !demoRoots.includes(path))) {
      throw new Error("Folder order must contain every library root exactly once");
    }
    demoRoots.splice(0, demoRoots.length, ...paths);
    return [...demoRoots];
  }
  return invoke("reorder_library_roots", { paths });
}

/**
 * Metadata mirrored from the desktop bundle for the browser demo, which has no
 * backend to report it. `__OXY_APP_VERSION__` comes from apps/desktop/package.json,
 * so the demo version cannot drift from the shipped one.
 */
const demoAppInfo: AppInfo = {
  name: "OxyViewer",
  version: __OXY_APP_VERSION__,
  repositoryUrl: "https://github.com/oxygenkun/oxyviewer",
  author: "oxygenkun",
  license: "AGPL-3.0-only OR LicenseRef-OxyViewer-Commercial",
};

let demoCacheSettings: CacheSettings = {
  location: "/demo/OxyViewer Cache/core-v2/previews",
  defaultLocation: "/demo/OxyViewer Cache/core-v2/previews",
  customParent: null,
  isCustomLocation: false,
  maxSizeBytes: 10 * 1024 ** 3,
  usedSizeBytes: 2.4 * 1024 ** 3,
};

export async function getCacheSettings(): Promise<CacheSettings> {
  if (!isTauri()) return demoCacheSettings;
  return invoke("get_cache_settings");
}

export async function chooseCacheParent(): Promise<string | null> {
  if (!isTauri()) return "/demo/Fast SSD";
  const selection = await open({
    directory: true,
    multiple: false,
    title: "Choose cache location",
  });
  return typeof selection === "string" ? selection : null;
}

export async function updateCacheSettings(
  customParent: string | null,
  maxSizeBytes: number,
): Promise<CacheSettings> {
  if (!isTauri()) {
    demoCacheSettings = {
      ...demoCacheSettings,
      location: customParent
        ? `${customParent}/OxyViewer Cache/core-v2/previews`
        : demoCacheSettings.defaultLocation,
      customParent,
      isCustomLocation: Boolean(customParent),
      maxSizeBytes,
      usedSizeBytes: Math.min(demoCacheSettings.usedSizeBytes, maxSizeBytes),
    };
    return demoCacheSettings;
  }
  return invoke("update_cache_settings", {
    update: { customParent, maxSizeBytes },
  });
}

export async function clearPreviewCache(): Promise<CacheSettings> {
  if (!isTauri()) {
    demoCacheSettings = { ...demoCacheSettings, usedSizeBytes: 0 };
    return demoCacheSettings;
  }
  return invoke("clear_preview_cache");
}

export async function getDebugQueueSnapshot(): Promise<DebugQueueSnapshot> {
  if (!__OXY_DEBUG__) throw new Error("Queue diagnostics require a debug build");
  if (!isTauri()) {
    return { capturedAtUnixMs: Date.now(), workerWaitMicros: 0, collectionMicros: 0, staleQueues: [], queues: [] };
  }
  return invoke("get_debug_queue_snapshot");
}

export async function openDebugQueueWindow(): Promise<void> {
  if (!__OXY_DEBUG__) return;
  if (!isTauri()) {
    window.open("?debug=queues", "oxyviewer-debug-queues", "popup,width=1180,height=760");
    return;
  }
  await invoke("open_debug_queue_window");
}

export async function closeDebugQueueWindow(): Promise<void> {
  if (!isTauri()) {
    window.close();
    return;
  }
  await invoke("close_debug_queue_window");
}

export function previewUrl(asset: AssetSummary): string | undefined {
  // Native raster files use the same registered resource boundary as every
  // other format. Browser demo assets remain ordinary browser URLs.
  return isTauri() ? undefined : asset.path;
}

type GeneratedPreviewResult = PreviewResult & { preloadSource?: FullSource };

export async function generatedPreview(
  asset: AssetSummary,
  level: RenderLevel,
  signal?: AbortSignal,
  priority: PreviewPriority = "visible",
  rank = 0,
  crossFolder = false,
): Promise<GeneratedPreviewResult | undefined> {
  if (!isTauri()) return undefined;
  if (crossFolder) return requestGeneratedPreview(asset, level, signal, priority, rank, true);
  if (level === "thumbnail") {
    return sharedThumbnailRequests.request(
      asset, signal, priority, rank,
      (sharedSignal, sharedPriority, sharedRank) =>
        requestGeneratedPreview(asset, level, sharedSignal, sharedPriority, sharedRank),
      (scope, epoch, paths) => reconcilePreviewSchedule(scope, epoch,
        paths.map(path => ({ path, level, priority: "preload", rank: 0 })),
        { action: "release", priority: null, placement: null }),
    );
  }
  return requestGeneratedPreview(asset, level, signal, priority, rank);
}

async function requestGeneratedPreview(
  asset: AssetSummary,
  level: RenderLevel,
  signal: AbortSignal | undefined,
  priority: PreviewPriority,
  rank: number,
  crossFolder = false,
): Promise<GeneratedPreviewResult | undefined> {
  // Do not register a debug WAIT entry for work React Query has already
  // cancelled. There is no lifecycle handle to clean up if we throw first.
  if (signal?.aborted) throw signal.reason ?? new DOMException("Aborted", "AbortError");
  const debug = __OXY_DEBUG__
      ? beginPreviewDebug({
          assetName: asset.name,
          stage: level,
          priority,
          resourceKey: `preview:${asset.path}:${level}`,
          resourceLabel: level,
        })
    : undefined;
  debug?.start();
  const requestId = crypto.randomUUID();
  // Freeze ownership before IPC. A late result or cancellation can arrive
  // after the probe has left and selected this same photo again.
  const tracing = isPerfActive();
  const selection = tracing && level === "full" && priority === "loupe" && !crossFolder
    ? zoomSelectionFor(asset) : undefined;
  if (tracing) perfMark("preview:queued", { assetName: asset.name, level, priority, requestId,
    ...(selection !== undefined && { selection }) });
  const backendRequest = invoke("get_preview", {
    requestId,
    path: asset.path,
    level,
    priority,
    rank,
    crossFolder,
  }).then((projection) => {
    if (signal?.aborted && projection.result?.resource) {
      releaseUnretainedMediaResource(projection.result.resource.resourceId);
    }
    return projection;
  });
  let rejectAbort: ((reason: unknown) => void) | undefined;
  const aborted = new Promise<never>((_resolve, reject) => {
    rejectAbort = reject;
  });
  const stopWaiting = () => {
    if (selection !== undefined) perfMark("preview:cancel", { selection, requestId });
    cancelGeneratedPreviewRequest(asset, level, requestId);
    rejectAbort?.(signal?.reason ?? new DOMException("Aborted", "AbortError"));
  };
  signal?.addEventListener("abort", stopWaiting, { once: true });
  let interim = false;
  try {
    const projection = await (signal ? Promise.race([backendRequest, aborted]) : backendRequest);
    if (signal?.aborted) throw signal.reason ?? new DOMException("Aborted", "AbortError");
    if (!acceptImageProjection(projection)) {
      debug?.cancel();
      return undefined;
    }
    const result = projection.result;
    if (!result) throw new Error("Ready image projection has no artifact");
    if (tracing) perfMark("preview:result", {
      ...(selection !== undefined && { selection, requestId, validAt: projection.validAt, satisfaction: result.satisfaction }),
      assetName: asset.name,
      level,
      priority,
      width: result.width,
      height: result.height,
      kind: result.kind,
      renderLevel: result.renderLevel,
      diagnostics: result.diagnostics,
    });
    debug?.mark("backend-result", {
      width: result.width,
      height: result.height,
      kind: result.kind,
      renderLevel: result.renderLevel,
      diagnostics: result.diagnostics,
    });
    debug?.complete({ diagnostics: result.diagnostics });
    if (!result.resource) throw new Error("Ready image projection has no registered resource");
    if (level === "full" && priority === "loupe" && !crossFolder) {
      noteSelectedFullResponse(projection, imageSourceKey(asset));
    }
    // Interim is a displayable query result, not a promise to hide behind.
    // Rust keeps the native request alive through its upgrade and publishes
    // either Satisfied or terminal Error into the projection store. Settling
    // here also lets independent full-detail renderers (HEIF tiles) start.
    interim = level !== "thumbnail" && result.satisfaction === "interim";
    const preview: GeneratedPreviewResult = { ...result, url: mediaProtocolUrl(result.resource.url), geometry: result.geometry ?? undefined };
    // A newer event with the same resource ID can precede this response.
    // Carry the command's source through the asynchronous preload handoff.
    if (level === "full" && priority === "preload" && !crossFolder) {
      preview.preloadSource = { sourceRevision: projection.sourceRevision, validAt: projection.validAt };
    }
    return preview;
  } catch (error) {
    if (signal?.aborted) debug?.cancel();
    else debug?.fail(error);
    throw error;
  } finally {
    if (!interim) signal?.removeEventListener("abort", stopWaiting);
  }
}

// Native IDs are process-scoped and never reassigned. Only an explicit
// negative renewal proves removal. Release alone still allows republication.
// Bound this history independently of folder size and shared lease owners.
const expiredResourceIds = new Set<string>();
const EXPIRED_RESOURCE_LIMIT = 128;

export async function renewMediaResource(resourceId: string): Promise<boolean> {
  if (!isTauri()) return true;
  if (expiredResourceIds.has(resourceId)) return false;
  const live = await invoke("renew_media_resource", { resourceId });
  if (live === false) {
    expiredResourceIds.add(resourceId);
    if (expiredResourceIds.size > EXPIRED_RESOURCE_LIMIT) {
      expiredResourceIds.delete(expiredResourceIds.values().next().value!);
    }
  }
  return live;
}

export async function releaseMediaResource(resourceId: string): Promise<void> {
  if (!isTauri() || expiredResourceIds.has(resourceId)) return;
  await invoke("release_media_resource", { resourceId });
}

export async function reconcilePreviewSchedule(
  scopeId: string,
  epoch: number,
  intents: PreviewScheduleIntent[],
  omittedPolicy: PreviewOmittedPolicy,
): Promise<boolean> {
  if (!isTauri()) return true;
  return invoke("reconcile_preview_schedule", {
    scopeId,
    epoch,
    intents,
    omittedPolicy,
  });
}

export async function upsertPreviewSchedule(
  scopeId: string,
  epoch: number,
  intent: Omit<PreviewScheduleIntent, "rank">,
  placement: SchedulePlacement,
): Promise<boolean> {
  if (!isTauri()) return true;
  return invoke("upsert_preview_schedule", {
    scopeId,
    epoch,
    path: intent.path,
    level: intent.level,
    priority: intent.priority,
    placement,
  });
}

export async function releasePreviewSchedule(
  scopeId: string,
  epoch: number,
  path: string,
  level: RenderLevel,
): Promise<boolean> {
  if (!isTauri()) return true;
  return invoke("release_preview_schedule", { scopeId, epoch, path, level });
}

/**
 * Requests real thumbnail work and retains a small, native-resource-independent
 * browser copy for the entire current directory. Nearby callers can jump ahead.
 */
export async function preloadAssetThumbnail(
  asset: AssetSummary,
  signal?: AbortSignal,
  priority: PreviewPriority = "preload",
  rank = 0,
): Promise<void> {
  signal?.throwIfAborted();
  if (getFolderThumbnail(asset)) return;
  const active = joinFolderThumbnailLoad(asset, signal);
  if (active) return active;
  const generation = getFolderThumbnailGeneration();
  const directSource = previewUrl(asset);
  const result = directSource ? undefined : await generatedPreview(asset, "thumbnail", signal, priority, rank);
  const url = directSource ?? result?.url;
  if (!url) return;
  const id = result?.resource?.resourceId;
  const release = id ? retainMediaResource(id) : undefined;
  return new Promise<void>((resolve, reject) => {
    const transfer = browserPreloadQueue.enqueue(orderedPriorityWeight(priority, rank), signal, async () => {
      if (generation !== getFolderThumbnailGeneration() || getFolderThumbnail(asset)) return;
      if (id && !await renewMediaResource(id)) throw new Error("Thumbnail resource expired before preload");
      // Renewal can race both a folder reset and a new source at the same path.
      if (generation !== getFolderThumbnailGeneration()) return;
      if (result && getImageProjection(asset.path, "thumbnail")?.result?.url !== url) return;
      const load = startFolderThumbnailLoad(asset, url, result?.geometry, signal);
      if (!load) return;
      // A cancelled subscriber can move on before the queue frees this slot.
      load.consumer.then(resolve, reject);
      return load.transfer;
    });
    transfer.finally(release).then(resolve, reject);
  });
}

export async function startHeifFull(
  path: string,
  generation: number,
  displaySharpening: boolean,
  signal?: AbortSignal,
  priority: PreviewPriority = "loupe",
  base?: { hasThumbnail: boolean; receive: (frame: HeifBaseReady) => void },
): Promise<
  | { delivery: "artifact"; projection: ImageProjection; result: PreviewResult }
  | Extract<HeifFullPresentation, { delivery: "tiles" }>
> {
  signal?.throwIfAborted();
  const requestId = crypto.randomUUID();
  perfMark("heif:decode-requested", { path, requestId, generation, priority });
  const cancel = () => {
    void invoke("cancel_preview_request", { path, level: "full", requestId }).catch(() => {});
  };
  signal?.addEventListener("abort", cancel, { once: true });
  try {
    const presentation = await invoke("start_heif_full", {
      requestId, path, generation, displaySharpening, priority,
      ...(base && priority === "loupe" ? {
        base: [base.hasThumbnail, new Channel<HeifBaseReady>(base.receive)],
      } : {}),
    });
    if (signal?.aborted) {
      if (presentation.delivery === "artifact") {
        const id = presentation.projection.result?.resource?.resourceId;
        if (id) releaseUnretainedMediaResource(id);
      } else {
        await cancelHeifDecode(presentation.session.id);
      }
      signal.throwIfAborted();
    }
    if (presentation.delivery === "artifact") {
      const result = presentation.projection.result;
      if (!result) throw new Error("ready HEIF full projection has no artifact");
      if (!result.resource) throw new Error("Ready HEIF artifact has no registered resource");
      return {
        ...presentation,
        result: { ...result, url: mediaProtocolUrl(result.resource.url), geometry: result.geometry ?? undefined },
      };
    }
    perfMark("heif:decode-session", { path, requestId, generation, sessionId: presentation.session.id });
    return presentation;
  } finally {
    signal?.removeEventListener("abort", cancel);
  }
}

export async function cancelHeifDecode(sessionId: string): Promise<boolean> {
  return invoke("cancel_heif_decode", { sessionId });
}

export async function getHeifCapabilities(): Promise<HeifCapabilities[]> {
  if (!isTauri()) return [];
  return invoke("get_heif_capabilities");
}

export async function getRawDecoderStatus(path?: string, refresh = false): Promise<RawDecoderStatus> {
  if (!isTauri()) return { installAvailable: false, availability: "unsupportedPlatform", codecs: [], detail: null, attempt: null };
  return invoke("get_raw_decoder_status", { path: path ?? null, refresh });
}

export async function retryRawFull(path: string): Promise<void> {
  if (isTauri()) await invoke("retry_raw_full", { path });
}

export async function openRawDecoderInstallPage(web = false): Promise<"store" | "web"> {
  if (!isTauri()) {
    window.open("https://apps.microsoft.com/detail/9nctdw2w1bh8", "_blank", "noopener,noreferrer");
    return "web";
  }
  const target = await invoke("open_raw_decoder_install_page", { web });
  if (target !== "store" && target !== "web") throw new Error("Unexpected RAW decoder install target");
  return target;
}

export function heifTileUrl(url: string): string {
  return mediaProtocolUrl(url);
}

/** Returns the E2E performance scenario injected by the runner, if any. */
export async function getPerfScenario(): Promise<PerfScenario | undefined> {
  if (!isTauri()) return undefined;
  return (await invoke("get_perf_scenario")) ?? undefined;
}

/** Persists the performance report JSON via the backend. */
export async function writePerfReport(path: string, report: unknown): Promise<void> {
  if (!isTauri()) {
    console.info("[OxyPerf] report", report);
    return;
  }
  await invoke("write_perf_report", { path, contents: JSON.stringify(report, null, 2) });
}

/** Explicit native resource diagnostics for debug/performance harnesses. */
export async function getMediaResourceStats(): Promise<import("@/types").ResourceRegistryStats | undefined> {
  if (!isTauri()) return undefined;
  return invoke("get_media_resource_stats");
}

/**
 * Build metadata for the About panel.
 *
 * The desktop build reads the version from the running package. The browser demo
 * has no backend, so it reports the version injected at build time.
 */
export async function getAppInfo(): Promise<AppInfo> {
  if (!isTauri()) return demoAppInfo;
  return invoke("get_app_info");
}

/**
 * Queries GitHub Releases for the newest published release.
 *
 * Used by the startup check and the manual About action.
 */
export async function checkForUpdates(): Promise<UpdateStatus> {
  if (!isTauri()) {
    await new Promise((resolve) => window.setTimeout(resolve, 400));
    return {
      currentVersion: demoAppInfo.version,
      latestVersion: demoAppInfo.version,
      updateAvailable: false,
      releaseUrl: `${demoAppInfo.repositoryUrl}/releases`,
    };
  }
  return invoke("check_for_updates");
}

/**
 * Opens one of the About panel's fixed destinations in the system browser.
 * `releaseUrl` is accepted only when it points at an OxyViewer release page.
 */
export async function openAboutLink(target: AboutLink, releaseUrl?: string): Promise<void> {
  if (!isTauri()) {
    const destinations: Record<AboutLink, string> = {
      repository: demoAppInfo.repositoryUrl,
      releases: `${demoAppInfo.repositoryUrl}/releases`,
      license: `${demoAppInfo.repositoryUrl}/blob/main/LICENSE.md`,
    };
    window.open(destinations[target], "_blank", "noopener,noreferrer");
    return;
  }
  await invoke("open_about_link", { target, releaseUrl: releaseUrl ?? null });
}

export async function checkLibraryRoot(path: string): Promise<void> {
  if (!isTauri()) { if (isUnavailableDemoFolder(path)) throw new Error("Folder is unavailable"); return; }
  return invoke("check_library_root", { path });
}
export async function planRootRelocation(oldRoot: string, newRoot: string): Promise<RootRelocationPlan> {
  if (isTauri()) return invoke("plan_root_relocation", { oldRoot, newRoot });
  if (oldRoot === newRoot || demoRoots.includes(newRoot)) throw new Error("Destination is already registered");
  return { oldRoot, newRoot, entries: ["verified", "unverified", "missing"].map((status, index) => ({
    oldPath: `${oldRoot}/${index + 1}.jpg`, newPath: `${newRoot}/${index + 1}.jpg`,
    status: status as "verified" | "unverified" | "missing", oldIdentityRevision: null, newIdentityRevision: null,
  })) };
}
export async function relocateLibraryRoot(plan: RootRelocationPlan): Promise<RootRelocationResult> {
  if (isTauri()) return invoke("relocate_library_root", { plan });
  const index = demoRoots.indexOf(plan.oldRoot);
  if (index < 0 || demoRoots.includes(plan.newRoot)) throw new Error("Folder list changed");
  demoRoots[index] = plan.newRoot;
  return { rootPath: plan.newRoot, linkedFiles: 2, needsReview: 2, missingFiles: 1, reusedArtifacts: 1, cacheFailures: 0 };
}

export async function startFolderMigration(
  sessionId: string, source: string, destinationParent: string,
): Promise<FolderMigrationStatus> {
  if (!isTauri()) throw new Error("Folder migration requires the desktop application.");
  return invoke("start_folder_migration", { sessionId, source, destinationParent });
}

export async function listFolderMigrations(): Promise<FolderMigrationStatus[]> {
  return isTauri() ? invoke("folder_migration_statuses") : [];
}

export async function restoreFolderMigrationSource(id: string): Promise<FolderMigrationStatus> {
  return invoke("restore_folder_migration_source", { id });
}

export async function mapFolderMigrationSelection(id: string, paths: string[]): Promise<(string | null)[]> {
  return isTauri() ? invoke("folder_migration_selection", { id, paths }) : paths.map(() => null);
}

// The browser fixture follows the same revision and directory rules as native
// tag browsing. Native queries only use committed data.
const demoTagObserved = new Set<string>();
const demoTagListeners = new Set<(path: string | null) => void>();

function observeDemoKeywords(asset: AssetSummary) {
  const embedded = demoEmbeddedKeywords(asset);
  if (!demoTagObserved.has(asset.path)) {
    demoTagObserved.add(asset.path);
    if (embedded.flat.length || embedded.hierarchical.length) {
      for (const listener of demoTagListeners) listener(asset.path);
    }
  }
  return embedded;
}

let demoTagScan: TagScanStatus = { running: false, paused: false, cancelled: false, readingEmbedded: false, processed: 0, failed: 0 };
const demoTagScanListeners = new Set<(status: TagScanStatus) => void>();
let demoTagScanTimer: ReturnType<typeof setTimeout> | undefined;
let demoTagScanStep: (() => void) | undefined;

function publishDemoTagScan(): void {
  for (const listener of demoTagScanListeners) listener({ ...demoTagScan });
}

function demoEmbeddedKeywords(asset: AssetSummary) {
  const coast = ["coastline-dawn.CR3", "silver-grain.jpg", "proof-select.jpg"].includes(asset.name);
  return {
    flat: asset.kind === "heif" ? ["embedded-demo"] : coast ? ["Coast"] : [],
    hierarchical: coast ? ["Places|Coast"] : [],
  };
}

function demoTagMembers() {
  const byId = new Map(demoTags.map((tag) => [tag.id, tag]));
  return demoAssets.flatMap((asset) => {
    const root = demoRoots.filter((path) => asset.path.startsWith(`${path}/`)).sort((a, b) => b.length - a.length)[0];
    if (!root) return [];
    const tags = [...demoEffectiveTagIds(asset.path)].flatMap((id) => byId.get(id) ?? []);
    const embedded = demoTagObserved.has(asset.path) ? demoEmbeddedKeywords(asset) : undefined;
    const paths = [...tags.map((tag) => tag.path), ...embeddedOnlyTagPaths(tags, embedded?.flat ?? [], embedded?.hierarchical ?? [])];
    return paths.length ? [{ asset, root, paths }] : [];
  });
}

export async function getTagBrowseRevision(): Promise<string> {
  if (isTauri()) return invoke("tag_browse_revision");
  return JSON.stringify([demoRoots, demoTagMembers().map(({ asset, paths }) =>
    [asset.id, paths, asset.rating, asset.colorLabel, asset.pickLabel])]);
}

export async function getTagBrowseTree(): Promise<TagBrowseTree> {
  if (isTauri()) {
    perfMark("tags:tree-requested");
    const tree = await invoke("tag_browse_tree");
    perfMark("tags:tree-returned", { count: tree.count });
    return tree;
  }
  const nodes = new Map<string, TagBrowseTree["nodes"][number]>();
  const members = demoTagMembers();
  for (const { paths } of members) {
    const seen = new Set<string>();
    for (const fullPath of paths) {
      const parts = fullPath.split("|");
      for (let index = 0; index < parts.length; index++) {
        const parent = parts.slice(0, index).join("|");
        const path = parts.slice(0, index + 1).join("|");
        const key = path.toLowerCase();
        if (seen.has(key)) continue;
        seen.add(key);
        const node = nodes.get(key);
        if (node) node.count++;
        else nodes.set(key, { key, parentKey: parent.toLowerCase() || null, name: parts[index], path, count: 1 });
      }
    }
  }
  return { revision: await getTagBrowseRevision(), count: members.length, nodes: [...nodes.values()], roots: [...demoRoots] };
}

export async function getTagBrowsePage(query: TagBrowseQuery, offset: number): Promise<TagBrowsePage> {
  if (isTauri()) {
    perfMark("tags:page-requested", { offset, home: query.directory === null });
    const page = await invoke("tag_browse_page", { query, offset });
    perfMark("tags:page-returned", { offset, home: query.directory === null, total: page.total });
    return page;
  }
  if (query.revision !== await getTagBrowseRevision()) throw new Error("tag browse revision changed");
  const treeLayout = query.layout === "tree";
  const treeHome = treeLayout && query.directory === null;
  const search = query.search?.trim().toLowerCase();
  const parentPath = (path: string) => path.slice(0, path.lastIndexOf("/"));
  const folderCard = (path: string, root: string, count: number): TagBrowseFolder => ({
    path, root, count, name: path.split("/").at(-1) ?? path, relativePath: path.slice(root.lastIndexOf("/") + 1),
  });
  const folders = new Map<string, { card: TagBrowseFolder; modifiedAtMs: number; sizeBytes: number }>();
  const photos: AssetSummary[] = [];
  for (const member of demoTagMembers()) {
    const hasTag = (tagKey: string) => member.paths.some((path) => {
      const key = path.toLowerCase();
      return key === tagKey || key.startsWith(`${tagKey}|`);
    });
    if (query.tagKey !== null && !hasTag(query.tagKey)) continue;
    if (search && !member.asset.name.toLowerCase().includes(search)) continue;
    if (query.tagKeys.length && !(query.tagMatch === "any" ? query.tagKeys.some(hasTag) : query.tagKeys.every(hasTag))) continue;
    if (!matchesAssetMarkings(member.asset, query)) continue;
    const parent = parentPath(member.asset.path);
    const root = query.root ?? member.root;
    let folder = treeHome ? member.root : parent;
    if (query.directory) {
      if (treeLayout && root !== member.root) continue;
      if (parent === query.directory) {
        photos.push(member.asset);
        continue;
      }
      if (!parent.startsWith(`${query.directory}/`)) continue;
      folder = `${query.directory}/${parent.slice(query.directory.length + 1).split("/")[0]}`;
    }
    const entry = folders.get(folder) ?? { card: folderCard(folder, root, 0), modifiedAtMs: 0, sizeBytes: 0 };
    entry.card.count++;
    entry.modifiedAtMs = Math.max(entry.modifiedAtMs, member.asset.modifiedAtMs);
    entry.sizeBytes += member.asset.sizeBytes;
    folders.set(folder, entry);
  }
  const visibleFolders = [...folders.values()].sort((left, right) => {
    const primary = query.sort === "modified" ? left.modifiedAtMs - right.modifiedAtMs
      : query.sort === "size" ? left.sizeBytes - right.sizeBytes : 0;
    const order = primary || left.card.name.toLowerCase().localeCompare(right.card.name.toLowerCase())
      || left.card.path.localeCompare(right.card.path);
    return query.direction === "descending" ? -order : order;
  });
  const items: TagBrowsePage["items"] = [
    ...visibleFolders.map(({ card: folder }) => {
      if (!treeLayout || treeHome) return { type: "folder" as const, folder };
      let target = folder.path;
      while (!demoAssets.some((asset) => parentPath(asset.path) === target)) {
        const children = demoDirectories.filter((entry) => parentPath(entry.path) === target);
        if (children.length !== 1 || demoRoots.includes(children[0].path)) break;
        target = children[0].path;
      }
      return { type: "folder" as const, folder: {
        ...folderCard(target, folder.root, folder.count),
        name: target.slice(parentPath(folder.path).length + 1).split("/").join(" / "),
      } };
    }),
    ...filterAndSortAssets(photos, { sort: query.sort, direction: query.direction, pageSize: 250 }).map((asset) => ({ type: "asset" as const, asset })),
  ];
  return { items: items.slice(offset, offset + 250), total: items.length, photoCount: photos.length,
    nextCursor: offset + 250 < items.length ? offset + 250 : null };
}

export async function getTagScanStatus(): Promise<TagScanStatus> {
  return isTauri() ? invoke("tag_scan_status") : { ...demoTagScan };
}

export async function onTagScanProgress(callback: (status: TagScanStatus) => void): Promise<UnlistenFn> {
  if (isTauri()) return listen<TagScanStatus>("tag-scan-progress", (event) => callback(event.payload));
  demoTagScanListeners.add(callback);
  return () => { demoTagScanListeners.delete(callback); };
}

export async function startTagScan(root: string | null): Promise<void> {
  if (isTauri()) return invoke("start_tag_scan", { root });
  if (demoTagScan.running) return;
  demoTagScan = { running: true, paused: false, cancelled: false, readingEmbedded: false, processed: 0, failed: 0 };
  const assets = demoAssets.filter((asset) => (root ? [root] : demoRoots).some((path) => asset.path.startsWith(`${path}/`)));
  const next = () => {
    const asset = demoTagScan.cancelled ? undefined : assets[demoTagScan.processed];
    if (asset) {
      demoTagScan.processed++;
      if (demoTagScan.readingEmbedded) observeDemoKeywords(asset);
    } else if (!demoTagScan.cancelled && !demoTagScan.readingEmbedded) {
      demoTagScan.readingEmbedded = true;
      demoTagScan.processed = 0;
    } else {
      demoTagScan.running = false;
    }
    if (demoTagScan.running) demoTagScanTimer = setTimeout(next, demoTagScan.readingEmbedded ? 35 : 15);
    else demoTagScanStep = undefined;
    publishDemoTagScan();
  };
  demoTagScanStep = next;
  next();
}

export async function cancelTagScan(): Promise<void> {
  if (isTauri()) return invoke("cancel_tag_scan");
  if (!demoTagScan.running) return;
  clearTimeout(demoTagScanTimer);
  demoTagScan.cancelled = true;
  demoTagScan.paused = false;
  demoTagScanStep?.();
}

export async function setTagScanPaused(paused: boolean): Promise<void> {
  if (isTauri()) return invoke("set_tag_scan_paused", { paused });
  if (!demoTagScan.running || demoTagScan.paused === paused) return;
  demoTagScan.paused = paused;
  if (paused) {
    clearTimeout(demoTagScanTimer);
    publishDemoTagScan();
  } else {
    demoTagScanStep?.();
  }
}

export async function warmTagDirectory(root: string, directory: string, snapshotRevision: number): Promise<void> {
  if (isTauri()) return invoke("warm_tag_directory", { root, directory, snapshotRevision });
  for (const asset of demoAssets) {
    if (asset.path === `${directory}/${asset.name}`) observeDemoKeywords(asset);
  }
}

export async function stopWarmingTags(): Promise<void> {
  if (isTauri()) await invoke("stop_warming_tags");
}

export async function setTagDisplayDirectory(root: string, directory: string): Promise<void> {
  if (isTauri()) await invoke("set_tag_display_directory", { root, directory });
}

// The native picker grants one local file. The browser demo has no native
// compositor and never asks for filesystem access.
import type { VideoAction, VideoState } from "@/generated/contracts";
export function nativeVideoSupported() {
  return isTauri();
}
export async function openVideo(launchOnly = false): Promise<number | null> {
  return nativeVideoSupported() ? invoke("open_video", { launchOnly }) : null;
}
export async function openGalleryVideo(sessionId: string, asset: AssetSummary): Promise<number | null> {
  if (!nativeVideoSupported()) return null;
  return invoke("open_gallery_video", { sessionId, asset });
}
export type VideoRect = [number, number, number, number];
export async function updateVideo(id: number, action?: VideoAction, rect?: VideoRect, controls?: VideoRect, controlsOpacity?: number): Promise<VideoState> {
  if (!nativeVideoSupported()) throw Error("Native video unavailable");
  const state = await invoke("update_video", { id, action, rect, controls, controlsOpacity });
  if (!action && isPerfActive()) perfMark("video:poll", { id, ...state });
  return state;
}
export async function closeVideo(id: number): Promise<void> {
  if (!nativeVideoSupported()) return;
  await invoke("close_video", { id });
  perfMark("video:released", { id });
}

// Browser demo has no native video output or access to the user's LUT library.
export async function listVideoLuts() {
  return nativeVideoSupported() ? invoke("list_video_luts") : [];
}
export async function importVideoLut() {
  return nativeVideoSupported() ? invoke("import_video_lut") : null;
}
