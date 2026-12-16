import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { api, pickFile, pickSavePath } from "../api";
import { Icon } from "../components/Icon";
import { Modal } from "../components/Modal";
import type { Bootstrap, PackageGroup, PackageSummary } from "../types";
import { formatBytes, typeLabel } from "../utils";

interface GroupsViewProps {
  boot: Bootstrap;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
  onNavigateLibrary: () => void;
}

type Dialog =
  | { kind: "create"; parentId: string | null }
  | { kind: "rename"; id: string; name: string }
  | { kind: "delete"; id: string; name: string }
  | { kind: "remove-selected"; id: string; name: string; packageIds: number[] }
  | { kind: "clear"; id: string; name: string; count: number }
  | null;

const GROUP_PAGE_SIZE = 50;

export function GroupsView({
  boot,
  onToast,
  onNavigateLibrary,
}: GroupsViewProps) {
  const gameId = boot.currentGameId;
  const [groups, setGroups] = useState<PackageGroup[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [packages, setPackages] = useState<PackageSummary[]>([]);
  const [packagesLoading, setPackagesLoading] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [dialog, setDialog] = useState<Dialog>(null);
  const [nameInput, setNameInput] = useState("");
  const [selectedPackageIds, setSelectedPackageIds] = useState<Set<number>>(new Set());
  const [page, setPage] = useState(1);
  const selectAllRef = useRef<HTMLInputElement>(null);
  // 拖拽状态：被拖动的分组 + 当前落点（before/after 调顺序，inside 变子组）。
  const [dragId, setDragId] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<{
    id: string;
    mode: "before" | "after" | "inside" | "root";
  } | null>(null);
  const [moving, setMoving] = useState(false);
  // 指针拖拽：避免 WebView2 原生拖拽在拖动中重渲染导致卡死。
  const pointerRef = useRef<{
    id: string;
    startX: number;
    startY: number;
    active: boolean;
  } | null>(null);
  const dragRef = useRef<string | null>(null);
  const suppressClickRef = useRef(false);

  const groupById = useMemo(
    () => new Map(groups.map((group) => [group.id, group])),
    [groups],
  );

  const isDescendantOf = useCallback(
    (candidateId: string, ancestorId: string) => {
      let cursor = groupById.get(candidateId)?.parentId ?? null;
      while (cursor) {
        if (cursor === ancestorId) return true;
        cursor = groupById.get(cursor)?.parentId ?? null;
      }
      return false;
    },
    [groupById],
  );

  // groups 是深度优先顺序，向后找到第一个同层级项即为下一个兄弟。
  const nextSiblingId = useCallback(
    (group: PackageGroup) => {
      const index = groups.findIndex((item) => item.id === group.id);
      for (let cursor = index + 1; cursor < groups.length; cursor += 1) {
        const candidate = groups[cursor];
        if (candidate.depth < group.depth) break;
        if (candidate.depth === group.depth) return candidate.id;
      }
      return null;
    },
    [groups],
  );

  async function applyMove(
    draggedId: string,
    parentId: string | null,
    beforeId: string | null,
  ) {
    setMoving(true);
    try {
      await api.groupMove(draggedId, parentId, beforeId);
      await refreshGroups();
      onToast("分组已移动", "success");
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setMoving(false);
    }
  }

  function clearDrag() {
    dragRef.current = null;
    pointerRef.current = null;
    setDragId(null);
    setDropTarget(null);
  }

  // 根据指针位置解析落点：节点上/下 30% 为排序，中间为成为子组，底部投放区为顶层末尾。
  function resolveDropTarget(clientX: number, clientY: number) {
    const element = document.elementFromPoint(clientX, clientY);
    if (!element) return null;
    if (element.closest("[data-drop-root]")) {
      return { id: "__root__", mode: "root" as const };
    }
    const node = element.closest<HTMLElement>("[data-group-id]");
    const dragged = dragRef.current;
    if (!node || !dragged) return null;
    const group = node.dataset.groupId ? groupById.get(node.dataset.groupId) : undefined;
    if (!group || group.id === dragged || isDescendantOf(group.id, dragged)) return null;
    const rect = node.getBoundingClientRect();
    const ratio = (clientY - rect.top) / Math.max(1, rect.height);
    if (ratio < 0.3) return { id: group.id, mode: "before" as const };
    if (ratio > 0.7) return { id: group.id, mode: "after" as const };
    return { id: group.id, mode: "inside" as const };
  }

  function applyDrop(target: { id: string; mode: "before" | "after" | "inside" | "root" } | null) {
    const dragged = dragRef.current;
    clearDrag();
    if (!dragged || !target) return;
    if (target.mode === "root") {
      void applyMove(dragged, null, null);
      return;
    }
    const group = groupById.get(target.id);
    if (!group) return;
    if (target.mode === "inside") {
      void applyMove(dragged, group.id, null);
    } else if (target.mode === "before") {
      void applyMove(dragged, group.parentId, group.id);
    } else {
      void applyMove(dragged, group.parentId, nextSiblingId(group));
    }
  }

  const selectedGroup = useMemo(
    () => groups.find((group) => group.id === selectedId) ?? null,
    [groups, selectedId],
  );

  const refreshGroups = useCallback(async () => {
    if (!gameId) return;
    try {
      const list = await api.groupList(gameId);
      setGroups(list);
      setSelectedId((current) => {
        if (current && list.some((group) => group.id === current)) return current;
        return list[0]?.id ?? null;
      });
    } catch (cause) {
      onToast(String(cause), "error");
    }
  }, [gameId, onToast]);

  useEffect(() => {
    void refreshGroups();
  }, [refreshGroups]);

  const refreshPackages = useCallback(async () => {
    if (!selectedId) {
      setPackages([]);
      return;
    }
    setPackagesLoading(true);
    try {
      const list = await api.groupPackages(selectedId);
      setPackages(list);
      const validIds = new Set(list.map((pkg) => pkg.id));
      setSelectedPackageIds((previous) => {
        if (previous.size === 0) return previous;
        const next = new Set([...previous].filter((id) => validIds.has(id)));
        return next.size === previous.size ? previous : next;
      });
    } catch (cause) {
      onToast(String(cause), "error");
      setPackages([]);
    } finally {
      setPackagesLoading(false);
    }
  }, [selectedId, onToast]);

  useEffect(() => {
    void refreshPackages();
  }, [refreshPackages]);

  useEffect(() => {
    setSelectedPackageIds(new Set());
    setPage(1);
  }, [selectedId]);

  const totalBytes = useMemo(
    () => packages.reduce((sum, pkg) => sum + pkg.sizeBytes, 0),
    [packages],
  );

  const totalPages = Math.max(1, Math.ceil(packages.length / GROUP_PAGE_SIZE));
  const pagePackages = useMemo(
    () => packages.slice((page - 1) * GROUP_PAGE_SIZE, page * GROUP_PAGE_SIZE),
    [packages, page],
  );
  const pageNumbers = useMemo(() => {
    const maxButtons = 7;
    let start = Math.max(1, page - Math.floor(maxButtons / 2));
    const end = Math.min(totalPages, start + maxButtons - 1);
    start = Math.max(1, end - maxButtons + 1);
    const numbers: number[] = [];
    for (let value = start; value <= end; value += 1) numbers.push(value);
    return numbers;
  }, [page, totalPages]);

  useEffect(() => {
    if (page > totalPages) setPage(totalPages);
  }, [page, totalPages]);

  const allPackagesSelected =
    packages.length > 0 && packages.every((pkg) => selectedPackageIds.has(pkg.id));
  const somePackagesSelected =
    selectedPackageIds.size > 0 && selectedPackageIds.size < packages.length;

  useEffect(() => {
    if (selectAllRef.current) {
      selectAllRef.current.indeterminate = somePackagesSelected;
    }
  }, [somePackagesSelected]);

  const togglePackage = useCallback((packageId: number, checked: boolean) => {
    setSelectedPackageIds((previous) => {
      const next = new Set(previous);
      if (checked) next.add(packageId);
      else next.delete(packageId);
      return next;
    });
  }, []);

  const toggleSelectAll = useCallback(
    (checked: boolean) => {
      setSelectedPackageIds(checked ? new Set(packages.map((pkg) => pkg.id)) : new Set());
    },
    [packages],
  );

  async function submitDialog() {
    if (!dialog) return;
    if (dialog.kind === "delete") {
      setBusy("delete");
      try {
        await api.groupDelete(dialog.id);
        onToast("分组已删除", "success");
        setDialog(null);
        await refreshGroups();
      } catch (cause) {
        onToast(String(cause), "error");
      } finally {
        setBusy(null);
      }
      return;
    }
    if (dialog.kind === "remove-selected") {
      setBusy("remove-selected");
      try {
        await api.groupRemovePackages(dialog.id, dialog.packageIds);
        onToast(`已移出 ${dialog.packageIds.length} 个包`, "success");
        setDialog(null);
        setSelectedPackageIds(new Set());
        await refreshPackages();
        await refreshGroups();
      } catch (cause) {
        onToast(String(cause), "error");
      } finally {
        setBusy(null);
      }
      return;
    }
    if (dialog.kind === "clear") {
      setBusy("clear");
      try {
        const removed = await api.groupClear(dialog.id);
        onToast(`分组已清空，移出 ${removed} 条包关联`, "success");
        setDialog(null);
        setSelectedPackageIds(new Set());
        await refreshPackages();
        await refreshGroups();
      } catch (cause) {
        onToast(String(cause), "error");
      } finally {
        setBusy(null);
      }
      return;
    }
    if (!gameId) return;
    const name = nameInput.trim();
    if (!name) {
      onToast("请输入分组名称", "error");
      return;
    }
    setBusy("save");
    try {
      if (dialog.kind === "create") {
        const id = await api.groupCreate(gameId, name, dialog.parentId);
        setSelectedId(id);
        onToast("分组已创建", "success");
      } else {
        await api.groupRename(dialog.id, name);
        onToast("分组已重命名", "success");
      }
      setDialog(null);
      await refreshGroups();
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setBusy(null);
    }
  }

  async function exportGroups() {
    if (!gameId) return;
    setBusy("export");
    try {
      const targetPath = await pickSavePath("VaM分组备份.json", "分组备份", ["json"]);
      if (!targetPath) return;
      const report = await api.groupExport(gameId, targetPath);
      onToast(
        `已导出 ${report.groups} 个分组、${report.packageLinks} 条包关联`,
        "success",
      );
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setBusy(null);
    }
  }

  async function importGroups() {
    if (!gameId) return;
    setBusy("import");
    try {
      const sourcePath = await pickFile("分组备份", ["json"]);
      if (!sourcePath) return;
      const report = await api.groupImport(gameId, sourcePath);
      await refreshGroups();
      await refreshPackages();
      onToast(
        `导入完成：新建 ${report.createdGroups} 个、复用 ${report.reusedGroups} 个分组，新增 ${report.addedPackageLinks} 条包关联（已存在 ${report.existingPackageLinks} 条）`,
        "success",
      );
      if (report.missingPackages.length) {
        const examples = report.missingPackages.slice(0, 3).join("、");
        onToast(
          `${report.missingPackages.length} 个包未在当前资源库匹配，已跳过：${examples}${report.missingPackages.length > 3 ? " 等" : ""}`,
          "error",
        );
      }
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setBusy(null);
    }
  }

  async function removePackage(packageId: number) {
    if (!selectedId) return;
    try {
      await api.groupRemovePackage(selectedId, packageId);
      setSelectedPackageIds((previous) => {
        const next = new Set(previous);
        next.delete(packageId);
        return next;
      });
      await refreshPackages();
      await refreshGroups();
    } catch (cause) {
      onToast(String(cause), "error");
    }
  }

  function openRemoveSelected() {
    if (!selectedGroup || selectedPackageIds.size === 0) return;
    setDialog({
      kind: "remove-selected",
      id: selectedGroup.id,
      name: selectedGroup.name,
      packageIds: [...selectedPackageIds],
    });
  }

  function openClearGroup() {
    if (!selectedGroup) return;
    setDialog({
      kind: "clear",
      id: selectedGroup.id,
      name: selectedGroup.name,
      count: packages.length,
    });
  }

  if (!gameId) {
    return (
      <div className="empty-state">
        <h3>尚未选择游戏</h3>
        <p>请在顶部选择或添加一个游戏本体。</p>
      </div>
    );
  }

  return (
    <div className="groups-view">
      <div className="page-head">
        <div>
          <h1>把包整理成可启动的组</h1>
          <p>
            组可以嵌套子组，但选择、计数与链接只作用于本分组的直属包，不影响子分组。
            选择任意组后，可把本组包及其依赖加入按需启动，并直接以此组启动 VaM。
            全部分组及直属包信息可导出为 JSON 备份，导入时按当前资源库匹配合并。
          </p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn ghost sm"
            disabled={Boolean(busy) || groups.length === 0}
            onClick={() => void exportGroups()}
            title="导出全部分组、层级和直属包信息，不复制 .var 文件"
          >
            <Icon name="download" size={14} />
            {busy === "export" ? "导出中…" : "导出"}
          </button>
          <button
            type="button"
            className="btn ghost sm"
            disabled={Boolean(busy)}
            onClick={() => void importGroups()}
            title="合并导入分组与包关联，不删除现有数据，不复制 .var 文件"
          >
            <Icon name="upload" size={14} />
            {busy === "import" ? "导入中…" : "导入"}
          </button>
          <button
            type="button"
            className="btn primary sm"
            onClick={() => {
              setNameInput("");
              setDialog({ kind: "create", parentId: null });
            }}
          >
            <Icon name="plus" size={14} />
            新建分组
          </button>
        </div>
      </div>

      <div className="groups-layout">
        <section className="panel groups-tree-panel">
          <div className="panel-head">
            <div>
              <h3>分组（{groups.length}）</h3>
              <p className="muted small">
                {moving ? "正在移动分组…" : "拖动分组可调整顺序，拖到其他分组中间可成为其子组"}
              </p>
            </div>
          </div>
          {groups.length === 0 ? (
            <div className="od-empty">
              <p>还没有分组。先新建一个组，再到资源库多选包加入。</p>
              <button type="button" className="btn subtle sm" onClick={onNavigateLibrary}>
                打开资源库
              </button>
            </div>
          ) : (
            <div className="group-tree">
              {groups.map((group) => (
                <button
                  key={group.id}
                  type="button"
                  data-group-id={group.id}
                  className={`group-node ${group.id === selectedId ? "active" : ""} ${
                    dragId === group.id ? "dragging" : ""
                  } ${dropTarget?.id === group.id ? `drop-${dropTarget.mode}` : ""}`}
                  style={{ paddingLeft: 12 + group.depth * 16 }}
                  onClick={() => {
                    if (suppressClickRef.current) {
                      suppressClickRef.current = false;
                      return;
                    }
                    setSelectedId(group.id);
                  }}
                  title="拖动可调整顺序；拖到其他分组中间可成为其子组"
                  onPointerDown={(event) => {
                    if (event.button !== 0 || moving || busy) return;
                    pointerRef.current = {
                      id: group.id,
                      startX: event.clientX,
                      startY: event.clientY,
                      active: false,
                    };
                    event.currentTarget.setPointerCapture(event.pointerId);
                  }}
                  onPointerMove={(event) => {
                    const pointer = pointerRef.current;
                    if (!pointer || pointer.id !== group.id) return;
                    if (!pointer.active) {
                      if (
                        Math.hypot(
                          event.clientX - pointer.startX,
                          event.clientY - pointer.startY,
                        ) < 5
                      ) {
                        return;
                      }
                      pointer.active = true;
                      dragRef.current = group.id;
                      setDragId(group.id);
                    }
                    const target = resolveDropTarget(event.clientX, event.clientY);
                    setDropTarget((current) =>
                      current?.id === target?.id && current?.mode === target?.mode
                        ? current
                        : target,
                    );
                  }}
                  onPointerUp={(event) => {
                    const pointer = pointerRef.current;
                    if (!pointer || pointer.id !== group.id) return;
                    if (pointer.active) {
                      suppressClickRef.current = true;
                      applyDrop(resolveDropTarget(event.clientX, event.clientY));
                    } else {
                      clearDrag();
                    }
                    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
                      event.currentTarget.releasePointerCapture(event.pointerId);
                    }
                  }}
                  onPointerCancel={clearDrag}
                  onLostPointerCapture={clearDrag}
                >
                  <Icon name="folder" size={15} />
                  <span className="group-node-name" title={group.name}>
                    {group.name}
                  </span>
                  <em>{group.directCount}</em>
                </button>
              ))}
              {dragId && (
                <div
                  className={`group-drop-root ${dropTarget?.mode === "root" ? "active" : ""}`}
                  data-drop-root
                >
                  拖到这里移到顶层末尾
                </div>
              )}
            </div>
          )}
        </section>

        <section className="panel">
          {!selectedGroup ? (
            <div className="od-empty">
              <p>选择左侧分组查看内容。</p>
            </div>
          ) : (
            <>
              <div className="panel-head">
                <div>
                  <h3>{selectedGroup.name}</h3>
                  <p className="muted small">
                    本分组 {selectedGroup.directCount} 个包（不含子分组）
                  </p>
                </div>
                <div className="panel-head-actions">
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => {
                      setNameInput("");
                      setDialog({ kind: "create", parentId: selectedGroup.id });
                    }}
                  >
                    <Icon name="plus" size={13} />
                    新建子组
                  </button>
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => {
                      setNameInput(selectedGroup.name);
                      setDialog({ kind: "rename", id: selectedGroup.id, name: selectedGroup.name });
                    }}
                  >
                    重命名
                  </button>
                  <button
                    type="button"
                    className="btn danger ghost sm"
                    onClick={() =>
                      setDialog({
                        kind: "delete",
                        id: selectedGroup.id,
                        name: selectedGroup.name,
                      })
                    }
                  >
                    <Icon name="trash" size={13} />
                    删除
                  </button>
                </div>
              </div>

              <div className="group-actions">
                <button
                  type="button"
                  className="btn danger ghost sm"
                  disabled={packages.length === 0 || Boolean(busy)}
                  onClick={openClearGroup}
                >
                  清空分组
                </button>
                <button
                  type="button"
                  className="btn danger ghost sm"
                  disabled={selectedPackageIds.size === 0 || Boolean(busy)}
                  onClick={openRemoveSelected}
                >
                  <Icon name="trash" size={13} />
                  移除选中（{selectedPackageIds.size}）
                </button>
                {packages.length > 0 && (
                  <span className="muted small">
                    共 {packages.length} 个包，合计 {formatBytes(totalBytes)}
                  </span>
                )}
              </div>

              {packagesLoading ? (
                <div className="skeleton tall" />
              ) : packages.length === 0 ? (
                <div className="od-empty">
                  <p>
                    这个分组还没有包。到资源库开启多选，选中包后点击「加入分组」并选择本组。
                  </p>
                  <button type="button" className="btn subtle sm" onClick={onNavigateLibrary}>
                    打开资源库
                  </button>
                </div>
              ) : (
                <>
                  <div className="table-wrap od-table-wrap">
                    <table className="package-table">
                    <thead>
                      <tr>
                        <th className="od-check-col">
                          <input
                            ref={selectAllRef}
                            type="checkbox"
                            checked={allPackagesSelected}
                            onChange={(event) => toggleSelectAll(event.target.checked)}
                            aria-label="全选包"
                          />
                        </th>
                        <th>名称</th>
                        <th>类型</th>
                        <th>版本</th>
                        <th>大小</th>
                        <th className="od-op-col">操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      {pagePackages.map((pkg) => (
                        <tr key={pkg.id} className={pkg.status === "missing" ? "is-missing" : ""}>
                          <td className="od-check-col">
                            <input
                              type="checkbox"
                              checked={selectedPackageIds.has(pkg.id)}
                              onChange={(event) => togglePackage(pkg.id, event.target.checked)}
                              aria-label={`选择 ${pkg.title || pkg.packageName}`}
                            />
                          </td>
                          <td>
                            <div className="table-name">
                              <span>{pkg.title || pkg.packageName}</span>
                              <em className="mono">{pkg.fileName}</em>
                            </div>
                          </td>
                          <td>
                            <span className={`type-badge inline type-${pkg.primaryType || "other"}`}>
                              {typeLabel(pkg.primaryType || "other")}
                            </span>
                          </td>
                          <td className="mono">v{pkg.version || "?"}</td>
                          <td>{formatBytes(pkg.sizeBytes)}</td>
                          <td className="od-op-col">
                            <button
                              type="button"
                              className="btn ghost xs"
                              onClick={() => void removePackage(pkg.id)}
                            >
                              移出
                            </button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                  </div>
                  <div className="pagination-bar">
                    <span className="pagination-info">
                      共 {packages.length.toLocaleString("zh-CN")} 个包 · 第 {page} / {totalPages} 页 ·
                      每页 {GROUP_PAGE_SIZE} 个
                    </span>
                    <div className="pagination-actions">
                      <button
                        type="button"
                        disabled={page <= 1 || packagesLoading}
                        onClick={() => setPage(1)}
                      >
                        首页
                      </button>
                      <button
                        type="button"
                        disabled={page <= 1 || packagesLoading}
                        onClick={() => setPage(page - 1)}
                      >
                        上一页
                      </button>
                      {pageNumbers.map((value) => (
                        <button
                          key={value}
                          type="button"
                          className={value === page ? "active" : ""}
                          disabled={packagesLoading}
                          onClick={() => setPage(value)}
                        >
                          {value}
                        </button>
                      ))}
                      <button
                        type="button"
                        disabled={page >= totalPages || packagesLoading}
                        onClick={() => setPage(page + 1)}
                      >
                        下一页
                      </button>
                      <button
                        type="button"
                        disabled={page >= totalPages || packagesLoading}
                        onClick={() => setPage(totalPages)}
                      >
                        末页
                      </button>
                    </div>
                  </div>
                </>
              )}
            </>
          )}
        </section>
      </div>

      {dialog && (
        <Modal
          title={
            dialog.kind === "create"
              ? dialog.parentId
                ? "新建子分组"
                : "新建分组"
              : dialog.kind === "rename"
                ? "重命名分组"
                : dialog.kind === "remove-selected"
                  ? "移除选中的包？"
                  : dialog.kind === "clear"
                    ? "清空分组？"
                    : "删除分组？"
          }
          subtitle={
            dialog.kind === "delete"
              ? "只删除分组配置，不会删除任何 .var 文件"
              : dialog.kind === "remove-selected" || dialog.kind === "clear"
                ? "只移出分组关联，不会删除任何 .var 文件"
                : dialog.kind === "create" && dialog.parentId
                  ? "新分组会放在当前分组下面"
                  : undefined
          }
          onClose={() => setDialog(null)}
          footer={
            <>
              <button type="button" className="btn ghost" onClick={() => setDialog(null)}>
                取消
              </button>
              <button
                type="button"
                className={`btn ${
                  dialog.kind === "delete" ||
                  dialog.kind === "remove-selected" ||
                  dialog.kind === "clear"
                    ? "danger"
                    : "primary"
                }`}
                disabled={busy !== null}
                onClick={() => void submitDialog()}
              >
                {busy
                  ? "处理中…"
                  : dialog.kind === "delete"
                    ? "删除"
                    : dialog.kind === "remove-selected"
                      ? "移除"
                      : dialog.kind === "clear"
                        ? "清空"
                        : "确定"}
              </button>
            </>
          }
        >
          {dialog.kind === "delete" ? (
            <p>
              将删除分组 <strong>{dialog.name}</strong> 本身，其子分组会移到该分组所在的层级。组内包不会被删除。
            </p>
          ) : dialog.kind === "remove-selected" ? (
            <p>
              将从分组 <strong>{dialog.name}</strong> 移出{" "}
              <strong>{dialog.packageIds.length}</strong> 个包（不影响子分组）。
            </p>
          ) : dialog.kind === "clear" ? (
            <p>
              将清空分组 <strong>{dialog.name}</strong> 中的{" "}
              <strong>{dialog.count}</strong> 个包关联（不影响子分组）。分组本身会保留。
            </p>
          ) : (
            <div className="field">
              <label>分组名称</label>
              <input
                autoFocus
                value={nameInput}
                placeholder="例如：动作场景、常用服装"
                maxLength={60}
                onChange={(event) => setNameInput(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") void submitDialog();
                }}
              />
            </div>
          )}
        </Modal>
      )}
    </div>
  );
}
