import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { api, onAiTagComplete } from "../api";
import { loadThumbnail } from "../thumbnails";
import type {
  CharacterSummary,
  ClothingSummary,
  PackageDetail,
  PackageGroup,
  PackageTag,
} from "../types";
import { formatBytes, formatTimestamp, statusLabel, typeLabel } from "../utils";
import { genderLabel, sourceLabel } from "./CharacterDrawer";
import { GroupTree } from "./GroupTree";
import { Icon } from "./Icon";

type Tab =
  | "overview"
  | "dependencies"
  | "dependents"
  | "contents"
  | "groups"
  | "people"
  | "clothing";

interface DetailsDrawerProps {
  packageId: number;
  onClose: () => void;
  onOpenPackage: (packageId: number) => void;
  onDelete: (packageId: number) => void;
  onExport: (packageId: number) => void;
  gameId?: string;
  onToast?: (message: string, kind?: "info" | "success" | "error") => void;
  onGroupsChanged?: () => void;
  onOpenCharacter?: (characterId: number) => void;
  onOpenClothing?: (clothingId: number) => void;
}

export function DetailsDrawer({
  packageId,
  onClose,
  onOpenPackage,
  onDelete,
  onExport,
  gameId,
  onToast,
  onGroupsChanged,
  onOpenCharacter,
  onOpenClothing,
}: DetailsDrawerProps) {
  const [detail, setDetail] = useState<PackageDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>("overview");
  const tabsRef = useRef<HTMLDivElement>(null);
  const [tabsOverflow, setTabsOverflow] = useState({ left: false, right: false });

  const syncTabOverflow = useCallback(() => {
    const element = tabsRef.current;
    if (!element) return;
    setTabsOverflow({
      left: element.scrollLeft > 4,
      right: element.scrollLeft + element.clientWidth < element.scrollWidth - 4,
    });
  }, []);

  useEffect(() => {
    const element = tabsRef.current;
    if (!element) return;
    syncTabOverflow();
    const observer = new ResizeObserver(syncTabOverflow);
    observer.observe(element);
    return () => observer.disconnect();
  }, [syncTabOverflow]);

  // 标签较多时可横向滚动（不显示滚动条），切换后把当前标签滚入可视区域。
  useEffect(() => {
    tabsRef.current
      ?.querySelector("button.active")
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
    syncTabOverflow();
  }, [tab, syncTabOverflow]);

  const scrollTabs = useCallback((direction: -1 | 1) => {
    tabsRef.current?.scrollBy({ left: direction * 180, behavior: "smooth" });
  }, []);
  const [thumb, setThumb] = useState<string | null>(null);
  const [tagDraft, setTagDraft] = useState("");
  const [tagBusy, setTagBusy] = useState(false);
  const [aiBusy, setAiBusy] = useState(false);
  const [groupOptions, setGroupOptions] = useState<PackageGroup[]>([]);
  const [memberGroupIds, setMemberGroupIds] = useState<Set<string>>(() => new Set());
  const [groupsLoading, setGroupsLoading] = useState(false);
  const [groupBusy, setGroupBusy] = useState<string | null>(null);
  const [people, setPeople] = useState<CharacterSummary[] | null>(null);
  const [peopleError, setPeopleError] = useState<string | null>(null);
  const [peopleLoading, setPeopleLoading] = useState(false);
  const [peopleAttempted, setPeopleAttempted] = useState(false);
  const [clothing, setClothing] = useState<ClothingSummary[] | null>(null);
  const [clothingError, setClothingError] = useState<string | null>(null);
  const [clothingLoading, setClothingLoading] = useState(false);
  const [clothingAttempted, setClothingAttempted] = useState(false);

  const loadDetail = useCallback(async () => {
    const data = await api.getPackage(packageId);
    setDetail(data);
  }, [packageId]);

  useEffect(() => {
    let alive = true;
    setDetail(null);
    setError(null);
    setTab("overview");
    setThumb(null);
    setTagDraft("");
    setPeople(null);
    setPeopleError(null);
    setPeopleAttempted(false);
    setPeopleLoading(false);
    setClothing(null);
    setClothingError(null);
    setClothingAttempted(false);
    setClothingLoading(false);
    api
      .getPackage(packageId)
      .then((data) => {
        if (alive) setDetail(data);
      })
      .catch((cause) => {
        if (alive) setError(String(cause));
      });
    loadThumbnail(packageId).then((url) => {
      if (alive) setThumb(url);
    });
    return () => {
      alive = false;
    };
  }, [packageId]);

  // 单包 AI 分析完成后自动刷新标签（全局任务共用同一完成事件）。
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    onAiTagComplete(() => {
      if (disposed) return;
      setAiBusy(false);
      void loadDetail().catch(() => {});
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [loadDetail]);

  // 分组页签：列出全部待选分组，并高亮本包已加入的分组。
  useEffect(() => {
    let alive = true;
    setGroupOptions([]);
    setMemberGroupIds(new Set());
    setGroupBusy(null);
    if (!gameId) {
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

  const loadPeople = useCallback(
    async (refresh = false) => {
      if (!gameId) return;
      setPeopleAttempted(true);
      setPeopleLoading(true);
      setPeopleError(null);
      try {
        setPeople(await api.charactersForPackage(packageId, refresh));
      } catch (cause) {
        setPeopleError(String(cause));
      } finally {
        setPeopleLoading(false);
      }
    },
    [gameId, packageId],
  );

  useEffect(() => {
    if (tab !== "people" || peopleAttempted) return;
    void loadPeople();
  }, [tab, peopleAttempted, loadPeople]);

  const loadClothing = useCallback(
    async (refresh = false) => {
      if (!gameId) return;
      setClothingAttempted(true);
      setClothingLoading(true);
      setClothingError(null);
      try {
        setClothing(await api.clothingForPackage(packageId, refresh));
      } catch (cause) {
        setClothingError(String(cause));
      } finally {
        setClothingLoading(false);
      }
    },
    [gameId, packageId],
  );

  useEffect(() => {
    if (tab !== "clothing" || clothingAttempted) return;
    void loadClothing();
  }, [tab, clothingAttempted, loadClothing]);

  async function togglePackageGroup(group: PackageGroup) {    if (!gameId || groupBusy) return;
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
      onToast?.(joined ? `已从「${group.name}」移出` : `已加入「${group.name}」`, "success");
    } catch (cause) {
      onToast?.(String(cause), "error");
    } finally {
      setGroupBusy(null);
    }
  }

  async function addTags() {
    const parts = tagDraft
      .split(/[,，、\n]/)
      .map((value) => value.trim())
      .filter(Boolean);
    if (parts.length === 0) return;
    setTagBusy(true);
    try {
      await api.tagBulkAdd([packageId], parts.map((name) => ({ name })));
      setTagDraft("");
      await loadDetail();
      onToast?.("标签已添加", "success");
    } catch (cause) {
      onToast?.(String(cause), "error");
    } finally {
      setTagBusy(false);
    }
  }

  async function removeTag(tag: PackageTag) {
    try {
      await api.tagBulkRemove([packageId], [{ category: tag.category, name: tag.name }]);
      await loadDetail();
    } catch (cause) {
      onToast?.(String(cause), "error");
    }
  }

  async function aiAnalyze() {
    if (!gameId) {
      onToast?.("缺少当前游戏信息，无法启动 AI 分析", "error");
      return;
    }
    setAiBusy(true);
    try {
      await api.aiTagStart(gameId, "all", false, true, [packageId], 1);
      onToast?.("正在用 AI 分析此包…");
    } catch (cause) {
      setAiBusy(false);
      onToast?.(String(cause), "error");
    }
  }

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClose]);

  const contentEntries = useMemo(() => {
    if (!detail) return [];
    const summary = Object.entries(detail.contentSummary ?? {}).sort(
      (a, b) => b[1] - a[1],
    );
    return summary;
  }, [detail]);

  const isMissing = detail?.status === "missing";

  return (
    <div className="drawer-backdrop" onMouseDown={onClose}>
      <aside className="drawer" onMouseDown={(event) => event.stopPropagation()}>
        <div className="drawer-head">
          <h2 className="drawer-head-title">包详情</h2>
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
                  <Icon name="package" size={34} />
                </div>
              )}
              <div className="drawer-title">
                <div className="drawer-badges">
                  <span className={`type-badge type-${detail.primaryType || "other"}`}>
                    {typeLabel(detail.primaryType || "other")}
                  </span>
                  {detail.status !== "ok" && (
                    <span className={`status-badge status-${detail.status}`}>
                      {statusLabel(detail.status)}
                    </span>
                  )}
                  {detail.missingDependencyCount > 0 && (
                    <span className="dep-badge inline">
                      <Icon name="alert" size={12} />
                      {detail.missingDependencyCount} 个依赖缺失
                    </span>
                  )}
                </div>
                <h2>{detail.title || detail.packageName}</h2>
                <p className="drawer-sub">
                  {detail.author || "未知作者"} · v{detail.version || "?"}
                </p>
                <p className="drawer-file" title={detail.filePath || detail.fileName}>
                  {detail.filePath || detail.fileName}
                </p>
                {(detail.removedPaths ?? []).length > 0 && (
                  <ul className="drawer-removed-paths">
                    {(detail.removedPaths ?? []).map((path) => (
                      <li key={path} title={path}>
                        {path}
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            </div>

            <div className="drawer-actions">
              <button
                type="button"
                className="btn ghost sm"
                onClick={() => api.openPackageFolder(detail.id)}
                disabled={isMissing}
              >
                <Icon name="folder-open" size={15} />
                打开文件夹
              </button>
              <button
                type="button"
                className="btn ghost sm"
                onClick={() => onExport(detail.id)}
                disabled={isMissing}
              >
                <Icon name="download" size={15} />
                导出
              </button>
              <button
                type="button"
                className="btn danger sm"
                onClick={() => onDelete(detail.id)}
                disabled={isMissing}
              >
                <Icon name="trash" size={15} />
                删除
              </button>
            </div>

            <div className="drawer-tabs-wrap">
              {tabsOverflow.left && (
                <button
                  type="button"
                  className="drawer-tabs-nav prev"
                  onClick={() => scrollTabs(-1)}
                  aria-label="向左查看标签"
                  title="向左查看标签"
                >
                  <Icon name="chevron-left" size={14} />
                </button>
              )}
              <div className="drawer-tabs" ref={tabsRef} onScroll={syncTabOverflow}>
              <button
                type="button"
                className={tab === "overview" ? "active" : ""}
                onClick={() => setTab("overview")}
              >
                概览
              </button>
              <button
                type="button"
                className={tab === "dependencies" ? "active" : ""}
                onClick={() => setTab("dependencies")}
              >
                依赖 <em>{detail.dependencies.length}</em>
              </button>
              <button
                type="button"
                className={tab === "dependents" ? "active" : ""}
                onClick={() => setTab("dependents")}
              >
                被依赖 <em>{detail.reverseDependencies.length}</em>
              </button>
              <button
                type="button"
                className={tab === "contents" ? "active" : ""}
                onClick={() => setTab("contents")}
              >
                内容 <em>{detail.contents.length}</em>
              </button>
              <button
                type="button"
                className={tab === "groups" ? "active" : ""}
                onClick={() => setTab("groups")}
              >
                分组 <em>{memberGroupIds.size}</em>
              </button>
              <button
                type="button"
                className={tab === "people" ? "active" : ""}
                onClick={() => setTab("people")}
              >
                人物 <em>{people ? people.length : "…"}</em>
              </button>
              <button
                type="button"
                className={tab === "clothing" ? "active" : ""}
                onClick={() => setTab("clothing")}
              >
                服装 <em>{clothing ? clothing.length : "…"}</em>
              </button>
              </div>
              {tabsOverflow.right && (
                <button
                  type="button"
                  className="drawer-tabs-nav next"
                  onClick={() => scrollTabs(1)}
                  aria-label="向右查看标签"
                  title="向右查看标签"
                >
                  <Icon name="chevron-right" size={14} />
                </button>
              )}
            </div>

            <div className="drawer-body">
              {tab === "overview" && (
                <>
                  <section className="drawer-section">
                    <div className="drawer-section-head">
                      <h4>标签</h4>
                      <button
                        type="button"
                        className="btn ghost sm"
                        onClick={() => void aiAnalyze()}
                        disabled={aiBusy}
                        title="用大模型分析此包并生成标签"
                      >
                        <Icon name="sparkles" size={13} />
                        {aiBusy ? "分析中…" : "AI 分析"}
                      </button>
                    </div>
                    <div className="drawer-tags">
                      {detail.tags.length === 0 && <em className="hint">暂无标签</em>}
                      {detail.tags.map((tag) => (
                        <span
                          key={tag.id}
                          className={`drawer-tag ${tag.source === "ai" ? "from-ai" : ""}`}
                          style={tag.color ? { borderColor: tag.color, color: tag.color } : undefined}
                        >
                          {tag.category ? `${tag.category}:` : ""}{tag.name}
                          <button
                            type="button"
                            onClick={() => void removeTag(tag)}
                            aria-label={`移除标签 ${tag.name}`}
                          >
                            <Icon name="close" size={11} />
                          </button>
                        </span>
                      ))}
                    </div>
                    <div className="drawer-tag-input">
                      <input
                        value={tagDraft}
                        onChange={(event) => setTagDraft(event.target.value)}
                        onKeyDown={(event) => {
                          if (event.key === "Enter") void addTags();
                        }}
                        placeholder="身材:纤细，人物:美女"
                        spellCheck={false}
                      />
                      <button
                        type="button"
                        className="btn primary sm"
                        onClick={() => void addTags()}
                        disabled={tagBusy}
                      >
                        添加
                      </button>
                    </div>
                    <p className="hint">支持「分类:值」简写，多个标签用逗号分隔；带小圆点的是 AI 生成。</p>
                  </section>

                  {detail.person && (
                    <section className="drawer-section">
                      <h4>人物检测</h4>
                      <div className="chip-row">
                        <span className="chip">
                          人数 <strong>{detail.person.personCount}</strong>
                        </span>
                        {detail.person.maleCount > 0 && (
                          <span className="chip">
                            男 <strong>{detail.person.maleCount}</strong>
                          </span>
                        )}
                        {detail.person.femaleCount > 0 && (
                          <span className="chip">
                            女 <strong>{detail.person.femaleCount}</strong>
                          </span>
                        )}
                        {detail.person.unknownCount > 0 && (
                          <span className="chip">
                            性别未知 <strong>{detail.person.unknownCount}</strong>
                          </span>
                        )}
                      </div>
                      <p className="hint">
                        由 YOLO + MiVOLO v2 本地检测生成，独立于标签，可在资源库按人物属性筛选。
                      </p>
                    </section>
                  )}

                  <section className="drawer-section">
                    <h4>描述</h4>
                    <p className="description">
                      {detail.description || "此包没有提供描述。"}
                    </p>
                  </section>
                  <section className="drawer-section">
                    <h4>文件信息</h4>
                    <dl className="info-grid">
                      <div>
                        <dt>大小</dt>
                        <dd>{formatBytes(detail.sizeBytes)}</dd>
                      </div>
                      <div>
                        <dt>修改时间</dt>
                        <dd>{formatTimestamp(detail.mtime)}</dd>
                      </div>
                      <div>
                        <dt>资源库</dt>
                        <dd>{detail.libraryName || "—"}</dd>
                      </div>
                      <div>
                        <dt>元数据</dt>
                        <dd>{detail.metaStatus === "ok" ? "完整" : detail.metaStatus}</dd>
                      </div>
                      <div className="wide">
                        <dt>相对路径</dt>
                        <dd className="mono">{detail.relPath}</dd>
                      </div>
                      {detail.license && (
                        <div className="wide">
                          <dt>许可</dt>
                          <dd>{detail.license}</dd>
                        </div>
                      )}
                    </dl>
                  </section>
                  {contentEntries.length > 0 && (
                    <section className="drawer-section">
                      <h4>内容构成</h4>
                      <div className="chip-row">
                        {contentEntries.map(([type, count]) => (
                          <span key={type} className="chip">
                            {typeLabel(type)} <strong>{count}</strong>
                          </span>
                        ))}
                      </div>
                    </section>
                  )}
                  {detail.promotionalLink && (
                    <a
                      className="promo-link"
                      href={detail.promotionalLink}
                      target="_blank"
                      rel="noreferrer"
                    >
                      <Icon name="external" size={14} />
                      打开作者发布页
                    </a>
                  )}
                </>
              )}

              {tab === "dependencies" && (
                <section className="drawer-section">
                  {detail.dependencies.length === 0 ? (
                    <p className="empty-hint">此包没有声明依赖。</p>
                  ) : (
                    <ul className="dep-list">
                      {detail.dependencies.map((dep) => (
                        <li key={dep.id} className={dep.missing ? "missing" : ""}>
                          <span className={`dep-dot ${dep.missing ? "bad" : "good"}`} />
                          <div className="dep-main">
                            {dep.resolvedPackageId ? (
                              <button
                                type="button"
                                className="link-btn"
                                onClick={() => onOpenPackage(dep.resolvedPackageId!)}
                              >
                                {dep.resolvedTitle || dep.resolvedFileName}
                              </button>
                            ) : (
                              <span className="dep-unresolved">
                                {dep.depAuthor}.{dep.depPackage}
                              </span>
                            )}
                            <span className="dep-ref mono">{dep.rawRef}</span>
                          </div>
                          <span className={`dep-state ${dep.missing ? "bad" : "good"}`}>
                            {dep.missing ? "缺失" : "已满足"}
                          </span>
                        </li>
                      ))}
                    </ul>
                  )}
                </section>
              )}

              {tab === "dependents" && (
                <section className="drawer-section">
                  {detail.reverseDependencies.length === 0 ? (
                    <p className="empty-hint">没有其他包依赖它，可以单独移除。</p>
                  ) : (
                    <ul className="dep-list">
                      {detail.reverseDependencies.map((dep) => (
                        <li key={dep.packageId}>
                          <span className="dep-dot warn" />
                          <div className="dep-main">
                            <button
                              type="button"
                              className="link-btn"
                              onClick={() => onOpenPackage(dep.packageId)}
                            >
                              {dep.title || dep.fileName}
                            </button>
                            <span className="dep-ref mono">{dep.rawRef}</span>
                          </div>
                        </li>
                      ))}
                    </ul>
                  )}
                </section>
              )}

              {tab === "contents" && (
                <section className="drawer-section">
                  {detail.contents.length === 0 ? (
                    <p className="empty-hint">没有可展示的包内条目。</p>
                  ) : (
                    <ul className="content-list">
                      {detail.contents.map((item) => (
                        <li key={item.id}>
                          <span className="content-type">{typeLabel(item.itemType)}</span>
                          <span className="content-name" title={item.internalPath}>
                            {item.displayName}
                          </span>
                          <span className="content-path mono" title={item.internalPath}>
                            {item.internalPath}
                          </span>
                        </li>
                      ))}
                    </ul>
                  )}
                </section>
              )}
              {tab === "groups" && (
                <section className="drawer-section">
                  <div className="drawer-section-head">
                    <h4>所在分组</h4>
                    <span className="hint">已加入 {memberGroupIds.size} 个分组</span>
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
                        if (!memberGroupIds.has(group.id)) void togglePackageGroup(group);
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
                                void togglePackageGroup(group);
                              }}
                            >
                              {groupBusy === group.id ? "处理中…" : joined ? "移除" : "加入"}
                            </button>
                          </>
                        );
                      }}
                    />
                  )}
                  <p className="hint">
                    只统计本分组的直属成员，不含子分组；加入或移除不会删除包本身。
                  </p>
                </section>
              )}
              {tab === "people" && (
                <section className="drawer-section">
                  <div className="drawer-section-head">
                    <h4>包内人物</h4>
                    {gameId && (
                      <button
                        type="button"
                        className="btn ghost sm"
                        onClick={() => void loadPeople(true)}
                        disabled={peopleLoading}
                      >
                        <Icon name="refresh" size={13} className={peopleLoading ? "spin" : ""} />
                        {peopleLoading ? "解析中…" : "重新解析"}
                      </button>
                    )}
                  </div>
                  {!gameId ? (
                    <p className="empty-hint">缺少游戏信息，无法解析人物。</p>
                  ) : peopleLoading && people === null ? (
                    <p className="muted small">正在解析包内人物…</p>
                  ) : peopleError ? (
                    <>
                      <div className="drawer-error">
                        <Icon name="alert" size={16} />
                        <span>{peopleError}</span>
                      </div>
                      <button
                        type="button"
                        className="btn ghost sm"
                        onClick={() => void loadPeople(true)}
                      >
                        重试
                      </button>
                    </>
                  ) : people && people.length === 0 ? (
                    <p className="empty-hint">
                      没有识别到人物。人物来自外观预设 (.vap)、场景内嵌 Person 与旧版存档。
                    </p>
                  ) : (
                    <ul className="dep-list">
                      {(people ?? []).map((person) => (
                        <li key={person.id}>
                          <span className={`dep-dot ${person.gender === "female" ? "good" : "warn"}`} />
                          <div className="dep-main">
                            {onOpenCharacter ? (
                              <button
                                type="button"
                                className="link-btn"
                                onClick={() => onOpenCharacter(person.id)}
                              >
                                {person.displayName}
                              </button>
                            ) : (
                              <span>{person.displayName}</span>
                            )}
                            <span className="dep-ref mono" title={person.internalPath}>
                              {sourceLabel(person.sourceType)}
                              {person.atomId ? ` · ${person.atomId}` : ""} · {person.internalPath}
                            </span>
                          </div>
                          <span className="dep-state">
                            {genderLabel(person.gender)}
                          </span>
                        </li>
                      ))}
                    </ul>
                  )}
                  <p className="hint">
                    平时只按需解析当前包；全量重建人物索引可在左侧「人物」页执行。
                  </p>
                </section>
              )}
              {tab === "clothing" && (
                <section className="drawer-section">
                  <div className="drawer-section-head">
                    <h4>包内服装</h4>
                    {gameId && (
                      <button
                        type="button"
                        className="btn ghost sm"
                        onClick={() => void loadClothing(true)}
                        disabled={clothingLoading}
                      >
                        <Icon
                          name="refresh"
                          size={13}
                          className={clothingLoading ? "spin" : ""}
                        />
                        {clothingLoading ? "解析中…" : "重新解析"}
                      </button>
                    )}
                  </div>
                  {!gameId ? (
                    <p className="empty-hint">缺少游戏信息，无法解析服装。</p>
                  ) : clothingLoading && clothing === null ? (
                    <p className="muted small">正在解析包内服装…</p>
                  ) : clothingError ? (
                    <>
                      <div className="drawer-error">
                        <Icon name="alert" size={16} />
                        <span>{clothingError}</span>
                      </div>
                      <button
                        type="button"
                        className="btn ghost sm"
                        onClick={() => void loadClothing(true)}
                      >
                        重试
                      </button>
                    </>
                  ) : clothing && clothing.length === 0 ? (
                    <p className="empty-hint">
                      没有识别到服装条目。服装来自包内 Custom/Clothing/**/*.vam 及其 tags 字段。
                    </p>
                  ) : (
                    <ul className="dep-list">
                      {(clothing ?? []).map((item) => (
                        <li key={item.id}>
                          <span
                            className={`dep-dot ${
                              item.missingDependencyCount > 0 ? "bad" : "good"
                            }`}
                          />
                          <div className="dep-main">
                            {onOpenClothing ? (
                              <button
                                type="button"
                                className="link-btn"
                                onClick={() => onOpenClothing(item.id)}
                              >
                                {item.displayName}
                              </button>
                            ) : (
                              <span>{item.displayName}</span>
                            )}
                            <span className="dep-ref mono" title={item.internalPath}>
                              {item.itemType || "Clothing"} ·{" "}
                              {item.creator || item.packageAuthor || "未知作者"} ·{" "}
                              {item.tags.map((tag) => tag.label).join(" / ") || "无标签"}
                            </span>
                          </div>
                          <span className="dep-state">{item.tagCount} 标签</span>
                        </li>
                      ))}
                    </ul>
                  )}
                  <p className="hint">
                    平时只按需解析当前包；全量重建服装索引可在左侧「服装」页执行。
                  </p>
                </section>
              )}
            </div>

            <div className="drawer-foot">
              <Icon name="info" size={13} />
              数据来自本地元数据，未连接任何网络服务
            </div>
          </>
        )}
      </aside>
    </div>
  );
}
