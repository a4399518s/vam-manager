export type Page =
  | "home"
  | "library"
  | "characters"
  | "clothing"
  | "groups"
  | "tags"
  | "hub"
  | "ondemand"
  | "tasks"
  | "trash"
  | "settings";

/** 全局任务队列的任务类型与状态。 */
export type TaskKind = "scan" | "background" | "sync";
export type TaskStatus = "queued" | "running" | "done" | "failed" | "cancelled";

export interface QueueTask {
  id: number;
  kind: TaskKind;
  label: string;
  status: TaskStatus;
  detail: string;
  createdAt: number;
  finishedAt?: number;
  /** 后台任务链的勾选项。 */
  background?: { characters: boolean; clothing: boolean; tag: boolean; detect: boolean };
  rebuild?: boolean;
  /** 资源同步 / 清理的参数。 */
  sync?: { action: "sync" | "cleanup"; characters: boolean; clothing: boolean };
}

export interface GameInstall {
  id: string;
  name: string;
  exePath: string;
  rootDir: string;
  launchMode: string;
  createdAt: string;
  updatedAt: string;
  packageCount: number;
  libraryCount: number;
}

export interface LibraryRoot {
  id: string;
  gameId: string;
  path: string;
  kind: "default" | "external";
  enabled: boolean;
  packageCount: number;
}

export interface Totals {
  packages: number;
  missing: number;
  libraries: number;
  diskBytes: number;
  /** 当前游戏已建立索引的人物数量。 */
  characters: number;
  /** 当前游戏已建立索引的服装数量。 */
  clothing: number;
}

export interface ScanRunInfo {
  id: number;
  gameId: string;
  rootId: string;
  startedAt: string;
  finishedAt: string | null;
  status: string;
  total: number;
  added: number;
  updated: number;
  skipped: number;
  missing: number;
  corrupt: number;
  error: string | null;
}

export interface Bootstrap {
  version: string;
  games: GameInstall[];
  currentGameId: string | null;
  libraries: LibraryRoot[];
  totals: Totals;
  lastScan: ScanRunInfo | null;
  configFile: string;
  dataDir: string;
  cacheDir: string;
  trashDir: string;
  logsDir: string;
  gameRunning: boolean;
  /** 当前进程是否以管理员（提升）权限运行。 */
  isAdmin: boolean;
  settings: Record<string, string>;
}

/** 人物检测属性（YOLO + MiVOLO v2），独立于标签系统。 */
export interface PersonStats {
  personCount: number;
  maleCount: number;
  femaleCount: number;
  unknownCount: number;
  updatedAt: string;
}

export interface PackageSummary {
  id: number;
  rootId: string;
  libraryName: string;
  libraryPath: string;
  relPath: string;
  fileName: string;
  author: string;
  packageName: string;
  version: string;
  title: string;
  sizeBytes: number;
  mtime: number;
  status: "ok" | "disabled" | "corrupt" | "missing" | string;
  metaStatus: string;
  primaryType: string;
  contentTypes: string[];
  dependencyCount: number;
  missingDependencyCount: number;
  thumbCachePath: string | null;
  /** 首次入库时间（ISO 字符串）。 */
  firstSeenAt: string;
  tags: PackageTag[];
  /** 未检测过的包为 null。 */
  person?: PersonStats | null;
}

export interface DependencyEdge {
  id: number;
  rawRef: string;
  depAuthor: string;
  depPackage: string;
  depVersion: string;
  missing: boolean;
  resolvedPackageId: number | null;
  resolvedFileName: string | null;
  resolvedTitle: string | null;
}

export interface ReverseDependency {
  packageId: number;
  fileName: string;
  author: string;
  packageName: string;
  version: string;
  title: string;
  rawRef: string;
}

export interface ContentItem {
  id: number;
  internalPath: string;
  itemType: string;
  displayName: string;
}

export interface PackageDetail extends PackageSummary {
  /** 真实文件绝对路径。 */
  filePath: string;
  /** 已移除的重复副本相对路径（按移除时间从新到旧）。 */
  removedPaths: string[];
  description: string;
  license: string;
  promotionalLink: string;
  metaJson: string;
  dependencies: DependencyEdge[];
  reverseDependencies: ReverseDependency[];
  contents: ContentItem[];
  contentSummary: Record<string, number>;
  tags: PackageTag[];
}

