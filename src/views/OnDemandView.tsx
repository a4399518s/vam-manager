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
  onNavigateLibrary: () => void;
}

export function OnDemandView({
  boot,
  gameRunning,
  onToast,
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
  const rootCount = preview?.rootPackages.length ?? 0;
  const dependencyCount = preview?.dependencyPackages.length ?? 0;
  const blocked = preview?.blockedReason ?? status?.blockedReason ?? null;
  const crossVolumeCount = preview?.crossVolumePackages ?? 0;
  // 跨盘包只能创建符号链接；没有符号链接权限时提示以管理员身份重启。
  const needsAdmin = crossVolumeCount > 0 && status ? !status.symlinkAvailable : false;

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

  const relaunchAsAdmin = useCallback(() => {
    void api.relaunchAsAdmin().catch((cause) => onToast(String(cause), "error"));
  }, [onToast]);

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
              disabled={empty}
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
          <h1>勾选分组，只链接本次需要的包</h1>
          <p>
            左侧勾选分组（只包含该分组的直属包及其递归依赖，不含子分组，勾选结果自动保存），右侧会列出选择包与依赖关联包；
            同步后只创建链接、不复制文件，取消全部分组后再同步会清空全部链接。
            勾选的场景包会同步写入 VaM 收藏夹（依赖关联包不收藏，只清理同步时自动添加的收藏）。
          </p>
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

      {needsAdmin && !blocked && !loadError && (
        <div className="od-banner warn">
          <Icon name="alert" size={16} />
          <span>
            本次勾选有 {crossVolumeCount} 个包与游戏不在同一盘符：跨盘链接只能使用符号链接（mklink），
            当前没有创建符号链接的权限，同步会失败。
          </span>
          <button
            type="button"
            className="btn subtle xs od-banner-action"
            onClick={relaunchAsAdmin}
          >
            以管理员身份重启
          </button>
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
                disabled={groups.length === 0}
              >
                全选
              </button>
              <button
                type="button"
                className="btn ghost xs"
                onClick={() => setCheckedGroupIds(new Set())}
                disabled={checkedGroupIds.size === 0}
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
