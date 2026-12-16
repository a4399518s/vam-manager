import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";

import type {
  AiTagPreview,
  AiTagProgress,
  AiTagReport,
  Bootstrap,
  CharacterDetail,
  CharacterExportPlan,
  CharacterExportReport,
  CharacterIndexProgress,
  CharacterIndexReport,
  CharacterPresetSyncProgress,
  CharacterPage,
  CharacterSummary,
  ClothingDetail,
  ClothingCleanupReport,
  ClothingIndexProgress,
  ClothingIndexReport,
  ClothingPage,
  ClothingSummary,
  ClothingSyncReport,
  ClothingTagOverview,
  DataMigrationReport,
  DeletePreview,
  DeleteReport,
  DirectoryListing,
  DuplicateKeepPair,
  DuplicateReport,
  ExportPreview,
  ExportReport,
  GameInstall,
  GroupExportReport,
  GroupImportReport,
  GroupMembershipApplyReport,
  GroupMembershipCount,
  HardlinkMergeReport,
  HubDetail,
  HubInstallPlan,
  HubInstallProgress,
  HubInstallReport,
  HubMeta,
  HubProxyTestResult,
  HubResource,
  HubSearchQuery,
  HubSearchResult,
  JointIndexProgress,
  JointIndexReport,
  LibraryCounts,
  LibraryRoot,
  LlmTestResult,
  OdApplyReport,
  OdApplyProgress,
  OdGroupAddReport,
  OdGroupSyncReport,
  OdRestoreReport,
  OdSelectionPreview,
  OdStatus,
  PackageDetail,
  PackageGroup,
  PackagePage,
  PackageQuery,
  PackageSummary,
  PackageTag,
  PersonDetectStatus,
  ScanProgress,
  ScanResult,
  TagInput,
  TagOverview,
  TrashEmptyReport,
  TrashList,
} from "./types";

