import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { api } from "../api";
import { Icon } from "../components/Icon";
import { Modal } from "../components/Modal";
import type { Bootstrap, PackageGroup, PackageSummary } from "../types";
import { formatBytes, typeLabel } from "../utils";

interface GroupsViewProps {
  boot: Bootstrap;
  gameRunning: boolean;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
  onLaunch: () => void;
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
  gameRunning,
  onToast,
  onLaunch,
  onNavigateLibrary,
}: GroupsViewProps) {
  const gameId = boot.currentGameId;
  const [groups, setGroups] = useState<PackageGroup[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [packages, setPackages] = useState<PackageSummary[]>([]);
  const [loading, setLoading] = useState(false);
  const [packagesLoading, setPackagesLoading] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [dialog, setDialog] = useState<Dialog>(null);
  const [nameInput, setNameInput] = useState("");
  const [selectedPackageIds, setSelectedPackageIds] = useState<Set<number>>(new Set());
  const [page, setPage] = useState(1);
  const selectAllRef = useRef<HTMLInputElement>(null);

  const selectedGroup = useMemo(
    () => groups.find((group) => group.id === selectedId) ?? null,
    [groups, selectedId],
  );

  const refreshGroups = useCallback(async () => {
    if (!gameId) return;
    setLoading(true);
    try {
      const list = await api.groupList(gameId);
      setGroups(list);
      setSelectedId((current) => {
        if (current && list.some((group) => group.id === current)) return current;
        return list[0]?.id ?? null;
      });
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setLoading(false);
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

  async function addToSelection() {
    if (!gameId || !selectedId) return;
    setBusy("select");
    try {
      const report = await api.odAddGroupSelection(gameId, selectedId);
      const message = report.missing.length
        ? `已加入按需启动（共 ${report.total} 个包），${report.missing.length} 个依赖缺失`
        : `已加入按需启动（共 ${report.total} 个包）`;
      onToast(message, report.missing.length ? "error" : "success");
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setBusy(null);
    }
  }

  async function launchWithGroup() {
    if (!gameId || !selectedId) return;
    setBusy("launch");
    try {
      const report = await api.odAddGroupSelection(gameId, selectedId);
      const applied = await api.odApply(gameId);
      const parts = [`新建 ${applied.created} 个链接`];
      if (applied.kept) parts.push(`保持 ${applied.kept}`);
      if (applied.removed) parts.push(`清理 ${applied.removed}`);
      onToast(`已应用分组链接：${parts.join("，")}`, "success");
      if (report.missing.length) {
        onToast(`${report.missing.length} 个依赖缺失，可能影响加载`, "error");
      }
      onLaunch();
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

  const blocked = gameRunning;

  return (
    <div className="groups-view">
      <div className="page-head">
        <div>
          <span className="eyebrow">分组</span>
          <h1>把包整理成可启动的组</h1>
          <p>
            组可以嵌套子组，但选择、计数与链接只作用于本分组的直属包，不影响子分组。
            选择任意组后，可把本组包及其依赖加入按需启动，并直接以此组启动 VaM。
          </p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn ghost sm"
            onClick={() => void refreshGroups()}
            disabled={loading}
          >
            <Icon name="refresh" size={14} className={loading ? "spin" : undefined} />
            刷新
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
            <h3>分组（{groups.length}）</h3>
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
                  className={`group-node ${group.id === selectedId ? "active" : ""}`}
                  style={{ paddingLeft: 12 + group.depth * 16 }}
                  onClick={() => setSelectedId(group.id)}
                >
                  <Icon name="folder" size={15} />
                  <span className="group-node-name" title={group.name}>
                    {group.name}
                  </span>
                  <em>{group.directCount}</em>
                </button>
              ))}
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
                  className="btn primary sm"
                  disabled={Boolean(busy) || blocked}
                  onClick={() => void launchWithGroup()}
                  title={blocked ? "VaM 正在运行，无法应用链接" : "应用组内包及依赖的链接并启动 VaM"}
                >
                  <Icon name="play" size={14} />
                  {busy === "launch" ? "启动中…" : "以此组启动"}
                </button>
                <button
                  type="button"
                  className="btn ghost sm"
                  disabled={Boolean(busy)}
                  onClick={() => void addToSelection()}
                >
                  <Icon name="bolt" size={14} />
                  {busy === "select" ? "加入中…" : "加入按需启动"}
                </button>
                <button type="button" className="btn subtle sm" onClick={onNavigateLibrary}>
                  <Icon name="library" size={14} />
                  去资源库添加包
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
                <button
                  type="button"
                  className="btn danger ghost sm"
                  disabled={packages.length === 0 || Boolean(busy)}
                  onClick={openClearGroup}
                >
                  清空分组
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