export interface PackagePage {
  items: PackageSummary[];
  total: number;
}

export interface DuplicateDependentCount {
  packageId: number;
  dependentCount: number;
}

export interface DuplicateGroup {
  key: string;
  author: string;
  packageName: string;
  version: string;
  /** 已按推荐保留优先级排序，第一项为建议保留副本 */
  packages: PackageSummary[];
  /** 每个副本当前被多少个包依赖 */
  dependentCounts: DuplicateDependentCount[];
  /** 移除建议保留项之外的副本会导致依赖缺失 */
  risky: boolean;
}

export interface DuplicateReport {
  groups: DuplicateGroup[];
  /** 疑似重复：文件大小相同、文件名基本一致，但版本或元数据不完全相同的副本 */
  similarGroups: DuplicateGroup[];
  groupCount: number;
  duplicateCount: number;
  reclaimableBytes: number;
}

export interface HardlinkMergeReport {
  /** 成功合并的副本数量 */
  merged: number;
  /** 合并后释放的逻辑空间（字节） */
  bytes: number;
  /** 未能合并的副本及原因 */
  errors: string[];
}

export interface PackageQuery {
  gameId?: string;
  rootId?: string;
  search?: string;
  primaryType?: string;
  depState?: string;
  status?: string;
  sort?: string;
  direction?: string;
  limit?: number;
  offset?: number;
  dirPrefix?: string;
  tagIds?: number[];
  tagMode?: "any" | "all";
  untagged?: boolean;
  /** 人物属性筛选：has / none / only_male / only_female / mixed / multi / untested */
  personState?: string;
  /** 按分组筛选，仅含该分组的直属包（不含子分组） */
  groupId?: string;
  /** 按文件夹筛选：同时匹配真实路径与已移除重复副本路径 */
  folder?: string;
}

export interface ScanProgress {
  gameId: string;
  rootId: string;
  phase: "walking" | "parsing" | "writing" | "done" | "error" | string;
  total: number;
  scanned: number;
  added: number;
  updated: number;
  skipped: number;
  missing: number;
  corrupt: number;
  currentPath: string;
  done: boolean;
  error: string | null;
}

export interface ScanResult {
  added: number;
  updated: number;
  skipped: number;
  missing: number;
  corrupt: number;
  total: number;
}

export interface LibraryCounts {
  rootId: string;
  dbCount: number;
  diskCount: number;
}

export interface DirectoryEntry {
  name: string;
  path: string;
  count: number;
}

export interface DirectoryListing {
  prefix: string;
  directories: DirectoryEntry[];
  packages: PackageSummary[];
}

export interface DeletePreview {
  selected: PackageSummary[];
  reverseDependencies: PackageSummary[];
  orphanCandidates: PackageSummary[];
  totalBytes: number;
  gameRunning: boolean;
}

/** 移除重复副本时提交的「保留包 / 被移除包」配对。 */
export interface DuplicateKeepPair {
  keptId: number;
  removedId: number;
}

export interface DeleteReport {
  moved: number;
  bytes: number;
  errors: string[];
  trashDir: string;
}

export interface TrashEntry {
  packageId: number;
  rootId: string;
  rootPath: string;
  relPath: string;
  fileName: string;
  author: string;
  packageName: string;
  version: string;
  title: string;
  primaryType: string;
  sizeBytes: number;
  deletedAt: string | null;
  filePresent: boolean;
}

export interface TrashList {
  entries: TrashEntry[];
  totalFiles: number;
  totalBytes: number;
  trashDir: string;
}

export interface TrashEmptyReport {
  filesRemoved: number;
  recordsRemoved: number;
  bytes: number;
  errors: string[];
  trashDir: string;
}

export interface ExportPreview {
  packages: PackageSummary[];
  missingDependencies: DependencyEdge[];
  totalBytes: number;
}

export interface ExportReport {
  copied: number;
  moved: number;
  skipped: number;
  failed: number;
  bytes: number;
  errors: string[];
}

export interface OdLinkInfo {
  packageId: number;
  fileName: string;
  linkPath: string;
  targetPath: string;
  linkKind: "symlink" | "hardlink" | string;
  health: "ok" | "link_missing" | "target_missing" | string;
}