export const api = {
  bootstrap: () => invoke<Bootstrap>("bootstrap"),
  addGame: (exePath: string) => invoke<GameInstall>("add_game", { exePath }),
  updateGame: (gameId: string, name: string, launchMode?: string | null) =>
    invoke<GameInstall>("update_game", { gameId, name, launchMode }),
  deleteGame: (gameId: string) => invoke<void>("delete_game", { gameId }),
  setCurrentGame: (gameId: string) => invoke<void>("set_current_game", { gameId }),
  listLibraries: (gameId: string) => invoke<LibraryRoot[]>("list_libraries", { gameId }),
  addLibrary: (gameId: string, path: string) =>
    invoke<LibraryRoot>("add_library", { gameId, path }),
  removeLibrary: (libraryId: string) => invoke<void>("remove_library", { libraryId }),
  setLibraryEnabled: (libraryId: string, enabled: boolean) =>
    invoke<void>("set_library_enabled", { libraryId, enabled }),
  libraryCounts: (libraryId: string) =>
    invoke<LibraryCounts>("library_counts", { libraryId }),
  startScan: (gameId: string) => invoke<void>("start_scan", { gameId }),
  cancelScan: () => invoke<void>("cancel_scan"),
  listPackages: (query: PackageQuery) => invoke<PackagePage>("list_packages", { query }),
  getPackage: (packageId: number) => invoke<PackageDetail>("get_package", { packageId }),
  browseDirectory: (query: PackageQuery) =>
    invoke<DirectoryListing>("browse_directory", { query }),
  ensureThumbnail: (packageId: number) =>
    invoke<string | null>("ensure_thumbnail", { packageId }),
  openPackageFolder: (packageId: number) =>
    invoke<void>("open_package_folder", { packageId }),
  launchGame: (gameId: string) => invoke<void>("launch_game", { gameId }),
  isGameRunning: () => invoke<boolean>("is_game_running"),
  openFolder: (path: string) => invoke<void>("open_folder", { path }),
  deletePreview: (packageIds: number[]) =>
    invoke<DeletePreview>("delete_preview", { packageIds }),
  deletePackages: (
    packageIds: number[],
    includeOrphans: boolean,
    duplicateKeep?: DuplicateKeepPair[],
  ) =>
    invoke<DeleteReport>("delete_packages", {
      packageIds,
      includeOrphans,
      duplicateKeep,
    }),
  findDuplicatePackages: (gameId: string) =>
    invoke<DuplicateReport>("find_duplicate_packages", { gameId }),
  mergeDuplicateHardlink: (gameId: string, keepId: number, removeIds: number[]) =>
    invoke<HardlinkMergeReport>("merge_duplicate_hardlink", {
      gameId,
      keepId,
      removeIds,
    }),
  exportPreview: (packageIds: number[], includeDependencies: boolean) =>
    invoke<ExportPreview>("export_preview", { packageIds, includeDependencies }),
  exportPackages: (
    packageIds: number[],
    includeDependencies: boolean,
    targetDir: string,
    mode: "copy" | "move",
    conflict: "skip" | "overwrite" | "rename",
  ) =>
    invoke<ExportReport>("export_packages", {
      packageIds,
      includeDependencies,
      targetDir,
      mode,
      conflict,
    }),
  clearPackages: () => invoke<void>("clear_packages"),
  exportMissingDependencies: (gameId: string, targetPath: string) =>
    invoke<number>("export_missing_dependencies", { gameId, targetPath }),
  trashList: (gameId: string) => invoke<TrashList>("trash_list", { gameId }),
  trashEmpty: (gameId: string, deleteFiles: boolean) =>
    invoke<TrashEmptyReport>("trash_empty", { gameId, deleteFiles }),
  restorePackages: (packageIds: number[]) =>
    invoke<number>("restore_packages", { packageIds }),
  setSetting: (key: string, value: string) =>
    invoke<void>("set_setting", { key, value }),
  revealDataDir: () => invoke<void>("reveal_data_dir"),
  migrateDataRoot: (path: string) =>
    invoke<DataMigrationReport>("migrate_data_root", { path }),
  saveDataRoot: (path: string) => invoke<void>("save_data_root", { path }),
  odStatus: (gameId: string) => invoke<OdStatus>("od_status", { gameId }),
  relaunchAsAdmin: () => invoke<void>("relaunch_as_admin"),
  odPreviewGroups: (gameId: string, groupIds: string[]) =>
    invoke<OdSelectionPreview>("od_preview_groups", { gameId, groupIds }),
  odSelection: (gameId: string) => invoke<PackageSummary[]>("od_selection", { gameId }),
  odAddSelection: (gameId: string, packageIds: number[]) =>
    invoke<number>("od_add_selection", { gameId, packageIds }),
  odRemoveSelection: (gameId: string, packageIds: number[]) =>
    invoke<number>("od_remove_selection", { gameId, packageIds }),
  odClearSelection: (gameId: string) => invoke<void>("od_clear_selection", { gameId }),
  odApply: (gameId: string) => invoke<OdApplyReport>("od_apply", { gameId }),
  odSyncGroups: (gameId: string, groupIds: string[]) =>
    invoke<OdGroupSyncReport>("od_sync_groups", { gameId, groupIds }),
  odSaveGroups: (gameId: string, groupIds: string[]) =>
    invoke<void>("od_save_groups", { gameId, groupIds }),
  odRestore: (gameId: string) => invoke<OdRestoreReport>("od_restore", { gameId }),
  odAddGroupSelection: (gameId: string, groupId: string) =>
    invoke<OdGroupAddReport>("od_add_group_selection", { gameId, groupId }),
  // ---------- 分组 ----------
  groupList: (gameId: string) => invoke<PackageGroup[]>("group_list", { gameId }),
  groupCreate: (gameId: string, name: string, parentId?: string | null) =>
    invoke<string>("group_create", { gameId, name, parentId }),
  groupRename: (groupId: string, name: string) =>
    invoke<void>("group_rename", { groupId, name }),
  groupDelete: (groupId: string) => invoke<void>("group_delete", { groupId }),
  groupAddPackages: (groupId: string, packageIds: number[]) =>
    invoke<number>("group_add_packages", { groupId, packageIds }),
  groupRemovePackage: (groupId: string, packageId: number) =>
    invoke<void>("group_remove_package", { groupId, packageId }),
  groupRemovePackages: (groupId: string, packageIds: number[]) =>
    invoke<number>("group_remove_packages", { groupId, packageIds }),
  groupClear: (groupId: string) => invoke<number>("group_clear", { groupId }),
  groupMove: (groupId: string, parentId: string | null, beforeId: string | null) =>
    invoke<void>("group_move", { groupId, parentId, beforeId }),
  groupPackages: (groupId: string) =>
    invoke<PackageSummary[]>("group_packages", { groupId }),
  groupPackageIds: (groupId: string) =>
    invoke<number[]>("group_package_ids", { groupId }),
  groupSetPackages: (groupId: string, addIds: number[], removeIds: number[]) =>
    invoke<number>("group_set_packages", { groupId, addIds, removeIds }),
  groupMembershipCounts: (gameId: string, packageIds: number[]) =>
    invoke<GroupMembershipCount[]>("group_membership_counts", { gameId, packageIds }),
  groupApplyMembership: (
    gameId: string,
    packageIds: number[],
    addGroupIds: string[],
    removeGroupIds: string[],
    newGroupNames: string[],
  ) =>
    invoke<GroupMembershipApplyReport>("group_apply_membership", {
      gameId,
      packageIds,
      addGroupIds,
      removeGroupIds,
      newGroupNames,
    }),
  groupExport: (gameId: string, targetPath: string) =>
    invoke<GroupExportReport>("group_export", { gameId, targetPath }),
  groupImport: (gameId: string, sourcePath: string) =>
    invoke<GroupImportReport>("group_import", { gameId, sourcePath }),
  packageGroups: (packageId: number) =>
    invoke<string[]>("package_groups", { packageId }),
  // ---------- VaM Hub ----------
  hubMeta: (force?: boolean) => invoke<HubMeta>("hub_meta", { force }),
  hubSearch: (query: HubSearchQuery) => invoke<HubSearchResult>("hub_search", { query }),
  hubDetail: (resourceId?: string, packageName?: string) =>
    invoke<HubDetail>("hub_detail", { resourceId, packageName }),
  hubWishlistList: () => invoke<HubResource[]>("hub_wishlist_list"),
  hubWishlistAdd: (resource: HubResource) =>
    invoke<void>("hub_wishlist_add", { resource }),
  hubWishlistRemove: (resourceId: string) =>
    invoke<void>("hub_wishlist_remove", { resourceId }),
  hubWishlistClear: () => invoke<void>("hub_wishlist_clear"),
  hubInstall: (gameId: string, resourceId: string) =>
    invoke<HubInstallPlan>("hub_install", { gameId, resourceId }),
  hubInstallMissingDeps: (gameId: string) =>
    invoke<HubInstallPlan>("hub_install_missing_deps", { gameId }),
  hubImage: (url: string) => invoke<string>("hub_image", { url }),
  hubCancelInstall: () => invoke<void>("hub_cancel_install"),
  hubTestProxy: () => invoke<HubProxyTestResult>("hub_test_proxy"),
  // ---------- 标签系统 ----------
  tagOverview: (gameId: string) => invoke<TagOverview>("tag_overview", { gameId }),
  tagCreate: (input: TagInput) => invoke<number>("tag_create", { input }),
  tagUpdate: (tagId: number, category: string, name: string, color: string) =>
    invoke<void>("tag_update", { tagId, category, name, color }),
  tagDelete: (tagId: number) => invoke<void>("tag_delete", { tagId }),
  tagPackageTags: (packageId: number) =>
    invoke<PackageTag[]>("tag_package_tags", { packageId }),
  tagSetPackage: (packageId: number, tags: TagInput[]) =>
    invoke<PackageTag[]>("tag_set_package", { packageId, tags }),
  tagBulkAdd: (packageIds: number[], tags: TagInput[]) =>
    invoke<number>("tag_bulk_add", { packageIds, tags }),
  tagBulkRemove: (packageIds: number[], tags: TagInput[]) =>
    invoke<number>("tag_bulk_remove", { packageIds, tags }),
  // ---------- 大模型自动打标签 ----------
  llmTest: () => invoke<LlmTestResult>("llm_test"),
  llmDefaultSystemPrompt: () => invoke<string>("llm_default_system_prompt"),
  aiTagPreview: (
    gameId: string,
    scope: string,
    onlyUntagged: boolean,
    skipDetected: boolean,
    packageIds?: number[],
  ) =>
    invoke<AiTagPreview>("ai_tag_preview", {
      gameId,
      scope,
      onlyUntagged,
      skipDetected,
      packageIds: packageIds ?? null,
    }),
  aiTagStart: (
    gameId: string,
    scope: string,
    onlyUntagged: boolean,
    overwrite: boolean,
    packageIds: number[] | null,
    limit: number,
  ) =>
    invoke<AiTagPreview>("ai_tag_start", {
      gameId,
      scope,
      onlyUntagged,
      overwrite,
      packageIds,
      limit,
    }),
  aiTagCancel: () => invoke<void>("ai_tag_cancel"),
  // ---------- YOLO + MiVOLO v2 人物检测 ----------
  personDetectStatus: () => invoke<PersonDetectStatus>("person_detect_status"),
  personDetectSetup: () => invoke<PersonDetectStatus>("person_detect_setup"),
  personDetectDownloadModels: () => invoke<string>("person_detect_download_models"),
  personDetectStart: (
    gameId: string,
    scope: string,
    packageIds: number[] | null,
    limit: number,
    overwrite: boolean,
  ) =>
    invoke<AiTagPreview>("person_detect_start", {
      gameId,
      scope,
      packageIds,
      limit,
      overwrite,
    }),
  // ---------- 人物库 ----------
  charactersList: (
    gameId: string,
    page: number,
    pageSize: number,
    search: string,
    gender: string,
    packageId: number | null,
    sourceType?: string,
    groupId?: string,
    depState?: string,
    pinState?: string,
    sort?: string,
  ) =>
    invoke<CharacterPage>("characters_list", {
      gameId,
      page,
      pageSize,
      search,
      gender,
      packageId,
      sourceType,
      groupId,
      depState,
      pinState,
      sort,
    }),
  characterDetail: (characterId: number) =>
    invoke<CharacterDetail>("character_detail", { characterId }),
  characterSetPinned: (ids: number[], pinned: boolean) =>
    invoke<number>("characters_set_pinned", { ids, pinned }),
  characterSyncPresets: () =>
    invoke<{ synced: number; failed: number; warnings: string[] }>("characters_sync_presets"),
  characterClearPresets: () =>
    invoke<{ removed: number; failed: number; warnings: string[] }>("characters_clear_presets"),
  charactersForPackage: (packageId: number, refresh?: boolean) =>
    invoke<CharacterSummary[]>("characters_for_package", { packageId, refresh }),
  ensurePackageCharacters: (packageId: number) =>
    invoke<CharacterSummary[]>("ensure_package_characters", { packageId }),
  ensureCharacterThumbnail: (characterId: number) =>
    invoke<string | null>("ensure_character_thumbnail", { characterId }),
  characterIndexStart: (gameId: string, packageIds?: number[] | null) =>
    invoke<void>("character_index_start", { gameId, packageIds }),
  characterIndexCancel: () => invoke<void>("character_index_cancel"),
  charactersSyncIndex: (gameId: string) =>
    invoke<number>("characters_sync_index", { gameId }),
  characterIndexStatus: () =>
    invoke<CharacterIndexProgress>("character_index_status"),
  characterExportPlan: (characterIds: number[]) =>
    invoke<CharacterExportPlan>("character_export_plan", { characterIds }),
  characterExport: (
    characterIds: number[],
    overwrite: boolean,
    withThumbnail: boolean,
    fileName?: string | null,
  ) =>
    invoke<CharacterExportReport>("character_export", {
      characterIds,
      overwrite,
      withThumbnail,
      fileName: fileName ?? null,
    }),
  // ---------- 服装库 ----------
  clothingList: (
    gameId: string,
    page: number,
    pageSize: number,
    search: string,
    gender: string,
    packageId: number | null,
    groupId?: string,
    depState?: string,
    tagKeys?: string[],
    tagMode?: "any" | "all",
    tagState?: string,
    pinState?: string,
    sort?: string,
  ) =>
    invoke<ClothingPage>("clothing_list", {
      gameId,
      page,
      pageSize,
      search,
      gender,
      packageId,
      groupId,
      depState,
      tagKeys: tagKeys ?? [],
      tagMode,
      tagState,
      pinState,
      sort,
    }),
  clothingDetail: (clothingId: number) =>
    invoke<ClothingDetail>("clothing_detail", { clothingId }),
  clothingSetPinned: (clothingIds: number[], pinned: boolean) =>
    invoke<number>("clothing_set_pinned", { clothingIds, pinned }),
  clothingRefreshAutoPins: (gameId: string) =>
    invoke<void>("clothing_refresh_auto_pins", { gameId }),
  clothingSyncPinned: (gameId: string) =>
    invoke<ClothingSyncReport>("clothing_sync_pinned", { gameId }),
  clothingExport: (gameId: string, clothingIds: number[]) =>
    invoke<ClothingSyncReport>("clothing_export", { gameId, clothingIds }),
  clothingTagOverview: (gameId: string) =>
    invoke<ClothingTagOverview>("clothing_tag_overview", { gameId }),
  clothingForPackage: (packageId: number, refresh?: boolean) =>
    invoke<ClothingSummary[]>("clothing_for_package", { packageId, refresh }),
  ensurePackageClothing: (packageId: number) =>
    invoke<ClothingSummary[]>("ensure_package_clothing", { packageId }),
  ensureClothingThumbnail: (clothingId: number) =>
    invoke<string | null>("ensure_clothing_thumbnail", { clothingId }),
  clothingIndexStart: (gameId: string, packageIds?: number[] | null) =>
    invoke<void>("clothing_index_start", { gameId, packageIds }),
  clothingIndexCancel: () => invoke<void>("clothing_index_cancel"),
  clothingSyncIndex: (gameId: string) =>
    invoke<number>("clothing_sync_index", { gameId }),
  clothingCleanupSynced: (gameId: string) =>
    invoke<ClothingCleanupReport>("clothing_cleanup_synced", { gameId }),
  clothingIndexStatus: () =>
    invoke<ClothingIndexProgress>("clothing_index_status"),
  // ---------- 人物 + 服装联合索引 ----------
  jointIndexStart: (gameId: string, rebuild: boolean, characters: boolean, clothing: boolean) =>
    invoke<void>("joint_index_start", { gameId, rebuild, characters, clothing }),
  jointIndexCancel: () => invoke<void>("joint_index_cancel"),
  jointIndexStatus: () => invoke<JointIndexProgress>("joint_index_status"),
};

