import { useEffect, useState } from "react";

import { api } from "../api";
import type { CharacterDetail, PackageGroup } from "../types";
import { loadCharacterThumbnail } from "../thumbnails";
import { GroupTree } from "./GroupTree";
import { Icon } from "./Icon";

const GENDER_LABELS: Record<string, string> = {
  male: "男",
  female: "女",
  futa: "扶他",
  unknown: "未知",
};

const SOURCE_LABELS: Record<string, string> = {
  vap: "外观预设",
  scene: "场景人物",
  legacy: "旧版存档",
};

const REF_CATEGORY_LABELS: Record<string, string> = {
  clothing: "服装",
  hair: "头发",
  meta: "包依赖",
};

export function genderLabel(gender: string): string {
  return GENDER_LABELS[gender] ?? gender;
}

export function sourceLabel(sourceType: string): string {
  return SOURCE_LABELS[sourceType] ?? sourceType;
}

interface CharacterDrawerProps {
  characterId: number;
  gameId?: string;
  onClose: () => void;
  onOpenPackage: (packageId: number) => void;
  onGroupsChanged?: () => void;
  onToast?: (message: string, kind?: "info" | "success" | "error") => void;
  /** 打开「导出到 VaM 预设」确认弹窗。 */
  onExport?: (characterId: number) => void;
}