export interface OdStatus {
  gameId: string;
  linksDir: string;
  selectedCount: number;
  appliedCount: number;
  healthyCount: number;
  gameRunning: boolean;
  linksDirExists: boolean;
  symlinkAvailable: boolean;
  hardlinkAvailable: boolean;
  blockedReason: string | null;
  checkedGroupIds: string[];
  links: OdLinkInfo[];
}

export interface OdApplyReport {
  created: number;
  symlinks: number;
  hardlinks: number;
  kept: number;
  removed: number;
  favoritesAdded: number;
  favoritesRemoved: number;
  warnings: string[];
}

/** 按需启动同步进度事件。 */
export interface OdApplyProgress {
  phase: string;
  done: number;
  total: number;
  current: string;
}

export interface OdRestoreReport {
  removed: number;
  alreadyMissing: number;
  favoritesRemoved: number;
  warnings: string[];
}

export interface PackageGroup {
  id: string;
  parentId: string | null;
  name: string;
  depth: number;
  /** 直属包数量（不含子分组）。 */
  directCount: number;
}

/** 给定包集合在某个分组中已有的直属成员数量。 */
export interface GroupMembershipCount {
  groupId: string;
  count: number;
}

/** “加入分组”弹窗一次提交后的变更统计。 */
export interface GroupMembershipApplyReport {
  added: number;
  removed: number;
  createdGroups: number;
}

export interface GroupExportReport {
  groups: number;
  packageLinks: number;
}

export interface GroupImportReport {
  createdGroups: number;
  reusedGroups: number;
  addedPackageLinks: number;
  existingPackageLinks: number;
  missingPackages: string[];
}

export interface OdGroupAddReport {
  total: number;
  missing: string[];
}

export type OdPreviewPackage = PackageSummary & { linked: boolean };

export interface OdSelectionPreview {
  total: number;
  linkedCount: number;
  rootPackages: OdPreviewPackage[];
  dependencyPackages: OdPreviewPackage[];
  missing: string[];
  blockedReason: string | null;
  linksDir: string;
  gameRunning: boolean;
  /** 勾选包中与游戏不在同一盘符的数量（跨盘只能创建符号链接）。 */
  crossVolumePackages: number;
}

// ---------- VaM Hub ----------

export interface HubFile {
  packageId?: string;
  filename?: string;
  fileSize?: string;
  licenseType?: string | null;
  creatorName?: string | null;
  username?: string | null;
  programVersion?: string | null;
  attachmentId?: string | null;
  urlHosted?: string | null;
}

export interface HubResource {
  packageId?: string;
  resourceId: string;
  title: string;
  tagLine?: string | null;
  username?: string | null;
  type?: string | null;
  category?: string | null;
  tags?: string | null;
  imageUrl?: string | null;
  iconUrl?: string | null;
  downloadCount?: string;
  ratingAvg?: string | null;
  reviewCount?: string | null;
  lastUpdate?: string | null;
  versionString?: string | null;
  hubDownloadable?: string | null;
  dependencyCount?: number | null;
  promotionalLink?: string | null;
  externalUrl?: string | null;
  hubFiles: HubFile[];
}

export interface HubMeta {
  sorts: string[];
  types: string[];
}

export interface HubSearchQuery {
  search?: string;
  type?: string;
  username?: string;
  tags?: string;
  sort?: string;
  page?: number;
  perpage?: number;
}

export interface HubSearchResult {
  totalFound: number;
  totalPages: number;
  page: number;
  resources: HubResource[];
}

export interface HubDepInfo {
  packageName: string;
  depRef: string;
  version?: string | null;
  latestVersion?: string | null;
  resourceId?: string | null;
  fileSize?: number | null;
  downloadUrl?: string | null;
  locallyInstalled?: boolean;
}

export interface HubDetail extends HubResource {
  dependencies: HubDepInfo[];
}

export interface HubInstallPlan {
  resourceId: string;
  title: string;
  totalFiles: number;
  skippedExisting: number;
  unresolved: string[];
}

export interface HubInstallProgress {
  resourceId: string;
  title: string;
  totalFiles: number;
  doneFiles: number;
  failedFiles: number;
  currentFile: string;
  bytesDone: number;
  bytesTotal: number;
}

