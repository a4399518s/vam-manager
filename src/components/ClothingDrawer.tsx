import { useEffect, useState } from "react";

import { api } from "../api";
import { loadClothingThumbnail } from "../thumbnails";
import type { ClothingDetail, ClothingTagInfo, PackageGroup } from "../types";
import { clothingTagText } from "../utils";
import { GroupTree } from "./GroupTree";
import { Icon } from "./Icon";

const TAG_GROUP_LABELS: Record<string, string> = {
  body: "局部标签",
  type: "种类标签",
  other: "其它标签",
};

const TAG_GROUP_ORDER = ["body", "type", "other"];

interface ClothingDrawerProps {
  clothingId: number;
  gameId?: string;
  onClose: () => void;
  onOpenPackage: (packageId: number) => void;
  onGroupsChanged?: () => void;
  onToast?: (message: string, kind?: "info" | "success" | "error") => void;
}

export function ClothingDrawer({
  clothingId,
  gameId,
  onClose,
  onOpenPackage,
  onGroupsChanged,
  onToast,
}: ClothingDrawerProps) {
  const [detail, setDetail] = useState<ClothingDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [thumb, setThumb] = useState<string | null>(null);
  const [groupOptions, setGroupOptions] = useState<PackageGroup[]>([]);
  const [memberGroupIds, setMemberGroupIds] = useState<Set<string>>(() => new Set());
  const [groupsLoading, setGroupsLoading] = useState(false);
  const [groupBusy, setGroupBusy] = useState<string | null>(null);
  const [pinBusy, setPinBusy] = useState(false);
  const [syncing, setSyncing] = useState(false);

  useEffect(() => {
    let alive = true;
    setDetail(null);
    setError(null);
    setThumb(null);
    api
      .clothingDetail(clothingId)
      .then((data) => {
        if (alive) setDetail(data);
      })
      .catch((cause) => {
        if (alive) setError(String(cause));
      });
    loadClothingThumbnail(clothingId).then((url) => {
      if (alive) setThumb(url);
    });
    return () => {
      alive = false;
    };
  }, [clothingId]);

  const packageId = detail?.summary.packageId ?? null;

  useEffect(() => {
    let alive = true;
    setGroupOptions([]);
    setMemberGroupIds(new Set());
    setGroupBusy(null);
    if (!gameId || packageId === null) {
      setGroupsLoading(false);
      return;
    }
    setGroupsLoading(true);
    Promise.all([api.groupList(gameId), api.packageGroups(packageId)])
      .then(([options, ids]) => {
        if (!alive) return;
        setGroupOptions(options);
        setMemberGroupIds(new Set(ids));
      })
      .catch(() => {
        if (alive) setGroupOptions([]);
      })
      .finally(() => {
        if (alive) setGroupsLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [gameId, packageId]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClose]);

  async function toggleGroup(group: PackageGroup) {
    if (!gameId || packageId === null || groupBusy) return;
    const joined = memberGroupIds.has(group.id);
    setGroupBusy(group.id);
    try {
      if (joined) await api.groupRemovePackage(group.id, packageId);
      else await api.groupAddPackages(group.id, [packageId]);
      const [options, ids] = await Promise.all([
        api.groupList(gameId),
        api.packageGroups(packageId),
      ]);
      setGroupOptions(options);
      setMemberGroupIds(new Set(ids));
      onGroupsChanged?.();
      onToast?.(
        joined
          ? `已从「${group.name}」移出（整包）`
          : `已把归属资源包加入「${group.name}」`,
        "success",
      );
    } catch (cause) {
      onToast?.(String(cause), "error");
    } finally {
      setGroupBusy(null);
    }
  }

  async function togglePin() {
    if (!detail || pinBusy) return;
    const target = !detail.summary.pinned;
    setPinBusy(true);
    try {
      await api.clothingSetPinned([detail.summary.id], target);
      setDetail({
        ...detail,
        summary: {
          ...detail.summary,
          pinned: target,
          autoPinned: target ? detail.summary.autoPinned : false,
        },
      });
      onToast?.(target ? "已固定服装" : "已取消固定服装", "success");
    } catch (cause) {
      onToast?.(String(cause), "error");
    } finally {
      setPinBusy(false);
    }
  }

  async function syncThis() {
    if (!detail || !gameId || syncing) return;
    setSyncing(true);
    try {
      const report = await api.clothingExport(gameId, [detail.summary.id]);
      if (report.failed > 0) {
        onToast?.(report.warnings[0] ?? "同步到自定义资源失败", "error");
      } else {
        onToast?.(
          `已同步「${detail.summary.displayName}」到自定义资源${
            report.warnings[0] ? `。${report.warnings[0]}` : ""
          }`,
          "success",
        );
        const refreshed = await api.clothingDetail(detail.summary.id);
        setDetail(refreshed);
      }
    } catch (cause) {
      onToast?.(String(cause), "error");
    } finally {
      setSyncing(false);
    }
  }

  function renderTagGroups(tags: ClothingTagInfo[]) {
    const groups = TAG_GROUP_ORDER.map((group) => ({
      group,
      label: TAG_GROUP_LABELS[group] ?? group,
      items: tags.filter((tag) => tag.group === group),
    })).filter((entry) => entry.items.length > 0);
    if (groups.length === 0) {
      return <p className="empty-hint">该服装在包内没有声明标签。</p>;
    }
    return groups.map((entry) => (
      <div key={entry.group} className="clothing-tag-group">
        <div className="tag-group-title">
          <strong>{entry.label}</strong>
          <em>{entry.items.length}</em>
        </div>
        <div className="tag-chips">
          {entry.items.map((tag) => {
            const text = clothingTagText(tag, true);
            return (
              <span key={tag.key} className="tag-chip" title={text}>
                {text}
              </span>
            );
          })}
        </div>
      </div>
    ));
  }

  return (
    <div className="drawer-backdrop" onMouseDown={onClose}>
      <aside className="drawer" onMouseDown={(event) => event.stopPropagation()}>
        <div className="drawer-head">
          <h2 className="drawer-head-title">服装详情</h2>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="关闭">
            <Icon name="close" size={18} />
          </button>
        </div>

        {error && (
          <div className="drawer-error">
            <Icon name="alert" size={16} />
            <span>{error}</span>
          </div>
        )}

        {!detail && !error && (
          <div className="drawer-loading">
            <div className="skeleton big" />
            <div className="skeleton" />
            <div className="skeleton short" />
          </div>
        )}

        {detail && (
          <>
            <div className="drawer-hero">
              {thumb ? (
                <img src={thumb} alt="" className="drawer-thumb privacy-blur" />
              ) : (
                <div className="drawer-thumb fallback">
                  <Icon name="shirt" size={34} />
                </div>
              )}
              <div className="drawer-title">
                <div className="drawer-badges">
                  <span className="type-badge">服装</span>
                  {detail.summary.autoPinned && (
                    <span className="status-badge">人物自动固定</span>
                  )}
                  {detail.summary.syncedFile && (
                    <span className="status-badge">已同步到自定义资源</span>
                  )}
                </div>
                <h2>{detail.summary.displayName}</h2>
                <p className="drawer-sub">
                  {detail.summary.creator || detail.summary.packageAuthor || "未知作者"} · v
                  {detail.summary.packageVersion || "?"}
                </p>
                <p className="drawer-file" title={detail.summary.internalPath}>
                  {detail.summary.packageFileName}
                </p>
              </div>
            </div>

            <div className="drawer-actions">
              <button
                type="button"
                className={`btn sm ${detail.summary.pinned ? "primary" : "ghost"}`}
                onClick={() => void togglePin()}
                disabled={pinBusy}
              >
                <Icon name="pin" size={15} />
                {pinBusy ? "处理中…" : detail.summary.pinned ? "取消固定" : "固定服装"}
              </button>
              <button
                type="button"
                className="btn ghost sm"
                onClick={() => void syncThis()}
                disabled={!gameId || syncing}
                title="把当前服装导出为 VaM 自定义资源"
              >
                <Icon name="download" size={15} className={syncing ? "spin" : ""} />
                {syncing ? "同步中…" : "同步到自定义资源"}
              </button>
              <button
                type="button"
                className="btn ghost sm"
                onClick={() => onOpenPackage(detail.summary.packageId)}
              >
                <Icon name="package" size={15} />
                打开归属资源包
              </button>
            </div>

            <div className="drawer-body">
              <section className="drawer-section">
                <h4>归属资源包</h4>
                <dl className="info-grid">
                  <div className="wide">
                    <dt>文件</dt>
                    <dd className="mono">{detail.summary.packageFileName}</dd>
                  </div>
                  <div>
                    <dt>作者 / 包名</dt>
                    <dd>
                      {detail.summary.packageAuthor} /{" "}
                      {detail.summary.packageTitle || "—"}
                    </dd>
                  </div>
                  <div>
                    <dt>版本</dt>
                    <dd>{detail.summary.packageVersion || "?"}</dd>
                  </div>
                  <div>
                    <dt>标签数量</dt>
                    <dd>{detail.summary.tagCount}</dd>
                  </div>
                  <div>
                    <dt>固定状态</dt>
                    <dd>
                      {detail.summary.pinned
                        ? detail.summary.autoPinned
                          ? "已固定（人物自动）"
                          : "已固定（手动）"
                        : "未固定"}
                    </dd>
                  </div>
                  <div className="wide">
                    <dt>同步位置</dt>
                    <dd className="mono">
                      {detail.summary.syncedFile || "未同步到自定义资源"}
                    </dd>
                  </div>
                  <div className="wide">
                    <dt>包内路径</dt>
                    <dd className="mono">{detail.summary.internalPath}</dd>
                  </div>
                  {detail.summary.uid && (
                    <div className="wide">
                      <dt>物品 UID</dt>
                      <dd className="mono">{detail.summary.uid}</dd>
                    </div>
                  )}
                  <div className="wide">
                    <dt>文件位置</dt>
                    <dd className="mono">{detail.packagePath}</dd>
                  </div>
                </dl>
                <p className="hint">
                  服装始终归属资源包：加入分组、按需启动等操作都作用在整个资源包上。
                </p>
              </section>

              <section className="drawer-section">
                <div className="drawer-section-head">
                  <h4>包内标签</h4>
                  <span className="hint">读取自 .vam 的 tags 字段</span>
                </div>
                {renderTagGroups(detail.tags)}
              </section>

              <section className="drawer-section">
                <div className="drawer-section-head">
                  <h4>所在分组</h4>
                  <span className="hint">按归属资源包统计</span>
                </div>
                {!gameId ? (
                  <p className="empty-hint">缺少游戏信息，无法读取分组。</p>
                ) : groupsLoading ? (
                  <p className="muted small">正在加载分组…</p>
                ) : groupOptions.length === 0 ? (
                  <p className="empty-hint">还没有分组，请先到「分组」页面创建。</p>
                ) : (
                  <GroupTree
                    groups={groupOptions}
                    activeIds={memberGroupIds}
                    onSelect={(group) => {
                      if (!memberGroupIds.has(group.id)) void toggleGroup(group);
                    }}
                    renderRight={(group) => {
                      const joined = memberGroupIds.has(group.id);
                      return (
                        <>
                          <span
                            className="group-tree-count"
                            title="本分组的包数量（不含子分组）"
                          >
                            {group.directCount}
                          </span>
                          <button
                            type="button"
                            className={`btn xs ${joined ? "danger ghost" : "ghost"}`}
                            disabled={groupBusy !== null}
                            onClick={(event) => {
                              event.stopPropagation();
                              void toggleGroup(group);
                            }}
                          >
                            {groupBusy === group.id ? "处理中…" : joined ? "移出" : "加入"}
                          </button>
                        </>
                      );
                    }}
                  />
                )}
                <p className="hint">
                  服装的分组跟随归属资源包：这里的加入/移出会把整个包加入或移出分组。
                </p>
              </section>
            </div>

            <div className="drawer-foot">
              <Icon name="info" size={13} />
              标签来自包内 .vam 文件，未修改任何 .var 资源
            </div>
          </>
        )}
      </aside>
    </div>
  );
}
