import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { api } from "../api";
import { Icon } from "../components/Icon";
import type {
  Bootstrap,
  OdPreviewPackage,
  OdSelectionPreview,
  OdStatus,
  PackageGroup,
} from "../types";
import { formatBytes, typeLabel } from "../utils";

interface OnDemandViewProps {
  boot: Bootstrap;
  gameRunning: boolean;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
  onLaunch: () => void;
  onNavigateLibrary: () => void;
}

export function OnDemandView({
  boot,
  gameRunning,
  onToast,
  onLaunch,
  onNavigateLibrary,
}: OnDemandViewProps) {
  const gameId = boot.currentGameId;
  const [status, setStatus] = useState<OdStatus | null>(null);
  const [preview, setPreview] = useState<OdSelectionPreview | null>(null);
  const [groups, setGroups] = useState<PackageGroup[]>([]);
  const [checkedGroupIds, setCheckedGroupIds] = useState<Set<string>>(new Set());
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [groupsLoading, setGroupsLoading] = useState(false);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [initialized, setInitialized] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    if (!gameId) return;
    setGroupsLoading(true);
    try {
      const [nextGroups, nextStatus] = await Promise.all([
        api.groupList(gameId),
        api.odStatus(gameId),
      ]);
      setGroups(nextGroups);
      setStatus(nextStatus);
      const validGroupIds = new Set(nextGroups.map((group) => group.id));
      setCheckedGroupIds(
        new Set(nextStatus.checkedGroupIds.filter((id) => validGroupIds.has(id))),
      );
      setExpanded(new Set(nextGroups.map((group) => group.id)));
      setLoadError(null);
      setInitialized(true);
    } catch (cause) {
      setLoadError(String(cause));
    } finally {
      setGroupsLoading(false);
    }
  }, [gameId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    void refresh();
  }, [gameRunning, refresh]);

  useEffect(() => {
    if (!gameId || !initialized) return;
    let alive = true;
    // 连续勾选多个分组时合并预览请求，避免一次点击请求一次。
    const timer = window.setTimeout(() => {
      setPreviewLoading(true);
      api
        .odPreviewGroups(gameId, [...checkedGroupIds])
        .then((data) => {
          if (!alive) return;
          setPreview(data);
          setLoadError(null);
        })
        .catch((cause) => {
          if (!alive) return;
          setLoadError(String(cause));
        })
        .finally(() => {
          if (alive) setPreviewLoading(false);
        });
    }, 180);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [gameId, initialized, checkedGroupIds]);

  const savedGroupsRef = useRef<string | null>(null);
  useEffect(() => {
    savedGroupsRef.current = null;
  }, [gameId]);

  // 勾选/取消分组后自动保存选择集，不重建链接；链接由「同步」按钮统一处理。
  useEffect(() => {
    if (!gameId || !initialized) return;
    const signature = JSON.stringify([...checkedGroupIds].sort());
    if (savedGroupsRef.current === signature) return;
    if (savedGroupsRef.current === null) {
      // 首次加载的勾选状态来自数据库，无需回写。
      savedGroupsRef.current = signature;
      return;
    }
    savedGroupsRef.current = signature;
    api.odSaveGroups(gameId, [...checkedGroupIds]).catch((cause) => {
      savedGroupsRef.current = null;
      onToast(String(cause), "error");
    });
  }, [gameId, initialized, checkedGroupIds, onToast]);

  const childrenByParent = useMemo(() => {
    const map = new Map<string | null, PackageGroup[]>();
    for (const group of groups) {
      const key = group.parentId ?? null;
      const list = map.get(key);
      if (list) list.push(group);
      else map.set(key, [group]);
    }
    return map;
  }, [groups]);

  const rootGroups = childrenByParent.get(null) ?? [];
  const total = preview?.total ?? 0;
  const linked = preview?.linkedCount ?? 0;
  const rootCount = preview?.rootPackages.length ?? 0;
  const dependencyCount = preview?.dependencyPackages.length ?? 0;
  const appliedCount = status?.appliedCount ?? 0;
  const blocked = preview?.blockedReason ?? status?.blockedReason ?? null;
  const gameRunningNow = preview?.gameRunning ?? status?.gameRunning ?? gameRunning;
  const progressPercent = total > 0 ? Math.round((linked / total) * 100) : 0;
  // 允许空选择同步：空选择时同步即清空全部链接。
  const canSync = Boolean(gameId && preview && !blocked && !busy && !previewLoading);
  const canRestore = Boolean(gameId && appliedCount > 0 && !gameRunningNow && !busy);

  const toggleGroup = useCallback((groupId: string, checked: boolean) => {
    setCheckedGroupIds((previous) => {
      const next = new Set(previous);
      if (checked) next.add(groupId);
      else next.delete(groupId);
      return next;
    });
  }, []);

  const toggleExpanded = useCallback((groupId: string) => {
    setExpanded((previous) => {
      const next = new Set(previous);
      if (next.has(groupId)) next.delete(groupId);
      else next.add(groupId);
      return next;
    });
  }, []);

  const selectAllGroups = useCallback(() => {
    setCheckedGroupIds(
      new Set(groups.filter((group) => group.directCount > 0).map((group) => group.id)),
    );
  }, [groups]);

  const handleSync = useCallback(
    async (launch: boolean) => {
      if (!gameId || !preview) return;
      setBusy(launch ? "apply-launch" : "apply");
      try {
        const report = await api.odSyncGroups(gameId, [...checkedGroupIds]);
        const parts = [`新建 ${report.applied.created} 个链接`];
        if (report.applied.symlinks) parts.push(`符号链接 ${report.applied.symlinks}`);
        if (report.applied.hardlinks) parts.push(`硬链接 ${report.applied.hardlinks}`);
        if (report.applied.kept) parts.push(`保持 ${report.applied.kept}`);
        if (report.applied.removed) parts.push(`清理 ${report.applied.removed}`);
        if (report.applied.favoritesAdded)
          parts.push(`收藏 +${report.applied.favoritesAdded}`);
        if (report.applied.favoritesRemoved)
          parts.push(`收藏 -${report.applied.favoritesRemoved}`);
        onToast(
          checkedGroupIds.size === 0
            ? `未勾选分组，已清理全部按需启动链接（移除 ${report.applied.removed} 个链接、${report.applied.favoritesRemoved} 个收藏）`
            : `按需启动已同步：${parts.join("，")}`,
          "success",
        );
        if (report.missing.length > 0) {
          onToast(`${report.missing.length} 个关联依赖本地缺失，未生成对应链接`, "error");
        }
        await refresh();
        if (launch) onLaunch();
      } catch (cause) {
        onToast(String(cause), "error");
        await refresh();
      } finally {
        setBusy(null);
      }
    },
    [gameId, preview, checkedGroupIds, onToast, refresh, onLaunch],
  );

  const handleRestore = useCallback(async () => {
    if (!gameId) return;
    setBusy("restore");
    try {
      const report = await api.odRestore(gameId);
      const parts = [`移除 ${report.removed} 个链接`];
      if (report.alreadyMissing) parts.push(`已缺失 ${report.alreadyMissing}`);
      if (report.favoritesRemoved) parts.push(`移除收藏 ${report.favoritesRemoved} 个`);
      onToast(`按需启动已还原：${parts.join("，")}`, "success");
      await refresh();
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setBusy(null);
    }
  }, [gameId, onToast, refresh]);

  function renderGroup(group: PackageGroup): ReactNode {
    const children = childrenByParent.get(group.id) ?? [];
    const isExpanded = expanded.has(group.id);
    const checked = checkedGroupIds.has(group.id);
    const empty = group.directCount === 0;
    return (
      <div key={group.id} className="od-tree-node">
        <div
          className={`od-tree-row ${checked ? "checked" : ""} ${empty ? "disabled" : ""}`}
          style={{ paddingLeft: 6 + group.depth * 18 }}
        >
          {children.length > 0 ? (
            <button
              type="button"
              className="od-tree-toggle"
              onClick={() => toggleExpanded(group.id)}
              aria-label={isExpanded ? "收起子分组" : "展开子分组"}
            >
              <Icon name={isExpanded ? "chevron-down" : "chevron-right"} size={14} />
            </button>
          ) : (
            <span className="od-tree-toggle" />
          )}
          <label className="od-tree-check">
            <input
              type="checkbox"
              checked={checked}
              disabled={empty || Boolean(busy)}
              onChange={(event) => toggleGroup(group.id, event.target.checked)}
            />
          </label>
          <Icon name="folder" size={15} className="od-tree-icon" />
          <span className="od-tree-name" title={group.name}>
            {group.name}
          </span>
          <span className="od-tree-count" title="本分组的包数量（不含子分组）">
            {empty ? "空" : group.directCount}
          </span>
        </div>
        {isExpanded && children.map(renderGroup)}
      </div>
    );
  }

  function renderPackageTable(items: OdPreviewPackage[]) {
    return (
      <div className="table-wrap od-table-wrap">
        <table className="package-table">
          <thead>
            <tr>
              <th>名称</th>
              <th>类型</th>
              <th>版本</th>
              <th>大小</th>
              <th>链接</th>
            </tr>
          </thead>
          <tbody>
            {items.map((item) => (
              <tr key={item.id} className={item.status === "missing" ? "is-missing" : ""}>
                <td>
                  <div className="table-name">
                    <span>{item.title || item.packageName}</span>
                    <em className="mono">{item.fileName}</em>
                  </div>
                </td>
                <td>
                  <span className={`type-badge inline type-${item.primaryType || "other"}`}>
                    {typeLabel(item.primaryType || "other")}
                  </span>
                </td>
                <td className="mono">v{item.version || "?"}</td>
                <td>{formatBytes(item.sizeBytes)}</td>
                <td>
                  <span className={`pill ${item.linked ? "od-linked" : "muted"}`}>
                    {item.linked ? "已链接" : "未链接"}
                  </span>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    );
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
    <div className="od-view">
      <div className="page-head">
        <div>
          <span className="eyebrow">按需启动</span>
          <h1>勾选分组，只链接本次需要的包</h1>
          <p>
            左侧勾选分组（只包含该分组的直属包及其递归依赖，不含子分组，勾选结果自动保存），右侧会列出选择包与依赖关联包；
            同步后只创建链接、不复制文件，取消全部分组后再同步会清空全部链接。
            勾选的场景包会同步写入 VaM 收藏夹（依赖关联包不收藏，只清理同步时自动添加的收藏）。
          </p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn subtle sm"
            onClick={() => void refresh()}
            disabled={groupsLoading || Boolean(busy)}
          >
            <Icon name="refresh" size={14} className={groupsLoading ? "spin" : undefined} />
            刷新状态
          </button>
          {(preview?.linksDir || status?.linksDir) && (
            <button
              type="button"
              className="btn ghost sm"
              onClick={() =>
                void api
                  .openFolder((preview?.linksDir ?? status?.linksDir) as string)
                  .catch((cause) => onToast(String(cause), "error"))
              }
            >
              <Icon name="folder-open" size={14} />
              打开链接目录
            </button>
          )}
        </div>
      </div>

      {loadError && (
        <div className="od-banner error">
          <Icon name="alert" size={16} />
          <span>{loadError}</span>
        </div>
      )}

      {blocked && !loadError && (
        <div className="od-banner warn">
          <Icon name="alert" size={16} />
          <span>{blocked}</span>
        </div>
      )}

      {status && status.selectedCount > 0 && checkedGroupIds.size === 0 && (
        <div className="od-banner warn">
          <Icon name="alert" size={16} />
          <span>
            当前有 {status.selectedCount} 个手动选择的包；本页按分组管理，
            勾选分组并同步后会以分组选择为准。
          </span>
        </div>
      )}

      <div className="od-layout">
        <aside className="panel od-groups-panel">
          <div className="panel-head">
            <div>
              <h3>分组</h3>
              <span className="muted small">
                每个分组的勾选只影响本组直属包，不含子分组；需要子组的包请单独勾选
              </span>
            </div>
            <div className="panel-head-actions">
              <button
                type="button"
                className="btn ghost xs"
                onClick={selectAllGroups}
                disabled={groups.length === 0 || Boolean(busy)}
              >
                全选
              </button>
              <button
                type="button"
                className="btn ghost xs"
                onClick={() => setCheckedGroupIds(new Set())}
                disabled={checkedGroupIds.size === 0 || Boolean(busy)}
              >
                清空
              </button>
            </div>
          </div>
          {groupsLoading && groups.length === 0 ? (
            <div className="skeleton tall" />
          ) : groups.length === 0 ? (
            <div className="od-empty">
              <p>还没有分组。请先到「分组」页面创建分组，并把包加入分组。</p>
              <button type="button" className="btn subtle sm" onClick={onNavigateLibrary}>
                打开资源库
              </button>
            </div>
          ) : (
            <div className="od-group-tree">{rootGroups.map(renderGroup)}</div>
          )}
          <div className="od-groups-footer">
            <span className="muted small">已勾选 {checkedGroupIds.size} 个分组</span>
            <button type="button" className="btn ghost xs" onClick={onNavigateLibrary}>
              打开资源库
            </button>
          </div>
        </aside>

        <section className="od-main">
          <section className="panel od-preview-panel">
            <div className="panel-head">
              <div>
                <h3>同步链接</h3>
                <span className="muted small">
                  {preview?.linksDir ?? status?.linksDir ?? "游戏 AddonPackages/link 目录"}
                </span>
              </div>
              <span className="muted small">
                {gameRunningNow ? "VaM 正在运行，操作已锁定" : "链接仅占目录项，选择包自动写入 VaM 收藏"}
              </span>
            </div>

            <div className="od-preview-stats">
              <div>
                <strong>{total}</strong>
                <span>共计包</span>
              </div>
              <div>
                <strong>{linked}</strong>
                <span>已链接</span>
              </div>
              <div>
                <strong>{rootCount}</strong>
                <span>选择包</span>
              </div>
              <div>
                <strong>{dependencyCount}</strong>
                <span>依赖关联包</span>
              </div>
            </div>

            {total > 0 && (
              <div className="od-progress" title={`已链接 ${linked} / ${total}`}>
                <div className="od-progress-fill" style={{ width: `${progressPercent}%` }} />
              </div>
            )}

            <div className="od-actions">
              <button
                type="button"
                className="btn primary"
                disabled={!canSync}
                onClick={() => void handleSync(true)}
              >
                <Icon name="play" size={15} />
                {busy === "apply-launch" ? "正在同步并启动…" : "同步并启动"}
              </button>
              <button
                type="button"
                className="btn ghost"
                disabled={!canSync}
                onClick={() => void handleSync(false)}
              >
                <Icon name="bolt" size={14} />
                {busy === "apply" ? "正在同步…" : "同步链接"}
              </button>
              <button
                type="button"
                className="btn danger ghost"
                disabled={!canRestore}
                onClick={() => void handleRestore()}
              >
                <Icon name="trash" size={14} />
                {busy === "restore" ? "还原中…" : "还原全部链接"}
              </button>
              <span className="muted od-actions-hint">
                {checkedGroupIds.size === 0
                  ? "未勾选分组，同步将清空全部链接与收藏"
                  : appliedCount > 0
                    ? `当前已有 ${appliedCount} 个链接`
                    : "尚无已应用链接"}
              </span>
            </div>

            {preview && preview.missing.length > 0 && (
              <div className="od-banner warn">
                <Icon name="alert" size={16} />
                <span>
                  {preview.missing.length} 个依赖本地缺失：
                  {preview.missing.slice(0, 3).join("、")}
                  {preview.missing.length > 3 ? "…" : ""}
                </span>
              </div>
            )}

            {status && status.healthyCount < status.appliedCount && (
              <div className="od-banner warn">
                <Icon name="alert" size={16} />
                <span>
                  有 {status.appliedCount - status.healthyCount} 个已应用链接异常，
                  重新应用即可修复。
                </span>
              </div>
            )}
          </section>

          <section className="panel">
            <div className="panel-head">
              <h3>选择包（{rootCount}）</h3>
              <span className="muted small">勾选分组内的包</span>
            </div>
            {previewLoading ? (
              <div className="skeleton tall" />
            ) : rootCount === 0 ? (
              <div className="od-empty">
                <p>在左侧勾选分组后，这里会显示分组内的选择包。</p>
              </div>
            ) : (
              renderPackageTable(preview?.rootPackages ?? [])
            )}
          </section>

          <section className="panel">
            <div className="panel-head">
              <h3>依赖关联包（{dependencyCount}）</h3>
              <span className="muted small">由选择包递归带出的本地依赖</span>
            </div>
            {previewLoading ? (
              <div className="skeleton tall" />
            ) : dependencyCount === 0 ? (
              <div className="od-empty">
                <p>当前选择没有额外依赖关联包。</p>
              </div>
            ) : (
              renderPackageTable(preview?.dependencyPackages ?? [])
            )}
          </section>
        </section>
      </div>
    </div>
  );
}