export interface HubFailedFile {
  file: string;
  error: string;
}

export interface HubInstallReport {
  resourceId: string;
  downloaded: number;
  skippedExisting: number;
  unresolved: string[];
  failed: HubFailedFile[];
  bytesDownloaded: number;
  cancelled: boolean;
}

export interface HubProxyTestResult {
  ok: boolean;
  latencyMs: number;
  message: string;
}

// ---------- 标签系统 / 大模型 ----------

/** 标签按「分类 + 名称」组织，例如 人物:美女、身材:纤细。 */
export interface PackageTag {
  id: number;
  category: string;
  name: string;
  color: string;
  /** manual | ai | detector */
  source: string;
}

export interface Tag {
  id: number;
  category: string;
  name: string;
  color: string;
  packageCount: number;
  aiCount: number;
  createdAt: string;
}

export interface TagOverview {
  tags: Tag[];
  totalPackages: number;
  taggedPackages: number;
  untaggedPackages: number;
  aiTaggedPackages: number;
}

/** name 支持「分类:值」简写；也可单独传 category。 */
export interface TagInput {
  category?: string;
  name: string;
  color?: string;
}

export interface AiTagPreview {
  total: number;
  scene: number;
  person: number;
  other: number;
}

export interface AiTagProgress {
  total: number;
  done: number;
  tagged: number;
  failed: number;
  skipped: number;
  tagsAdded: number;
  currentTitle: string;
  /** ai / detect */
  mode: string;
}

export interface AiTagReport {
  total: number;
  tagged: number;
  failed: number;
  skipped: number;
  tagsAdded: number;
  cancelled: boolean;
  errors: string[];
  /** ai / detect */
  mode: string;
}

export interface LlmTestResult {
  ok: boolean;
  message: string;
  model: string;
}

export interface PersonDetectStatus {
  ready: boolean;
  message: string;
  python: string;
  yoloWeights: string;
  mivoloModel: string;
  device: string;
  missing: string[];
}

export interface DataMigrationReport {
  path: string;
  cachePath: string;
  files: number;
  bytes: number;
}

export interface OdGroupSyncReport {
  total: number;
  missing: string[];
  applied: {
    created: number;
    symlinks: number;
    hardlinks: number;
    kept: number;
    removed: number;
    favoritesAdded: number;
    favoritesRemoved: number;
    warnings: string[];
  };
}

export type AiTagScope = "both" | "scene" | "person" | "all";

// ---------- 人物库 ----------

/** 人物来源：外观预设 / 场景内嵌 Person / 旧版存档。 */
export type CharacterSourceType = "vap" | "scene" | "legacy" | string;

export interface CharacterSummary {
  id: number;
  packageId: number;
  displayName: string;
  /** male / female / futa / unknown */
  gender: string;
  baseCharacter: string;
  sourceType: CharacterSourceType;
  atomId: string;
  internalPath: string;
  packageFileName: string;
  packageTitle: string;
  packageAuthor: string;
  packageVersion: string;
  /** 归属包的依赖总数。 */
  dependencyCount: number;
  /** 归属包缺失的依赖数，大于 0 表示依赖不完整。 */
  missingDependencyCount: number;
  /** 是否为固定预设（参与「同步预设」）。 */
  pinnedPreset: boolean;
  /** 已同步到 VaM 的预设文件名（不含 .vap 后缀）。 */
  syncedPreset: string | null;
  /** 所属资源包的首次入库时间（ISO 字符串）。 */
  addedAt: string;
}

export interface CharacterPage {
  total: number;
  page: number;
  pageSize: number;
  items: CharacterSummary[];
}

/** 「同步预设」导出进度。 */
export interface CharacterPresetSyncProgress {
  running: boolean;
  done: number;
  total: number;
  current: string;
}

export interface CharacterItemRef {
  display: string;
  uid: string | null;
  path: string | null;
  enabled: boolean;
}

export interface CharacterRefInfo {
  uid: string;
  assetPath: string;
  /** clothing / hair / meta */
  category: string;
  missing: boolean;
  resolvedPackageId: number | null;
  resolvedPackageFile: string;
}

export interface CharacterDetail {
  summary: CharacterSummary;
  genderSource: string;
  morphCount: number;
  morphNonzero: number;
  clothing: CharacterItemRef[];
  hair: CharacterItemRef[];
  previewInternal: string;
  refs: CharacterRefInfo[];
  packagePath: string;
}

