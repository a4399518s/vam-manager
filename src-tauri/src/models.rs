use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameInstall {
    pub id: String,
    pub name: String,
    pub exe_path: String,
    pub root_dir: String,
    pub launch_mode: String,
    pub created_at: String,
    pub updated_at: String,
    pub package_count: i64,
    pub library_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryRoot {
    pub id: String,
    pub game_id: String,
    pub path: String,
    pub kind: String,
    pub enabled: bool,
    pub package_count: i64,
}

/// 人物检测结果（YOLO + MiVOLO v2），独立于标签系统存储。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonStats {
    pub person_count: i64,
    pub male_count: i64,
    pub female_count: i64,
    pub unknown_count: i64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageSummary {
    pub id: i64,
    pub root_id: String,
    pub library_name: String,
    pub library_path: String,
    pub rel_path: String,
    pub file_name: String,
    pub author: String,
    pub package_name: String,
    pub version: String,
    pub title: String,
    pub size_bytes: i64,
    pub mtime: i64,
    pub status: String,
    pub meta_status: String,
    pub primary_type: String,
    pub content_types: Vec<String>,
    pub dependency_count: i64,
    pub missing_dependency_count: i64,
    pub thumb_cache_path: Option<String>,
    /// 首次入库时间（资源库「入库时间」排序与卡片展示）。
    pub first_seen_at: String,
    /// 该包挂载的标签（列表查询与详情会填充，其他场景可能为空）。
    pub tags: Vec<PackageTag>,
    /// 人物检测属性；未检测过的包为 None。
    pub person: Option<PersonStats>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageDetail {
    #[serde(flatten)]
    pub summary: PackageSummary,
    /// 真实文件绝对路径。
    pub file_path: String,
    /// 已被移除的重复副本相对路径（按移除时间从新到旧）。
    pub removed_paths: Vec<String>,
    pub description: String,
    pub license: String,
    pub promotional_link: String,
    pub meta_json: String,
    pub dependencies: Vec<DependencyEdge>,
    pub reverse_dependencies: Vec<ReverseDependency>,
    pub contents: Vec<ContentItem>,
    pub content_summary: BTreeMap<String, i64>,
    pub tags: Vec<PackageTag>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyEdge {
    pub id: i64,
    pub raw_ref: String,
    pub dep_author: String,
    pub dep_package: String,
    pub dep_version: String,
    pub missing: bool,
    pub resolved_package_id: Option<i64>,
    pub resolved_file_name: Option<String>,
    pub resolved_title: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReverseDependency {
    pub package_id: i64,
    pub file_name: String,
    pub author: String,
    pub package_name: String,
    pub version: String,
    pub title: String,
    pub raw_ref: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentItem {
    pub id: i64,
    pub internal_path: String,
    pub item_type: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackagePage {
    pub items: Vec<PackageSummary>,
    pub total: i64,
}

/// 同一作者 + 包名 + 版本下的重复副本。packages 已按推荐保留优先级排序，第一项为建议保留项。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroup {
    pub key: String,
    pub author: String,
    pub package_name: String,
    pub version: String,
    pub packages: Vec<PackageSummary>,
    /// 每个副本当前被多少个包依赖（按 resolved_package_id 统计）。
    pub dependent_counts: Vec<DuplicateDependentCount>,
    /// 移除建议保留项之外的副本后，是否会导致依赖缺失。
    pub risky: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateDependentCount {
    pub package_id: i64,
    pub dependent_count: i64,
}

/// 移除重复副本时提交的「保留包 / 被移除包」配对。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateKeepPair {
    pub kept_id: i64,
    pub removed_id: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateReport {
    pub groups: Vec<DuplicateGroup>,
    /// 疑似重复：文件大小相同、文件名基本一致，但版本或元数据不完全相同的副本。
    pub similar_groups: Vec<DuplicateGroup>,
    pub group_count: i64,
    pub duplicate_count: i64,
    pub reclaimable_bytes: i64,
}

/// 同一组重复包执行硬链接合并后的结果。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardlinkMergeReport {
    /// 成功合并的副本数量。
    pub merged: usize,
    /// 合并后释放的逻辑空间（字节）。
    pub bytes: i64,
    /// 未能合并的副本及原因。
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PackageQuery {
    pub game_id: Option<String>,
    pub root_id: Option<String>,
    pub search: Option<String>,
    pub primary_type: Option<String>,
    pub dep_state: Option<String>,
    pub status: Option<String>,
    pub sort: Option<String>,
    pub direction: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub dir_prefix: Option<String>,
    /// 按标签 id 过滤；tag_mode = any（默认）/ all。
    pub tag_ids: Option<Vec<i64>>,
    pub tag_mode: Option<String>,
    /// 只看没有任何标签的包。
    pub untagged: Option<bool>,
    /// 按人物检测属性过滤：has / none / only_male / only_female / mixed / multi / untested。
    pub person_state: Option<String>,
    /// 按分组 id 过滤；只包含该分组的直属包，不含子分组。
    pub group_id: Option<String>,
    /// 按文件夹过滤：同时匹配真实文件所在文件夹与被移除重复副本所在文件夹。
    pub folder: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub game_id: String,
    pub root_id: String,
    pub phase: String,
    pub total: i64,
    pub scanned: i64,
    pub added: i64,
    pub updated: i64,
    pub skipped: i64,
    pub missing: i64,
    pub corrupt: i64,
    pub current_path: String,
    pub done: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub added: i64,
    pub updated: i64,
    pub skipped: i64,
    pub missing: i64,
    pub corrupt: i64,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanRunInfo {
    pub id: i64,
    pub game_id: String,
    pub root_id: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub status: String,
    pub total: i64,
    pub added: i64,
    pub updated: i64,
    pub skipped: i64,
    pub missing: i64,
    pub corrupt: i64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryCounts {
    pub root_id: String,
    pub db_count: i64,
    pub disk_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryEntry {
    pub name: String,
    pub path: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryListing {
    pub prefix: String,
    pub directories: Vec<DirectoryEntry>,
    pub packages: Vec<PackageSummary>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub packages: i64,
    pub missing: i64,
    pub libraries: i64,
    pub disk_bytes: i64,
    /// 当前游戏已建立索引的人物数量。
    pub characters: i64,
    /// 当前游戏已建立索引的服装数量。
    pub clothing: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub version: String,
    pub games: Vec<GameInstall>,
    pub current_game_id: Option<String>,
    pub libraries: Vec<LibraryRoot>,
    pub totals: Totals,
    pub last_scan: Option<ScanRunInfo>,
    pub config_file: String,
    pub data_dir: String,
    pub cache_dir: String,
    pub trash_dir: String,
    pub logs_dir: String,
    pub game_running: bool,
    /// 当前进程是否以管理员（提升）权限运行。
    pub is_admin: bool,
    pub settings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletePreview {
    pub selected: Vec<PackageSummary>,
    pub reverse_dependencies: Vec<PackageSummary>,
    pub orphan_candidates: Vec<PackageSummary>,
    pub total_bytes: i64,
    pub game_running: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteReport {
    pub moved: i64,
    pub bytes: i64,
    pub errors: Vec<String>,
    pub trash_dir: String,
}

/// 垃圾箱中的一条记录（对应 packages 表里 status = 'missing' 且文件已移入 trash 的项）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashEntry {
    pub package_id: i64,
    pub root_id: String,
    pub root_path: String,
    pub rel_path: String,
    pub file_name: String,
    pub author: String,
    pub package_name: String,
    pub version: String,
    pub title: String,
    pub primary_type: String,
    pub size_bytes: i64,
    pub deleted_at: Option<String>,
    /// 文件是否仍在 trash 目录中（用户可能手动清理过）
    pub file_present: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashList {
    pub entries: Vec<TrashEntry>,
    pub total_files: i64,
    pub total_bytes: i64,
    pub trash_dir: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashEmptyReport {
    /// 从磁盘 trash 目录删除的文件数
    pub files_removed: i64,
    /// 从数据库移除的包记录数
    pub records_removed: i64,
    /// 释放的字节数
    pub bytes: i64,
    pub errors: Vec<String>,
    pub trash_dir: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPreview {
    pub packages: Vec<PackageSummary>,
    pub missing_dependencies: Vec<DependencyEdge>,
    pub total_bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub copied: i64,
    pub moved: i64,
    pub skipped: i64,
    pub failed: i64,
    pub bytes: i64,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OdLinkInfo {
    pub package_id: i64,
    pub file_name: String,
    pub link_path: String,
    pub target_path: String,
    pub link_kind: String,
    pub health: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OdStatus {
    pub game_id: String,
    pub links_dir: String,
    pub selected_count: i64,
    pub applied_count: i64,
    pub healthy_count: i64,
    pub game_running: bool,
    pub links_dir_exists: bool,
    pub symlink_available: bool,
    pub hardlink_available: bool,
    pub blocked_reason: Option<String>,
    pub checked_group_ids: Vec<String>,
    pub links: Vec<OdLinkInfo>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OdApplyReport {
    pub created: i64,
    pub symlinks: i64,
    pub hardlinks: i64,
    pub kept: i64,
    pub removed: i64,
    pub favorites_added: i64,
    pub favorites_removed: i64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OdRestoreReport {
    pub removed: i64,
    pub already_missing: i64,
    pub favorites_removed: i64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageGroup {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    /// 树的层级，根分组为 0。
    pub depth: i64,
    /// 直属包数量（不含子分组）。
    pub direct_count: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OdGroupAddReport {
    /// 加入后按需启动选择里的包总数。
    pub total: i64,
    /// 组内包缺失的依赖引用。
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OdGroupSyncReport {
    pub total: i64,
    pub missing: Vec<String>,
    pub applied: OdApplyReport,
}

/// 按分组预览时，包本身的信息加上当前是否已建立按需链接。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OdPreviewPackage {
    #[serde(flatten)]
    pub summary: PackageSummary,
    pub linked: bool,
}

/// 在真正应用链接前，预览勾选分组带来的选择包与依赖关联包。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OdSelectionPreview {
    pub total: i64,
    pub linked_count: i64,
    pub root_packages: Vec<OdPreviewPackage>,
    pub dependency_packages: Vec<OdPreviewPackage>,
    pub missing: Vec<String>,
    pub blocked_reason: Option<String>,
    pub links_dir: String,
    pub game_running: bool,
    /// 勾选包中与游戏不在同一盘符的数量（跨盘只能创建符号链接）。
    pub cross_volume_packages: i64,
}

// ---------------------------------------------------------------------------
// 标签系统 / 大模型自动打标签
// ---------------------------------------------------------------------------

/// 挂在资源包上的标签。category + name 组成「分类:值」，例如 人物:美女、身材:纤细。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageTag {
    pub id: i64,
    pub category: String,
    pub name: String,
    pub color: String,
    /// manual / ai
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub id: i64,
    pub category: String,
    pub name: String,
    pub color: String,
    pub package_count: i64,
    pub ai_count: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagOverview {
    pub tags: Vec<Tag>,
    pub total_packages: i64,
    pub tagged_packages: i64,
    pub untagged_packages: i64,
    pub ai_tagged_packages: i64,
}

/// 前端传来的标签输入；name 支持「分类:值」简写。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TagInput {
    pub category: Option<String>,
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTagPreview {
    pub total: i64,
    pub scene: i64,
    pub person: i64,
    pub other: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTagProgress {
    pub total: i64,
    pub done: i64,
    pub tagged: i64,
    pub failed: i64,
    pub skipped: i64,
    pub tags_added: i64,
    pub current_title: String,
    /// ai / detect，供全局进度条区分打标签与人物检测。
    pub mode: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTagReport {
    pub total: i64,
    pub tagged: i64,
    pub failed: i64,
    pub skipped: i64,
    pub tags_added: i64,
    pub cancelled: bool,
    pub errors: Vec<String>,
    /// ai / detect，供完成提示区分打标签与人物检测。
    pub mode: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmTestResult {
    pub ok: bool,
    pub message: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonDetectStatus {
    pub ready: bool,
    pub message: String,
    pub python: String,
    pub yolo_weights: String,
    pub mivolo_model: String,
    pub device: String,
    pub missing: Vec<String>,
}

/// AI 打标签任务里一个包的上下文快照（避免跨 await 持有数据库锁）。
#[derive(Debug, Clone, Default)]
pub struct AiTagCandidate {
    pub id: i64,
    pub title: String,
    pub author: String,
    pub package_name: String,
    pub version: String,
    pub description: String,
    pub primary_type: String,
    pub content_types: String,
    pub content_summary: String,
    pub file_name: String,
    pub contents: Vec<(String, String)>,
    pub existing_tags: Vec<String>,
    pub thumb_path: String,
    pub thumb_source_kind: String,
    pub thumb_source_path: String,
    pub package_path: String,
}
