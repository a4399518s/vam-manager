use std::collections::{HashMap, HashSet};

use tauri::State;
use uuid::Uuid;

use crate::db;
use crate::models::{PackageGroup, PackageSummary};
use crate::state::AppState;

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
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

#[tauri::command(async)]
pub fn package_groups(
    state: State<'_, AppState>,
    package_id: i64,
) -> Result<Vec<String>, String> {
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