export interface CharacterIndexProgress {
  running: boolean;
  processed: number;
  total: number;
  characters: number;
  failed: number;
  current: string;
}

export interface CharacterIndexReport {
  cancelled: boolean;
  processed: number;
  total: number;
  characters: number;
  failed: number;
  durationMs: number;
}

export interface CharacterExportMissingRef {
  uid: string;
  assetPath: string;
}

export interface CharacterExportPlanItem {
  characterId: number;
  displayName: string;
  sourceType: CharacterSourceType;
  packageId: number;
  packageFileName: string;
  packageAuthor: string;
  packageName: string;
  packageVersion: string;
  suggestedFileName: string;
  refsMissing: CharacterExportMissingRef[];
}

export interface CharacterExportPlan {
  gameRoot: string;
  targetDir: string;
  resourceRoot: string;
  items: CharacterExportPlanItem[];
  warnings: string[];
}

export interface CharacterExportItemReport {
  characterId: number;
  fileName: string;
  path: string;
  error: string | null;
  copiedFiles: number;
  copiedBytes: number;
}

export interface CharacterExportReport {
  exported: number;
  skipped: number;
  failed: number;
  copiedFiles: number;
  copiedBytes: number;
  targetDir: string;
  items: CharacterExportItemReport[];
  missingRefs: CharacterExportMissingRef[];
  warnings: string[];
  durationMs: number;
}

// ---------- 服装库 ----------

/** 服装标签分组：body 局部 / type 种类 / other 其它。 */
export type ClothingTagGroup = "body" | "type" | "other" | string;

/** 包内 `.vam` 标签，与包级标签体系相互独立。 */
export interface ClothingTagInfo {
  key: string;
  /** 包内原始标签名。 */
  name: string;
  /** 展示名：VaM 内置标签使用中文，其它标签回退原始名称。 */
  label: string;
  group: ClothingTagGroup;
}

export interface ClothingTag extends ClothingTagInfo {
  /** 使用该标签的服装条数。 */
  count: number;
}

export interface ClothingTagOverview {
  totalItems: number;
  taggedItems: number;
  pinnedItems: number;
  tags: ClothingTag[];
}

export interface ClothingSummary {
  id: number;
  packageId: number;
  displayName: string;
  /** female / male / unknown */
  gender: string;
  creator: string;
  itemType: string;
  uid: string;
  internalPath: string;
  tagCount: number;
  packageFileName: string;
  packageTitle: string;
  packageAuthor: string;
  packageVersion: string;
  dependencyCount: number;
  missingDependencyCount: number;
  pinned: boolean;
  /** 由固定人物自动带出的固定状态。 */
  autoPinned: boolean;
  /** 已同步到自定义资源的游戏根相对路径。 */
  syncedFile: string | null;
  /** 所属资源包的首次入库时间（ISO 字符串）。 */
  addedAt: string;
  tags: ClothingTagInfo[];
}

export interface ClothingPage {
  total: number;
  page: number;
  pageSize: number;
  items: ClothingSummary[];
}

export interface ClothingDetail {
  summary: ClothingSummary;
  tags: ClothingTagInfo[];
  previewInternal: string;
  packagePath: string;
}

export interface ClothingIndexProgress {
  running: boolean;
  processed: number;
  total: number;
  items: number;
  failed: number;
  current: string;
}

export interface ClothingIndexReport {
  cancelled: boolean;
  processed: number;
  total: number;
  items: number;
  failed: number;
  durationMs: number;
}

export interface ClothingSyncReport {
  exported: number;
  failed: number;
  skipped: number;
  copiedFiles: number;
  copiedBytes: number;
  missingRefs: number;
  warnings: string[];
  durationMs: number;
}

export interface JointIndexProgress {
  running: boolean;
  processed: number;
  total: number;
  characters: number;
  clothing: number;
  failed: number;
  current: string;
}

export interface JointIndexReport {
  cancelled: boolean;
  processed: number;
  total: number;
  characters: number;
  clothing: number;
  failed: number;
  durationMs: number;
}

export interface ClothingCleanupReport {
  removed: number;
  failed: number;
  warnings: string[];
}