export function onScanProgress(
  handler: (progress: ScanProgress) => void,
): Promise<UnlistenFn> {
  return listen<ScanProgress>("scan-progress", (event) => handler(event.payload));
}

/** 按需启动同步的分阶段进度（预检/清理/创建链接/收藏）。 */
export function onOdApplyProgress(
  handler: (progress: OdApplyProgress) => void,
): Promise<UnlistenFn> {
  return listen<OdApplyProgress>("od-apply-progress", (event) => handler(event.payload));
}

export function onScanComplete(
  handler: (result: ScanResult) => void,
): Promise<UnlistenFn> {
  return listen<ScanResult>("scan-complete", (event) => handler(event.payload));
}

export function onScanError(handler: (message: string) => void): Promise<UnlistenFn> {
  return listen<string>("scan-complete-error", (event) => handler(event.payload));
}

export function onHubInstallProgress(
  handler: (progress: HubInstallProgress) => void,
): Promise<UnlistenFn> {
  return listen<HubInstallProgress>("hub-install-progress", (event) =>
    handler(event.payload),
  );
}

export function onHubInstallComplete(
  handler: (report: HubInstallReport) => void,
): Promise<UnlistenFn> {
  return listen<HubInstallReport>("hub-install-complete", (event) =>
    handler(event.payload),
  );
}

