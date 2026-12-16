use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::State;
use uuid::Uuid;

use crate::db;
use crate::models::{PackageGroup, PackageSummary};
use crate::state::AppState;

const GROUP_BACKUP_FORMAT: &str = "vam-manager-groups";
const GROUP_BACKUP_VERSION: u32 = 1;

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupBackup {
    format: String,
    version: u32,
    exported_at: String,
    game_name: String,
    groups: Vec<GroupBackupItem>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupBackupItem {
    id: String,
    #[serde(default)]
    parent_id: Option<String>,
    name: String,
    #[serde(default)]
    packages: Vec<GroupPackageBackup>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupPackageBackup {
    file_name: String,
    author: String,
    package_name: String,
    version: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    size_bytes: i64,
    #[serde(default)]
    rel_path: String,
}

impl GroupPackageBackup {
    fn display_name(&self) -> String {
        if !self.file_name.trim().is_empty() {
            return self.file_name.clone();
        }
        format!("{}.{}.{}", self.author, self.package_name, self.version)
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupExportReport {
    pub groups: usize,
    pub package_links: usize,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupImportReport {
    pub created_groups: usize,
    pub reused_groups: usize,
    pub added_package_links: usize,
    pub existing_package_links: usize,
    pub missing_packages: Vec<String>,
}

fn validate_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("分组名称不能为空".to_string());
    }
    if trimmed.chars().count() > 60 {
        return Err("分组名称过长（最多 60 个字符）".to_string());
    }
    Ok(trimmed.to_string())
}

#[tauri::command(async)]
pub fn group_list(
    state: State<'_, AppState>,
    game_id: String,
) -> Result<Vec<PackageGroup>, String> {
    let conn = state.db.lock();
    let rows = db::list_group_rows(&conn, &game_id).map_err(err)?;
    let ids: HashSet<String> = rows.iter().map(|row| row.0.clone()).collect();

    let mut children: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, (_, parent, _, _)) in rows.iter().enumerate() {
        let key = parent
            .clone()
            .filter(|value| ids.contains(value))
            .unwrap_or_default();
        children.entry(key).or_default().push(index);
    }

    fn walk(
        key: &str,
        depth: i64,
        rows: &[(String, Option<String>, String, i64)],
        children: &HashMap<String, Vec<usize>>,
        out: &mut Vec<PackageGroup>,
    ) {
        let Some(list) = children.get(key) else {
            return;
        };
        for index in list {
            let (id, parent_id, name, direct_count) = &rows[*index];
            out.push(PackageGroup {
                id: id.clone(),
                parent_id: parent_id.clone(),
                name: name.clone(),
                depth,
                direct_count: *direct_count,
            });
            walk(id, depth + 1, rows, children, out);
        }
    }

    let mut out = Vec::new();
    walk("", 0, &rows, &children, &mut out);
    Ok(out)
}

#[tauri::command(async)]
pub fn group_create(
    state: State<'_, AppState>,
    game_id: String,
    name: String,
    parent_id: Option<String>,
) -> Result<String, String> {
    let name = validate_name(&name)?;
    let conn = state.db.lock();
    if db::get_game(&conn, &game_id).map_err(err)?.is_none() {
        return Err("游戏本体不存在".to_string());
    }
    let parent_id = parent_id.filter(|value| !value.is_empty());
    if let Some(parent) = parent_id.as_deref() {
        if !db::group_belongs_to_game(&conn, parent, &game_id).map_err(err)? {
            return Err("上级分组不存在".to_string());
        }
    }
    let id = Uuid::new_v4().to_string();
    db::create_group(&conn, &id, &game_id, parent_id.as_deref(), &name).map_err(err)?;
    Ok(id)
}

#[tauri::command(async)]
pub fn group_rename(
    state: State<'_, AppState>,
    group_id: String,
    name: String,
) -> Result<(), String> {
    let name = validate_name(&name)?;
    let conn = state.db.lock();
    if db::group_game_id(&conn, &group_id).map_err(err)?.is_none() {
        return Err("分组不存在".to_string());
    }
    db::rename_group(&conn, &group_id, &name).map_err(err)
}

#[tauri::command(async)]
pub fn group_delete(state: State<'_, AppState>, group_id: String) -> Result<(), String> {
    let conn = state.db.lock();
    db::delete_group(&conn, &group_id).map_err(err)
}

#[tauri::command(async)]
pub fn group_add_packages(
    state: State<'_, AppState>,
    group_id: String,
    package_ids: Vec<i64>,
) -> Result<i64, String> {
    let conn = state.db.lock();
    let game_id = db::group_game_id(&conn, &group_id)
        .map_err(err)?
        .ok_or_else(|| "分组不存在".to_string())?;
    db::add_group_packages(&conn, &group_id, &game_id, &package_ids).map_err(err)
}

#[tauri::command(async)]
pub fn group_remove_package(
    state: State<'_, AppState>,
    group_id: String,
    package_id: i64,
) -> Result<(), String> {
    let conn = state.db.lock();
    db::remove_group_package(&conn, &group_id, package_id).map_err(err)
}

#[tauri::command(async)]
pub fn group_remove_packages(
    state: State<'_, AppState>,
    group_id: String,
    package_ids: Vec<i64>,
) -> Result<i64, String> {
    let conn = state.db.lock();
    if db::group_game_id(&conn, &group_id).map_err(err)?.is_none() {
        return Err("分组不存在".to_string());
    }
    db::remove_group_packages(&conn, &group_id, &package_ids).map_err(err)
}

#[tauri::command(async)]
pub fn group_clear(state: State<'_, AppState>, group_id: String) -> Result<i64, String> {
    let conn = state.db.lock();
    if db::group_game_id(&conn, &group_id).map_err(err)?.is_none() {
        return Err("分组不存在".to_string());
    }
    db::clear_group(&conn, &group_id).map_err(err)
}

/// 拖拽移动分组：换父分组或调整同级顺序，其子分组一起移动。
#[tauri::command(async)]
pub fn group_move(
    state: State<'_, AppState>,
    group_id: String,
    parent_id: Option<String>,
    before_id: Option<String>,
) -> Result<(), String> {
    let conn = state.db.lock();
    let parent_id = parent_id.filter(|value| !value.is_empty());
    let before_id = before_id.filter(|value| !value.is_empty());
    db::move_group(&conn, &group_id, parent_id.as_deref(), before_id.as_deref()).map_err(err)
}

#[tauri::command(async)]
pub fn package_groups(state: State<'_, AppState>, package_id: i64) -> Result<Vec<String>, String> {
    let conn = state.db.lock();
    db::package_group_ids(&conn, package_id).map_err(err)
}

#[tauri::command(async)]
pub fn group_packages(
    state: State<'_, AppState>,
    group_id: String,
) -> Result<Vec<PackageSummary>, String> {
    let conn = state.db.lock();
    let game_id = db::group_game_id(&conn, &group_id)
        .map_err(err)?
        .ok_or_else(|| "分组不存在".to_string())?;
    let ids = db::group_package_ids(&conn, &game_id, &group_id).map_err(err)?;
    db::get_summaries_by_ids(&conn, &ids).map_err(err)
}

/// 只返回分组的直属成员包 id（不含子分组），供快捷分组加载勾选状态。
#[tauri::command(async)]
pub fn group_package_ids(
    state: State<'_, AppState>,
    group_id: String,
) -> Result<Vec<i64>, String> {
    let conn = state.db.lock();
    let game_id = db::group_game_id(&conn, &group_id)
        .map_err(err)?
        .ok_or_else(|| "分组不存在".to_string())?;
    db::group_package_ids(&conn, &game_id, &group_id).map_err(err)
}

/// 批量更新分组成员：一次 IPC 提交一批加入/移出，单事务完成。
#[tauri::command(async)]
pub fn group_set_packages(
    state: State<'_, AppState>,
    group_id: String,
    add_ids: Vec<i64>,
    remove_ids: Vec<i64>,
) -> Result<i64, String> {
    let conn = state.db.lock();
    let game_id = db::group_game_id(&conn, &group_id)
        .map_err(err)?
        .ok_or_else(|| "分组不存在".to_string())?;
    db::set_group_packages(&conn, &group_id, &game_id, &add_ids, &remove_ids).map_err(err)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupMembershipCount {
    pub group_id: String,
    pub count: i64,
}

/// 统计给定包集合在每个分组中已有的直属成员数量，供“加入分组”弹窗显示勾选/半选状态。
#[tauri::command(async)]
pub fn group_membership_counts(
    state: State<'_, AppState>,
    game_id: String,
    package_ids: Vec<i64>,
) -> Result<Vec<GroupMembershipCount>, String> {
    let conn = state.db.lock();
    let rows = db::group_membership_counts(&conn, &game_id, &package_ids).map_err(err)?;
    Ok(rows
        .into_iter()
        .map(|(group_id, count)| GroupMembershipCount { group_id, count })
        .collect())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupMembershipApplyReport {
    pub added: i64,
    pub removed: i64,
    pub created_groups: i64,
}

fn dedupe_strings(values: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_lowercase()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn apply_group_membership(
    conn: &Connection,
    game_id: &str,
    package_ids: &[i64],
    add_group_ids: &[String],
    remove_group_ids: &[String],
    new_group_names: &[String],
) -> Result<GroupMembershipApplyReport, String> {
    if db::get_game(conn, game_id).map_err(err)?.is_none() {
        return Err("游戏本体不存在".to_string());
    }
    let unique_packages: Vec<i64> = package_ids
        .iter()
        .copied()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if unique_packages.is_empty() {
        return Err("没有要处理的资源包".to_string());
    }
    let remove_ids = dedupe_strings(remove_group_ids);
    let remove_set: HashSet<String> = remove_ids.iter().cloned().collect();
    let add_ids: Vec<String> = dedupe_strings(add_group_ids)
        .into_iter()
        .filter(|id| !remove_set.contains(id))
        .collect();
    for group_id in add_ids.iter().chain(remove_ids.iter()) {
        if !db::group_belongs_to_game(conn, group_id, game_id).map_err(err)? {
            return Err("分组不存在".to_string());
        }
    }
    let mut names: Vec<String> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    for raw in new_group_names {
        let name = validate_name(raw)?;
        if seen_names.insert(name.to_lowercase()) {
            names.push(name);
        }
    }
    if add_ids.is_empty() && remove_ids.is_empty() && names.is_empty() {
        return Ok(GroupMembershipApplyReport {
            added: 0,
            removed: 0,
            created_groups: 0,
        });
    }
    let tx = conn.unchecked_transaction().map_err(err)?;
    let mut added = 0i64;
    let mut removed = 0i64;
    let mut created_groups = 0i64;
    for name in &names {
        let id = Uuid::new_v4().to_string();
        db::create_group(&tx, &id, game_id, None, name).map_err(err)?;
        created_groups += 1;
        added += db::add_group_packages(&tx, &id, game_id, &unique_packages).map_err(err)?;
    }
    for group_id in &add_ids {
        added += db::add_group_packages(&tx, group_id, game_id, &unique_packages).map_err(err)?;
    }
    for group_id in &remove_ids {
        removed += db::remove_group_packages(&tx, group_id, &unique_packages).map_err(err)?;
    }
    tx.commit().map_err(err)?;
    Ok(GroupMembershipApplyReport {
        added,
        removed,
        created_groups,
    })
}

/// “加入分组”弹窗的批量提交：单事务内新建分组、勾选加入、取消勾选移出。
#[tauri::command(async)]
pub fn group_apply_membership(
    state: State<'_, AppState>,
    game_id: String,
    package_ids: Vec<i64>,
    add_group_ids: Vec<String>,
    remove_group_ids: Vec<String>,
    new_group_names: Vec<String>,
) -> Result<GroupMembershipApplyReport, String> {
    let conn = state.db.lock();
    apply_group_membership(
        &conn,
        &game_id,
        &package_ids,
        &add_group_ids,
        &remove_group_ids,
        &new_group_names,
    )
}

fn build_group_backup(conn: &Connection, game_id: &str) -> Result<GroupBackup, String> {
    let game = db::get_game(conn, game_id)
        .map_err(err)?
        .ok_or_else(|| "游戏本体不存在".to_string())?;
    let rows = db::list_group_rows(conn, game_id).map_err(err)?;
    let mut groups: Vec<GroupBackupItem> = rows
        .into_iter()
        .map(|(id, parent_id, name, _)| GroupBackupItem {
            id,
            parent_id,
            name,
            packages: Vec::new(),
        })
        .collect();
    let indices: HashMap<String, usize> = groups
        .iter()
        .enumerate()
        .map(|(index, group)| (group.id.clone(), index))
        .collect();
    let mut stmt = conn
        .prepare(
            "SELECT i.group_id, p.file_name, p.author, p.package_name, p.version,
                    p.title, p.size_bytes, p.rel_path
             FROM package_group_items i
             JOIN package_groups g ON g.id = i.group_id
             JOIN packages p ON p.id = i.package_id
             WHERE g.game_id = ?1
             ORDER BY lower(p.file_name), p.id",
        )
        .map_err(err)?;
    let rows = stmt
        .query_map(params![game_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                GroupPackageBackup {
                    file_name: row.get(1)?,
                    author: row.get(2)?,
                    package_name: row.get(3)?,
                    version: row.get(4)?,
                    title: row.get(5)?,
                    size_bytes: row.get(6)?,
                    rel_path: row.get(7)?,
                },
            ))
        })
        .map_err(err)?;
    for row in rows {
        let (group_id, package) = row.map_err(err)?;
        if let Some(index) = indices.get(&group_id) {
            groups[*index].packages.push(package);
        }
    }
    Ok(GroupBackup {
        format: GROUP_BACKUP_FORMAT.to_string(),
        version: GROUP_BACKUP_VERSION,
        exported_at: db::now(),
        game_name: game.name,
        groups,
    })
}

fn import_order(groups: &[GroupBackupItem]) -> Result<Vec<usize>, String> {
    let mut indices = HashMap::new();
    for (index, group) in groups.iter().enumerate() {
        if group.id.trim().is_empty() {
            return Err(format!("第 {} 个分组缺少 ID", index + 1));
        }
        validate_name(&group.name).map_err(|error| format!("第 {} 个分组：{error}", index + 1))?;
        if indices.insert(group.id.clone(), index).is_some() {
            return Err(format!("分组 ID 重复：{}", group.id));
        }
    }

    let mut children = vec![Vec::new(); groups.len()];
    let mut queue = VecDeque::new();
    for (index, group) in groups.iter().enumerate() {
        if let Some(parent_id) = group.parent_id.as_deref().filter(|id| !id.is_empty()) {
            let parent = indices
                .get(parent_id)
                .copied()
                .ok_or_else(|| format!("分组 {} 的上级分组不存在", group.name))?;
            children[parent].push(index);
        } else {
            queue.push_back(index);
        }
    }

    let mut order = Vec::with_capacity(groups.len());
    while let Some(index) = queue.pop_front() {
        order.push(index);
        for child in &children[index] {
            queue.push_back(*child);
        }
    }
    if order.len() != groups.len() {
        return Err("分组层级存在循环，无法导入".to_string());
    }
    Ok(order)
}

fn existing_group_at_path(
    conn: &Connection,
    game_id: &str,
    parent_id: Option<&str>,
    name: &str,
) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT id FROM package_groups
         WHERE game_id = ?1 AND parent_id IS ?2 AND name = ?3 COLLATE NOCASE
         ORDER BY created_at, id LIMIT 1",
        params![game_id, parent_id, name.trim()],
        |row| row.get(0),
    )
    .optional()
    .map_err(err)
}

fn find_import_package(
    conn: &Connection,
    game_id: &str,
    package: &GroupPackageBackup,
    used: &HashSet<i64>,
) -> Result<Option<i64>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT p.id
             FROM packages p JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?1
               AND lower(p.author) = lower(?2)
               AND lower(p.package_name) = lower(?3)
               AND lower(p.version) = lower(?4)
               AND p.status NOT IN ('trashed', 'aliased')
             ORDER BY CASE WHEN lower(p.file_name) = lower(?5) THEN 0 ELSE 1 END, p.id",
        )
        .map_err(err)?;
    let rows = stmt
        .query_map(
            params![
                game_id,
                package.author,
                package.package_name,
                package.version,
                package.file_name
            ],
            |row| row.get::<_, i64>(0),
        )
        .map_err(err)?;
    for row in rows {
        let id = row.map_err(err)?;
        if !used.contains(&id) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

fn import_group_backup(
    conn: &mut Connection,
    game_id: &str,
    backup: &GroupBackup,
) -> Result<GroupImportReport, String> {
    if backup.format != GROUP_BACKUP_FORMAT {
        return Err("所选文件不是 VaM Manager 分组备份".to_string());
    }
    if backup.version != GROUP_BACKUP_VERSION {
        return Err(format!(
            "不支持的分组备份版本 {}，当前支持版本 {}",
            backup.version, GROUP_BACKUP_VERSION
        ));
    }
    let order = import_order(&backup.groups)?;
    let tx = conn.transaction().map_err(err)?;
    if db::get_game(&tx, game_id).map_err(err)?.is_none() {
        return Err("游戏本体不存在".to_string());
    }

    let mut report = GroupImportReport::default();
    let mut group_ids = HashMap::new();
    let mut missing = BTreeSet::new();
    for index in order {
        let group = &backup.groups[index];
        let parent_id = group
            .parent_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .map(|id| {
                group_ids
                    .get(id)
                    .cloned()
                    .ok_or_else(|| format!("分组 {} 的上级分组导入失败", group.name))
            })
            .transpose()?;
        let existing_game = db::group_game_id(&tx, &group.id).map_err(err)?;
        let mut created = false;
        let target_id = if existing_game.as_deref() == Some(game_id) {
            group.id.clone()
        } else if let Some(existing) =
            existing_group_at_path(&tx, game_id, parent_id.as_deref(), &group.name)?
        {
            existing
        } else {
            let id = if existing_game.is_none() {
                group.id.clone()
            } else {
                Uuid::new_v4().to_string()
            };
            db::create_group(&tx, &id, game_id, parent_id.as_deref(), group.name.trim())
                .map_err(err)?;
            created = true;
            id
        };
        if created {
            report.created_groups += 1;
        } else {
            report.reused_groups += 1;
        }
        group_ids.insert(group.id.clone(), target_id.clone());

        let mut package_ids = Vec::new();
        let mut used = HashSet::new();
        for package in &group.packages {
            if let Some(package_id) = find_import_package(&tx, game_id, package, &used)? {
                used.insert(package_id);
                package_ids.push(package_id);
            } else {
                missing.insert(package.display_name());
            }
        }
        let matched = package_ids.len();
        let added =
            db::add_group_packages(&tx, &target_id, game_id, &package_ids).map_err(err)? as usize;
        report.added_package_links += added;
        report.existing_package_links += matched - added;
    }
    report.missing_packages = missing.into_iter().collect();
    tx.commit().map_err(err)?;
    Ok(report)
}

/// 导出当前游戏的完整分组树和直属包信息，不包含或复制 .var 文件。
#[tauri::command(async)]
pub fn group_export(
    state: State<'_, AppState>,
    game_id: String,
    target_path: String,
) -> Result<GroupExportReport, String> {
    if target_path.trim().is_empty() {
        return Err("请选择导出位置".to_string());
    }
    let backup = {
        let conn = state.db.lock();
        build_group_backup(&conn, &game_id)?
    };
    let report = GroupExportReport {
        groups: backup.groups.len(),
        package_links: backup.groups.iter().map(|group| group.packages.len()).sum(),
    };
    let data = serde_json::to_vec_pretty(&backup)
        .map_err(|error| format!("序列化分组备份失败: {error}"))?;
    let target = PathBuf::from(target_path);
    if let Some(parent) = target.parent().filter(|path| !path.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建导出目录失败: {error}"))?;
    }
    std::fs::write(&target, data).map_err(|error| format!("写入分组备份失败: {error}"))?;
    Ok(report)
}

/// 合并导入分组及包关联；已有分组和关联不删除，缺失包只报告不创建占位记录。
#[tauri::command(async)]
pub fn group_import(
    state: State<'_, AppState>,
    game_id: String,
    source_path: String,
) -> Result<GroupImportReport, String> {
    if source_path.trim().is_empty() {
        return Err("请选择分组备份文件".to_string());
    }
    let text = std::fs::read_to_string(&source_path)
        .map_err(|error| format!("读取分组备份失败: {error}"))?;
    let backup: GroupBackup = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|error| format!("分组备份格式无效: {error}"))?;
    let mut conn = state.db.lock();
    import_group_backup(&mut conn, &game_id, &backup)
}