export function CharacterDrawer({
  characterId,
  gameId,
  onClose,
  onOpenPackage,
  onGroupsChanged,
  onToast,
  onExport,
}: CharacterDrawerProps) {
  const [detail, setDetail] = useState<CharacterDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [thumb, setThumb] = useState<string | null>(null);
  const [groupOptions, setGroupOptions] = useState<PackageGroup[]>([]);
  const [memberGroupIds, setMemberGroupIds] = useState<Set<string>>(() => new Set());
  const [groupsLoading, setGroupsLoading] = useState(false);
  const [groupBusy, setGroupBusy] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setDetail(null);
    setError(null);
    setThumb(null);
    api
      .characterDetail(characterId)
      .then((data) => {
        if (alive) setDetail(data);
      })
      .catch((cause) => {
        if (alive) setError(String(cause));
      });
    loadCharacterThumbnail(characterId).then((url) => {
      if (alive) setThumb(url);
    });
    return () => {
      alive = false;
    };
  }, [characterId]);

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

  const missingKeys = new Set(
    (detail?.refs ?? [])
      .filter((ref) => ref.missing)
      .map((ref) => `${ref.uid}|${ref.assetPath}`),
  );

  function renderItems(
    label: string,
    items: CharacterDetail["clothing"],
  ) {
    const enabled = items.filter((item) => item.enabled);
    return (
      <section className="drawer-section">
        <div className="drawer-section-head">
          <h4>{label}</h4>
          <span className="hint">
            启用 {enabled.length} / 引用 {items.length}
          </span>
        </div>
        {enabled.length === 0 ? (
          <p className="empty-hint">没有启用项。</p>
        ) : (
          <ul className="content-list">
            {enabled.map((item, index) => {
              const missing =
                item.uid && item.path
                  ? missingKeys.has(`${item.uid}|${item.path}`)
                  : false;
              return (
                <li key={`${item.display}-${index}`}>
                  <span className="content-type">{label}</span>
                  <span className="content-name" title={item.path ?? item.display}>
                    {item.display}
                    {missing && (
                      <span className="dep-badge inline" title="来源包缺失">
                        <Icon name="alert" size={11} />
                        缺失
                      </span>
                    )}
                  </span>
                  <span className="content-path mono" title={item.path ?? ""}>
                    {item.uid ? `${item.uid}${item.path ? `:/${item.path}` : ""}` : "包内自带"}
                  </span>
                </li>
              );
            })}
          </ul>
        )}
      </section>
    );
  }

  return (
    <div className="drawer-backdrop" onMouseDown={onClose}>
      <aside className="drawer" onMouseDown={(event) => event.stopPropagation()}>
        <div className="drawer-head">
          <h2 className="drawer-head-title">人物详情</h2>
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
                  <Icon name="user" size={34} />
                </div>
              )}
              <div className="drawer-title">
                <div className="drawer-badges">
                  <span className={`type-badge gender-${detail.summary.gender}`}>
                    {genderLabel(detail.summary.gender)}
                  </span>
                  <span className="status-badge">
                    {sourceLabel(detail.summary.sourceType)}
                  </span>
                </div>
                <h2>{detail.summary.displayName}</h2>
                <p className="drawer-sub">
                  {detail.summary.packageAuthor || "未知作者"} · v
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
                className="btn ghost sm"
                onClick={() => onOpenPackage(detail.summary.packageId)}
              >
                <Icon name="package" size={15} />
                打开归属资源包
              </button>
              {onExport && (
                <button
                  type="button"
                  className="btn primary sm"
                  onClick={() => onExport(detail.summary.id)}
                >
                  <Icon name="download" size={15} />
                  导出预设
                </button>
              )}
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
                      {detail.summary.packageAuthor} / {detail.summary.packageTitle || "—"}
                    </dd>
                  </div>
                  <div>
                    <dt>版本</dt>
                    <dd>{detail.summary.packageVersion || "?"}</dd>
                  </div>
                  <div className="wide">
                    <dt>包内路径</dt>
                    <dd className="mono">{detail.summary.internalPath}</dd>
                  </div>
                  {detail.summary.atomId && (
                    <div>
                      <dt>场景 Atom</dt>
                      <dd className="mono">{detail.summary.atomId}</dd>
                    </div>
                  )}
                  <div className="wide">
                    <dt>文件位置</dt>
                    <dd className="mono">{detail.packagePath}</dd>
                  </div>
                </dl>
                <p className="hint">
                  人物始终归属资源包：加入分组、按需启动等操作都作用在整个资源包上。
                </p>
              </section>

              <section className="drawer-section">
                <h4>人物属性</h4>
                <div className="chip-row">
                  <span className="chip">
                    性别 <strong>{genderLabel(detail.summary.gender)}</strong>
                  </span>
                  <span className="chip">
                    来源 <strong>{sourceLabel(detail.summary.sourceType)}</strong>
                  </span>
                  <span className="chip">
                    基础角色 <strong>{detail.summary.baseCharacter || "未知"}</strong>
                  </span>
                  <span className="chip">
                    Morph 非默认 <strong>{detail.morphNonzero}</strong> / {detail.morphCount}
                  </span>
                </div>
                <p className="hint">性别判定依据：{detail.genderSource || "—"}</p>
              </section>

              {renderItems("服装", detail.clothing)}
              {renderItems("头发", detail.hair)}

              <section className="drawer-section">
                <h4>依赖校验</h4>
                {detail.refs.length === 0 ? (
                  <p className="empty-hint">没有记录到外部依赖。</p>
                ) : (
                  <ul className="dep-list">
                    {detail.refs.map((ref, index) => (
                      <li key={`${ref.uid}-${index}`} className={ref.missing ? "missing" : ""}>
                        <span className={`dep-dot ${ref.missing ? "bad" : "good"}`} />
                        <div className="dep-main">
                          {ref.resolvedPackageId ? (
                            <button
                              type="button"
                              className="link-btn"
                              onClick={() => onOpenPackage(ref.resolvedPackageId!)}
                            >
                              {ref.resolvedPackageFile}
                            </button>
                          ) : (
                            <span className="dep-unresolved">{ref.uid}</span>
                          )}
                          <span className="dep-ref mono">
                            {REF_CATEGORY_LABELS[ref.category] ?? ref.category}
                            {ref.assetPath ? ` · ${ref.assetPath}` : ""}
                          </span>
                        </div>
                        <span className={`dep-state ${ref.missing ? "bad" : "good"}`}>
                          {ref.missing ? "缺失" : "已安装"}
                        </span>
                      </li>
                    ))}
                  </ul>
                )}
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
                  人物的分组跟随归属资源包：这里的加入/移出会把整个包加入或移出分组。
                </p>
              </section>
            </div>

            <div className="drawer-foot">
              <Icon name="info" size={13} />
              数据来自包内人物预设 / 场景，未修改任何 .var 文件
            </div>
          </>
        )}
      </aside>
    </div>
  );
}