export function onHubInstallError(
  handler: (message: string) => void,
): Promise<UnlistenFn> {
  return listen<string>("hub-install-error", (event) => handler(event.payload));
}

export function onAiTagProgress(
  handler: (progress: AiTagProgress) => void,
): Promise<UnlistenFn> {
  return listen<AiTagProgress>("ai-tag-progress", (event) => handler(event.payload));
}

export function onAiTagComplete(
  handler: (report: AiTagReport) => void,
): Promise<UnlistenFn> {
  return listen<AiTagReport>("ai-tag-complete", (event) => handler(event.payload));
}

export function onPresetSyncProgress(
  handler: (progress: CharacterPresetSyncProgress) => void,
): Promise<UnlistenFn> {
  return listen<CharacterPresetSyncProgress>("character-preset-sync-progress", (event) =>
    handler(event.payload),
  );
}

export function onCharacterIndexProgress(
  handler: (progress: CharacterIndexProgress) => void,
): Promise<UnlistenFn> {
  return listen<CharacterIndexProgress>("character-index-progress", (event) =>
    handler(event.payload),
  );
}

export function onCharacterIndexComplete(
  handler: (report: CharacterIndexReport) => void,
): Promise<UnlistenFn> {
  return listen<CharacterIndexReport>("character-index-complete", (event) =>
    handler(event.payload),
  );
}