#[cfg(test)]
mod transfer_tests {
    use super::*;
    use std::path::PathBuf;

    struct TestDb {
        root: PathBuf,
        conn: Option<Connection>,
    }

    impl TestDb {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("vam-group-transfer-{}", Uuid::new_v4()));
            let conn = db::open(&root.join("data.db")).expect("open test db");
            Self {
                root,
                conn: Some(conn),
            }
        }

        fn conn(&self) -> &Connection {
            self.conn.as_ref().expect("test connection")
        }

        fn conn_mut(&mut self) -> &mut Connection {
            self.conn.as_mut().expect("test connection")
        }

        fn add_game(&self, game_id: &str) {
            self.conn()
                .execute(
                    "INSERT INTO game_installs
                     (id, name, exe_path, root_dir, launch_entry, created_at, updated_at)
                     VALUES (?1, ?1, 'VaM.exe', 'E:/Game', 'VaM.exe', 'now', 'now')",
                    params![game_id],
                )
                .unwrap();
            self.conn()
                .execute(
                    "INSERT INTO library_roots(id, game_id, path, kind, enabled, created_at)
                     VALUES (?1, ?2, 'E:/Library', 'external', 1, 'now')",
                    params![format!("root-{game_id}"), game_id],
                )
                .unwrap();
        }

        fn add_package(
            &self,
            game_id: &str,
            file_name: &str,
            author: &str,
            package_name: &str,
            version: &str,
        ) -> i64 {
            let root_id = format!("root-{game_id}");
            self.conn()
                .execute(
                    "INSERT INTO packages
                     (package_key, root_id, rel_path, file_name, author, package_name, version,
                      title, size_bytes, first_seen_at, scanned_at)
                     VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, ?7, 123, 'now', 'now')",
                    params![
                        format!("{root_id}::{file_name}"),
                        root_id,
                        file_name,
                        author,
                        package_name,
                        version,
                        format!("Title {file_name}")
                    ],
                )
                .unwrap();
            self.conn().last_insert_rowid()
        }
    }

    impl Drop for TestDb {
        fn drop(&mut self) {
            self.conn.take();
            std::fs::remove_dir_all(&self.root).ok();
        }
    }

    #[test]
    fn export_contains_hierarchy_and_package_details() {
        let db = TestDb::new();
        db.add_game("source");
        let package_id = db.add_package("source", "Author.Pack.1.var", "Author", "Pack", "1");
        db::create_group(db.conn(), "parent", "source", None, "父分组").unwrap();
        db::create_group(db.conn(), "child", "source", Some("parent"), "子分组").unwrap();
        db::add_group_packages(db.conn(), "child", "source", &[package_id]).unwrap();

        let backup = build_group_backup(db.conn(), "source").unwrap();
        assert_eq!(backup.format, GROUP_BACKUP_FORMAT);
        assert_eq!(backup.version, GROUP_BACKUP_VERSION);
        assert_eq!(backup.game_name, "source");
        assert_eq!(backup.groups.len(), 2);
        let child = backup
            .groups
            .iter()
            .find(|group| group.id == "child")
            .unwrap();
        assert_eq!(child.parent_id.as_deref(), Some("parent"));
        assert_eq!(child.packages.len(), 1);
        let package = &child.packages[0];
        assert_eq!(package.file_name, "Author.Pack.1.var");
        assert_eq!(package.author, "Author");
        assert_eq!(package.package_name, "Pack");
        assert_eq!(package.version, "1");
        assert_eq!(package.title, "Title Author.Pack.1.var");
        assert_eq!(package.size_bytes, 123);
        assert_eq!(package.rel_path, "Author.Pack.1.var");

        let encoded = serde_json::to_string(&backup).unwrap();
        let decoded: GroupBackup = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.groups.len(), 2);
        assert_eq!(
            decoded
                .groups
                .iter()
                .find(|group| group.id == "child")
                .unwrap()
                .packages
                .len(),
            1
        );
    }

    #[test]
    fn import_merges_matches_packages_and_is_idempotent() {
        let mut db = TestDb::new();
        db.add_game("source");
        db.add_game("target");
        let source_package = db.add_package("source", "Author.Pack.1.var", "Author", "Pack", "1");
        let missing_package =
            db.add_package("source", "Missing.Other.2.var", "Missing", "Other", "2");
        db.add_package("target", "RenamedCopy.var", "author", "pack", "1");
        db::create_group(db.conn(), "shared-parent", "source", None, "常用").unwrap();
        db::create_group(
            db.conn(),
            "shared-child",
            "source",
            Some("shared-parent"),
            "人物",
        )
        .unwrap();
        db::add_group_packages(
            db.conn(),
            "shared-child",
            "source",
            &[source_package, missing_package],
        )
        .unwrap();
        let backup = build_group_backup(db.conn(), "source").unwrap();

        let first = import_group_backup(db.conn_mut(), "target", &backup).unwrap();
        assert_eq!(first.created_groups, 2);
        assert_eq!(first.reused_groups, 0);
        assert_eq!(first.added_package_links, 1);
        assert_eq!(first.existing_package_links, 0);
        assert_eq!(first.missing_packages, vec!["Missing.Other.2.var"]);
        let target_group_count: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM package_groups WHERE game_id = 'target'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(target_group_count, 2);
        let target_links: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM package_group_items i
                 JOIN package_groups g ON g.id = i.group_id
                 WHERE g.game_id = 'target'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(target_links, 1);

        let second = import_group_backup(db.conn_mut(), "target", &backup).unwrap();
        assert_eq!(second.created_groups, 0);
        assert_eq!(second.reused_groups, 2);
        assert_eq!(second.added_package_links, 0);
        assert_eq!(second.existing_package_links, 1);
        let final_group_count: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM package_groups WHERE game_id = 'target'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(final_group_count, 2);
    }

    #[test]
    fn import_rejects_cycles_without_creating_groups() {
        let mut db = TestDb::new();
        db.add_game("target");
        let backup = GroupBackup {
            format: GROUP_BACKUP_FORMAT.to_string(),
            version: GROUP_BACKUP_VERSION,
            exported_at: db::now(),
            game_name: "source".to_string(),
            groups: vec![
                GroupBackupItem {
                    id: "a".to_string(),
                    parent_id: Some("b".to_string()),
                    name: "A".to_string(),
                    packages: Vec::new(),
                },
                GroupBackupItem {
                    id: "b".to_string(),
                    parent_id: Some("a".to_string()),
                    name: "B".to_string(),
                    packages: Vec::new(),
                },
            ],
        };

        let error = import_group_backup(db.conn_mut(), "target", &backup).unwrap_err();
        assert!(error.contains("循环"));
        let count: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM package_groups", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    fn root_order(conn: &Connection, game_id: &str) -> Vec<String> {
        db::list_group_rows(conn, game_id)
            .unwrap()
            .into_iter()
            .filter(|row| row.1.is_none())
            .map(|row| row.0)
            .collect()
    }

    #[test]
    fn move_group_reorders_siblings_and_moves_subtree() {
        let db = TestDb::new();
        db.add_game("g");
        db::create_group(db.conn(), "a", "g", None, "A").unwrap();
        db::create_group(db.conn(), "b", "g", None, "B").unwrap();
        db::create_group(db.conn(), "c", "g", None, "C").unwrap();
        db::create_group(db.conn(), "child", "g", Some("a"), "A-子组").unwrap();

        // 把 C 插到 A 之前。
        db::move_group(db.conn(), "c", None, Some("a")).unwrap();
        assert_eq!(root_order(db.conn(), "g"), vec!["c", "a", "b"]);

        // 把 B 连同其子组移到 A 下，并排在 A 原有子组之前。
        db::create_group(db.conn(), "b-child", "g", Some("b"), "B-子组").unwrap();
        db::move_group(db.conn(), "b", Some("a"), Some("child")).unwrap();
        let rows = db::list_group_rows(db.conn(), "g").unwrap();
        let parent_of = |id: &str| {
            rows.iter()
                .find(|row| row.0 == id)
                .and_then(|row| row.1.clone())
        };
        assert_eq!(parent_of("b").as_deref(), Some("a"));
        assert_eq!(parent_of("b-child").as_deref(), Some("b"));
        let a_children: Vec<&str> = rows
            .iter()
            .filter(|row| row.1.as_deref() == Some("a"))
            .map(|row| row.0.as_str())
            .collect();
        assert_eq!(a_children, vec!["b", "child"]);
    }

    #[test]
    fn move_group_rejects_self_and_descendant() {
        let db = TestDb::new();
        db.add_game("g");
        db::create_group(db.conn(), "a", "g", None, "A").unwrap();
        db::create_group(db.conn(), "b", "g", Some("a"), "B").unwrap();

        assert!(db::move_group(db.conn(), "a", Some("b"), None).is_err());
        assert!(db::move_group(db.conn(), "a", Some("a"), None).is_err());
        // 失败后层级保持不变。
        let rows = db::list_group_rows(db.conn(), "g").unwrap();
        let parent_of_b = rows
            .iter()
            .find(|row| row.0 == "b")
            .and_then(|row| row.1.clone());
        assert_eq!(parent_of_b.as_deref(), Some("a"));
    }

    #[test]
    fn set_group_packages_adds_and_removes_in_one_call() {
        let db = TestDb::new();
        db.add_game("g");
        let a = db.add_package("g", "A.One.1.var", "A", "One", "1");
        let b = db.add_package("g", "A.Two.1.var", "A", "Two", "1");
        db::create_group(db.conn(), "grp", "g", None, "组").unwrap();
        db::add_group_packages(db.conn(), "grp", "g", &[a]).unwrap();

        // 一次提交同时加入 b、移出 a：新增 1、移出 1，重复加入已存在的 a 不计数。
        let changed = db::set_group_packages(db.conn(), "grp", "g", &[a, b], &[a]).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(db::group_package_ids(db.conn(), "g", "grp").unwrap(), vec![b]);

        // 再反转：a 加回、b 移出。
        let changed = db::set_group_packages(db.conn(), "grp", "g", &[a], &[b]).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(db::group_package_ids(db.conn(), "g", "grp").unwrap(), vec![a]);
    }

    #[test]
    fn membership_counts_and_apply_sync_checks_unchecks_and_new_groups() {
        let db = TestDb::new();
        db.add_game("g");
        let a = db.add_package("g", "A.One.1.var", "A", "One", "1");
        let b = db.add_package("g", "A.Two.1.var", "A", "Two", "1");
        let c = db.add_package("g", "A.Three.1.var", "A", "Three", "1");
        db::create_group(db.conn(), "g1", "g", None, "一组").unwrap();
        db::create_group(db.conn(), "g2", "g", None, "二组").unwrap();
        db::add_group_packages(db.conn(), "g1", "g", &[a]).unwrap();
        db::add_group_packages(db.conn(), "g2", "g", &[a, b, c]).unwrap();

        // 只统计给定包集合在分组中的直属成员数。
        assert_eq!(
            db::group_membership_counts(db.conn(), "g", &[a, b]).unwrap(),
            vec![("g1".to_string(), 1), ("g2".to_string(), 2)]
        );
        assert_eq!(
            db::group_membership_counts(db.conn(), "g", &[a]).unwrap(),
            vec![("g1".to_string(), 1), ("g2".to_string(), 1)]
        );
        assert!(db::group_membership_counts(db.conn(), "g", &[]).unwrap().is_empty());

        // [a, b]：g1 勾选补上 b；g2 取消勾选移出 a、b；同时新建一个分组并加入 a、b。
        let report = apply_group_membership(
            db.conn(),
            "g",
            &[a, b],
            &["g1".to_string()],
            &["g2".to_string()],
            &["新组".to_string()],
        )
        .unwrap();
        assert_eq!(report.added, 3);
        assert_eq!(report.removed, 2);
        assert_eq!(report.created_groups, 1);

        let mut g1_ids = db::group_package_ids(db.conn(), "g", "g1").unwrap();
        g1_ids.sort_unstable();
        assert_eq!(g1_ids, vec![a, b]);
        // g2 里未被操作的 c 不受影响。
        assert_eq!(db::group_package_ids(db.conn(), "g", "g2").unwrap(), vec![c]);
        let rows = db::list_group_rows(db.conn(), "g").unwrap();
        let new_group = rows
            .iter()
            .find(|row| row.2 == "新组")
            .expect("new group created");
        let mut new_ids = db::group_package_ids(db.conn(), "g", &new_group.0).unwrap();
        new_ids.sort_unstable();
        assert_eq!(new_ids, vec![a, b]);

        // 不存在的分组整体失败，不会产生半成品改动。
        assert!(apply_group_membership(
            db.conn(),
            "g",
            &[c],
            &["missing".to_string()],
            &[],
            &["失败组".to_string()],
        )
        .is_err());
        assert!(!db::list_group_rows(db.conn(), "g")
            .unwrap()
            .iter()
            .any(|row| row.2 == "失败组"));
    }
}
