//! 标签系统：标签定义的增删改查，以及资源包与标签的绑定。
//!
//! 标签采用「分类 + 名称」二元组（例如 `人物:美女`、`身材:纤细`），
//! 既支持手动打标签，也支持大模型自动打标签（source = manual / ai）。

use tauri::State;

use crate::db;
use crate::models::{PackageTag, TagInput, TagOverview};
use crate::state::AppState;

fn err<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

#[tauri::command(async)]
pub fn tag_overview(state: State<'_, AppState>, game_id: String) -> Result<TagOverview, String> {
    let conn = state.db.lock();
    db::tag_overview(&conn, &game_id).map_err(err)
}

#[tauri::command(async)]
pub fn tag_create(state: State<'_, AppState>, input: TagInput) -> Result<i64, String> {
    let conn = state.db.lock();
    db::create_tag(&conn, &input).map_err(err)
}

#[tauri::command(async)]
pub fn tag_update(
    state: State<'_, AppState>,
    tag_id: i64,
    category: String,
    name: String,
    color: String,
) -> Result<(), String> {
    let conn = state.db.lock();
    db::update_tag(&conn, tag_id, &category, &name, &color).map_err(err)
}

#[tauri::command(async)]
pub fn tag_delete(state: State<'_, AppState>, tag_id: i64) -> Result<(), String> {
    let conn = state.db.lock();
    db::delete_tag(&conn, tag_id).map_err(err)
}

#[tauri::command(async)]
pub fn tag_package_tags(
    state: State<'_, AppState>,
    package_id: i64,
) -> Result<Vec<PackageTag>, String> {
    let conn = state.db.lock();
    db::package_tags(&conn, package_id).map_err(err)
}

/// 覆盖式设置单个包的标签（手动编辑）；传空数组表示清空。
#[tauri::command(async)]
pub fn tag_set_package(
    state: State<'_, AppState>,
    package_id: i64,
    tags: Vec<TagInput>,
) -> Result<Vec<PackageTag>, String> {
    let conn = state.db.lock();
    db::apply_tags(&conn, &[package_id], &tags, "manual", "replace").map_err(err)?;
    db::package_tags(&conn, package_id).map_err(err)
}

/// 批量追加标签（多选模式下给多个包一次打标签）。
#[tauri::command(async)]
pub fn tag_bulk_add(
    state: State<'_, AppState>,
    package_ids: Vec<i64>,
    tags: Vec<TagInput>,
) -> Result<usize, String> {
    let conn = state.db.lock();
    db::apply_tags(&conn, &package_ids, &tags, "manual", "append").map_err(err)
}

/// 批量移除标签。
#[tauri::command(async)]
pub fn tag_bulk_remove(
    state: State<'_, AppState>,
    package_ids: Vec<i64>,
    tags: Vec<TagInput>,
) -> Result<usize, String> {
    let conn = state.db.lock();
    db::remove_tags(&conn, &package_ids, &tags).map_err(err)
}