export function onClothingIndexProgress(
  handler: (progress: ClothingIndexProgress) => void,
): Promise<UnlistenFn> {
  return listen<ClothingIndexProgress>("clothing-index-progress", (event) =>
    handler(event.payload),
  );
}

export function onClothingIndexComplete(
  handler: (report: ClothingIndexReport) => void,
): Promise<UnlistenFn> {
  return listen<ClothingIndexReport>("clothing-index-complete", (event) =>
    handler(event.payload),
  );
}

export function onJointIndexProgress(
  handler: (progress: JointIndexProgress) => void,
): Promise<UnlistenFn> {
  return listen<JointIndexProgress>("joint-index-progress", (event) =>
    handler(event.payload),
  );
}

export function onJointIndexComplete(
  handler: (report: JointIndexReport) => void,
): Promise<UnlistenFn> {
  return listen<JointIndexReport>("joint-index-complete", (event) =>
    handler(event.payload),
  );
}

export async function pickExe(): Promise<string | null> {
  const selected = await open({
    multiple: false,
    directory: false,
    filters: [{ name: "VaM 启动程序", extensions: ["exe"] }],
  });
  return typeof selected === "string" ? selected : null;
}

export async function pickDirectory(defaultPath?: string): Promise<string | null> {
  const selected = await open({ multiple: false, directory: true, defaultPath });
  return typeof selected === "string" ? selected : null;
}

export async function pickFile(label: string, extensions: string[]): Promise<string | null> {
  const selected = await open({
    multiple: false,
    directory: false,
    filters: [{ name: label, extensions }],
  });
  return typeof selected === "string" ? selected : null;
}

export async function pickSavePath(
  defaultName: string,
  label = "CSV 清单",
  extensions = ["csv"],
): Promise<string | null> {
  const selected = await save({
    defaultPath: defaultName,
    filters: [{ name: label, extensions }],
  });
  return typeof selected === "string" ? selected : null;
}

export function thumbnailUrl(path: string | null): string | null {
  if (!path) return null;
  try {
    return convertFileSrc(path);
  } catch {
    return null;
  }
}
