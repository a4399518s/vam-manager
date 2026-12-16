import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { api } from "../api";
import { ClothingDrawer } from "../components/ClothingDrawer";
import { ContextMenu, type ContextMenuItem } from "../components/ContextMenu";
import { DetailsDrawer } from "../components/DetailsDrawer";
import { GroupTree } from "../components/GroupTree";
import { Icon } from "../components/Icon";
import { Modal } from "../components/Modal";
import { Select } from "../components/Select";
import type {
  Bootstrap,
  ClothingSummary,
  ClothingTag,
  ClothingTagOverview,
  PackageGroup,
} from "../types";
import { cachedClothingThumbnail, loadClothingThumbnail } from "../thumbnails";
import { clothingTagText, formatDate } from "../utils";

const PAGE_SIZE = 60;
const TAG_QUERY_LIMIT = 120;

const DEP_OPTIONS = [
  { value: "", label: "依赖" },
  { value: "complete", label: "依赖完整" },
  { value: "missing", label: "依赖缺失" },
];

const TAG_STATE_OPTIONS = [
  { value: "", label: "标签" },
  { value: "tagged", label: "有标签" },
  { value: "untagged", label: "无标签" },
];

const PIN_STATE_OPTIONS = [
  { value: "", label: "固定" },
  { value: "pinned", label: "已固定" },
  { value: "unpinned", label: "未固定" },
];
const TAG_SHEETS = [
  { value: "body", label: "局部标签", hint: "VaM 身体部位", emptyHint: "还没有解析到局部标签", limit: undefined },
  { value: "type", label: "种类标签", hint: "VaM 服装类型", emptyHint: "还没有解析到种类标签", limit: undefined },
  { value: "other", label: "其它标签", hint: "包内自定义标签", emptyHint: "还没有解析到其它标签", limit: TAG_QUERY_LIMIT },
] as const;


interface ClothingViewProps {
  boot: Bootstrap;
  /** 索引完成等外部原因导致的自增版本号，用于触发列表刷新。 */
  version?: number;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

export function ClothingView({ boot, version, onToast }: ClothingViewProps) {
  const gameId = boot.currentGameId!;
  const [searchInput, setSearchInput] = useState("");
  const [search, setSearch] = useState("");
  const [depState, setDepState] = useState("");
  const [tagState, setTagState] = useState("");
  const [pinState, setPinState] = useState("");
  const [sort, setSort] = useState("added");
  const [groupFilter, setGroupFilter] = useState("");
  const [groupFilterTreeOpen, setGroupFilterTreeOpen] = useState(false);
  const [tagKeys, setTagKeys] = useState<Set<string>>(() => new Set());
  const [tagMode, setTagMode] = useState<"any" | "all">("any");
  const [singleFilter, setSingleFilter] = useState(false);
  const [tagQueries, setTagQueries] = useState({ body: "", type: "", other: "" });
  const [tagSheet, setTagSheet] = useState<"body" | "type" | "other">("body");
  const [overview, setOverview] = useState<ClothingTagOverview | null>(null);
  const [overviewLoading, setOverviewLoading] = useState(true);
  const [items, setItems] = useState<ClothingSummary[]>([]);
  const [total, setTotal] = useState(0);
  const [page, setPage] = useState(1);
  const [loading, setLoading] = useState(true);
  const [refreshToken, setRefreshToken] = useState(0);
  const [clothingId, setClothingId] = useState<number | null>(null);
  const [detailId, setDetailId] = useState<number | null>(null);
  const [menu, setMenu] = useState<{ item: ClothingSummary; x: number; y: number } | null>(
    null,
  );
  const [groupOptions, setGroupOptions] = useState<PackageGroup[]>([]);
  const [groupsLoading, setGroupsLoading] = useState(false);

  useEffect(() => {
    const timer = window.setTimeout(() => setSearch(searchInput.trim()), 220);
    return () => window.clearTimeout(timer);
  }, [searchInput]);

  useEffect(() => {
    setPage(1);
  }, [search, depState, tagState, pinState, groupFilter, tagKeys, tagMode, sort]);

  // 校正人物 → 服饰的自动固定关系，让升级前已固定的人物也能带出关联服饰。
  useEffect(() => {
    let alive = true;
    api
      .clothingRefreshAutoPins(gameId)
      .then(() => {
        if (alive) setRefreshToken((value) => value + 1);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [gameId]);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    api
      .clothingList(
        gameId,
        page,
        PAGE_SIZE,
        search,
        "",
        null,
        groupFilter || undefined,
        depState || undefined,
        [...tagKeys],
        tagMode,
        tagState || undefined,
        pinState || undefined,
        sort,
      )
      .then((result) => {
        if (!alive) return;
        setItems(result.items);
        setTotal(result.total);
      })
      .catch((cause) => {
        if (!alive) return;
        onToast(String(cause), "error");
        setItems([]);
        setTotal(0);
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [
    gameId,
    page,
    search,
    groupFilter,
    depState,
    tagState,
    pinState,
    sort,
    tagKeys,
    tagMode,
    refreshToken,
    version,
    onToast,
  ]);

  useEffect(() => {
    let alive = true;
    setOverviewLoading(true);
    api
      .clothingTagOverview(gameId)
      .then((data) => {
        if (alive) setOverview(data);
      })
      .catch(() => {
        if (alive) setOverview(null);
      })
      .finally(() => {
        if (alive) setOverviewLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [gameId, refreshToken, version]);

  useEffect(() => {
    let alive = true;
    setGroupsLoading(true);
    api
      .groupList(gameId)
      .then((list) => {
        if (!alive) return;
        setGroupOptions(list);
        setGroupFilter((current) =>
          list.some((group) => group.id === current) ? current : "",
        );
      })
      .catch((error) => {
        if (alive) onToast(String(error), "error");
      })
      .finally(() => {
        if (alive) setGroupsLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [gameId, refreshToken, onToast]);

  const totalPages = Math.max(1, Math.ceil(total / PAGE_SIZE));
  const pageNumbers = useMemo(() => {
    const maxButtons = 7;
    let start = Math.max(1, page - Math.floor(maxButtons / 2));
    let end = Math.min(totalPages, start + maxButtons - 1);
    start = Math.max(1, end - maxButtons + 1);
    const numbers: number[] = [];
    for (let value = start; value <= end; value += 1) numbers.push(value);
    return numbers;
  }, [page, totalPages]);

  useEffect(() => {
    if (page > totalPages) setPage(totalPages);
  }, [page, totalPages]);

  const toggleTag = useCallback(
    (key: string) => {
      setTagKeys((previous) => {
        if (singleFilter) {
          return previous.has(key) ? new Set() : new Set([key]);
        }
        const next = new Set(previous);
        if (next.has(key)) next.delete(key);
        else next.add(key);
        return next;
      });
    },
    [singleFilter],
  );

  const togglePin = useCallback(
    async (item: ClothingSummary) => {
      const target = !item.pinned;
      setItems((previous) =>
        previous.map((entry) =>
          entry.id === item.id
            ? { ...entry, pinned: target, autoPinned: target ? entry.autoPinned : false }
            : entry,
        ),
      );
      try {
        await api.clothingSetPinned([item.id], target);
      } catch (cause) {
        setItems((previous) =>
          previous.map((entry) =>
            entry.id === item.id
              ? {
                  ...entry,
                  pinned: item.pinned,
                  autoPinned: item.autoPinned,
                }
              : entry,
          ),
        );
        onToast(String(cause), "error");
      }
    },
    [onToast],
  );

  const exportOne = useCallback(
    async (item: ClothingSummary) => {
      try {
        const report = await api.clothingExport(gameId, [item.id]);
        if (report.failed > 0) {
          onToast(report.warnings[0] ?? "同步失败", "error");
        } else {
          onToast(
            `已同步「${item.displayName}」到自定义资源${
              report.warnings[0] ? `。${report.warnings[0]}` : ""
            }`,
            "success",
          );
        }
        setRefreshToken((value) => value + 1);
      } catch (cause) {
        onToast(String(cause), "error");
      }
    },
    [gameId, onToast],
  );

  const tagGroups = useMemo(() => {
    const tags = overview?.tags ?? [];
    return {
      body: tags.filter((tag) => tag.group === "body"),
      type: tags.filter((tag) => tag.group === "type"),
      other: tags.filter((tag) => tag.group === "other"),
    };
  }, [overview]);
  const activeSheet = TAG_SHEETS.find((sheet) => sheet.value === tagSheet) ?? TAG_SHEETS[0];

  const hasActiveFilter =
    Boolean(search || groupFilter || depState || tagState || pinState) ||
    tagKeys.size > 0;

  const menuItems = useMemo<ContextMenuItem[]>(() => {
    if (!menu) return [];
    const item = menu.item;
    return [
      {
        label: "查看服装",
        icon: "shirt",
        onSelect: () => setClothingId(item.id),
      },
      {
        label: item.pinned ? "取消固定服装" : "固定服装",
        icon: "pin",
        onSelect: () => void togglePin(item),
      },
      {
        label: "同步到自定义资源",
        icon: "download",
        onSelect: () => void exportOne(item),
      },
      {
        label: "打开归属资源包",
        icon: "package",
        onSelect: () => setDetailId(item.packageId),
      },
    ];
  }, [menu, togglePin, exportOne]);

  function renderPagination(bottom = false) {
    return (
      <div className={`pagination-bar${bottom ? " bottom" : ""}`}>
        <span className="pagination-info">
          共 {total.toLocaleString("zh-CN")} 件服装 · 第 {page} / {totalPages} 页 ·
          每页 {PAGE_SIZE} 件
        </span>
        <div className="pagination-actions">
          <button type="button" disabled={page <= 1 || loading} onClick={() => setPage(1)}>
            首页
          </button>
          <button
            type="button"
            disabled={page <= 1 || loading}
            onClick={() => setPage(page - 1)}
          >
            上一页
          </button>
          {pageNumbers.map((value) => (
            <button
              key={value}
              type="button"
              className={value === page ? "active" : ""}
              disabled={loading}
              onClick={() => setPage(value)}
            >
              {value}
            </button>
          ))}
          <button
            type="button"
            disabled={page >= totalPages || loading}
            onClick={() => setPage(page + 1)}
          >
            下一页
          </button>
          <button
            type="button"
            disabled={page >= totalPages || loading}
            onClick={() => setPage(totalPages)}
          >
            末页
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="characters-view clothing-view">
      <div className="filter-bar clothing-filter-bar">
        <div className="search-field">
          <Icon name="search" size={17} />
          <input
            value={searchInput}
            onChange={(event) => setSearchInput(event.target.value)}
            placeholder="搜索服装名、包名、作者、UID…"
            spellCheck={false}
          />
          {searchInput && (
            <button
              type="button"
              className="clear-btn"
              onClick={() => setSearchInput("")}
              aria-label="清空搜索"
            >
              <Icon name="close" size={13} />
            </button>
          )}
        </div>
        <Select
          ariaLabel="依赖"
          value={depState}
          onChange={setDepState}
          options={DEP_OPTIONS}
        />
        <Select
          ariaLabel="固定"
          value={pinState}
          onChange={setPinState}
          options={PIN_STATE_OPTIONS}
        />
        <Select
          ariaLabel="标签"
          value={tagState}
          onChange={setTagState}
          options={TAG_STATE_OPTIONS}
        />
        <Select
          ariaLabel="排序"
          value={sort}
          onChange={setSort}
          options={[
            { value: "added", label: "时间" },
            { value: "name", label: "名称" },
          ]}
        />
        <button
          type="button"
          className="ui-select"
          aria-label="按分组筛选"
          aria-haspopup="dialog"
          onClick={() => setGroupFilterTreeOpen(true)}
          title="按分组筛选（仅本组，不含子分组）"
        >
          <span className="ui-select-label">
            {groupOptions.find((group) => group.id === groupFilter)?.name ?? "分组"}
          </span>
          <Icon name="chevron-down" size={14} className="ui-select-caret" />
        </button>
        {hasActiveFilter && (
          <button
            type="button"
            className="btn subtle sm"
            onClick={() => {
              setSearchInput("");
              setGroupFilter("");
              setDepState("");
              setTagState("");
              setPinState("");
              setTagKeys(new Set());
            }}
          >
            清除筛选
          </button>
        )}
      </div>

      <section className="clothing-tag-section">
        <div className="clothing-tag-toolbar">
          <div className="clothing-tag-toolbar-title">
            <Icon name="tag" size={15} />
            <strong>标签筛选</strong>
            <span>标签读取自包内 .vam，与包标签相互独立</span>
          </div>
          <div className="clothing-tag-toolbar-actions">
            <label className="check-row clothing-single-filter">
              <input
                type="checkbox"
                checked={singleFilter}
                onChange={(event) => {
                  const checked = event.target.checked;
                  setSingleFilter(checked);
                  if (checked) {
                    setTagKeys((previous) => new Set([...previous].slice(0, 1)));
                  }
                }}
              />
              <span>只允许单一过滤器</span>
            </label>
            <span className="clothing-tag-mode">
              标签匹配
              <Select
                ariaLabel="标签匹配方式"
                value={tagMode}
                onChange={(value) => setTagMode(value as "any" | "all")}
                options={[
                  { value: "any", label: "任一" },
                  { value: "all", label: "全部" },
                ]}
              />
            </span>
            {tagKeys.size > 0 && (
              <button
                type="button"
                className="btn subtle sm"
                onClick={() => setTagKeys(new Set())}
                title="清除已选标签"
              >
                清除标签（{tagKeys.size}）
              </button>
            )}
          </div>
        </div>

        <div className="clothing-tag-sheet">
          <div className="clothing-tag-tabs" role="tablist" aria-label="标签分组">
            {TAG_SHEETS.map((sheet) => (
              <button
                key={sheet.value}
                type="button"
                role="tab"
                aria-selected={tagSheet === sheet.value}
                className={`clothing-tag-tab ${tagSheet === sheet.value ? "active" : ""}`}
                onClick={() => setTagSheet(sheet.value)}
              >
                {sheet.label}
                <em>{tagGroups[sheet.value].length}</em>
                {[...tagKeys].some((key) =>
                  tagGroups[sheet.value].some((tag) => tag.key === key),
                ) && <span className="clothing-tag-tab-dot" />}
              </button>
            ))}
          </div>
          <TagFilterPanel
            title={activeSheet.label}
            hint={activeSheet.hint}
            group={activeSheet.value}
            tags={tagGroups[activeSheet.value]}
            selected={tagKeys}
            onToggle={toggleTag}
            query={tagQueries[activeSheet.value]}
            onQueryChange={(value) =>
              setTagQueries((prev) => ({ ...prev, [activeSheet.value]: value }))
            }
            loading={overviewLoading}
            emptyHint={activeSheet.emptyHint}
            limit={activeSheet.limit}
          />
        </div>
      </section>

      {renderPagination()}

      {loading && items.length === 0 ? (
        <div className="package-grid library-grid">
          {Array.from({ length: 12 }).map((_, index) => (
            <div key={index} className="package-card skeleton-card">
              <div className="card-thumb skeleton" />
              <div className="card-body">
                <div className="skeleton" />
                <div className="skeleton short" />
              </div>
            </div>
          ))}
        </div>
      ) : items.length === 0 ? (
        <div className="empty-state">
          <span className="empty-icon">
            <Icon name="shirt" size={26} />
          </span>
          <h3>{hasActiveFilter ? "没有匹配的服装" : "服装库还是空的"}</h3>
          <p>
            {hasActiveFilter
              ? "换个关键词或清除筛选再试。标签筛选可切换「任一 / 全部」匹配方式。"
              : "服装从资源包内的 Custom/Clothing/**/*.vam 抽取，标签直接读取包内 tags 字段。点击顶部「后台任务」开始解析；平时浏览资源包详情时会按需解析单个包。"}
          </p>
        </div>
      ) : (
        <div className="package-grid library-grid">
          {items.map((item) => (
            <ClothingCard
              key={item.id}
              item={item}
              onOpen={() => setClothingId(item.id)}
              onMenu={(event) => {
                event.preventDefault();
                setMenu({ item, x: event.clientX, y: event.clientY });
              }}
              onTogglePin={() => void togglePin(item)}
            />
          ))}
        </div>
      )}

      {items.length > 0 && renderPagination(true)}

      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          items={menuItems}
          onClose={() => setMenu(null)}
        />
      )}

      {groupFilterTreeOpen && (
        <Modal
          title="按分组筛选"
          subtitle="选择分组后只显示归属于该分组直属包的服装（不含子分组）；不会修改分组内容"
          onClose={() => setGroupFilterTreeOpen(false)}
          footer={
            <>
              <button
                type="button"
                className="btn ghost"
                disabled={!groupFilter}
                onClick={() => {
                  setGroupFilter("");
                  setGroupFilterTreeOpen(false);
                }}
              >
                清除筛选
              </button>
              <button
                type="button"
                className="btn ghost"
                onClick={() => setGroupFilterTreeOpen(false)}
              >
                取消
              </button>
            </>
          }
        >
          {groupsLoading ? (
            <p className="muted small">正在加载分组…</p>
          ) : groupOptions.length === 0 ? (
            <p className="muted small">还没有分组。请先到「分组」页面创建分组并加入包。</p>
          ) : (
            <GroupTree
              groups={groupOptions}
              selectedId={groupFilter || null}
              onSelect={(group) => {
                setGroupFilter(group.id);
                setGroupFilterTreeOpen(false);
              }}
            />
          )}
        </Modal>
      )}

      {detailId !== null && (
        <DetailsDrawer
          packageId={detailId}
          onClose={() => setDetailId(null)}
          onOpenPackage={setDetailId}
          onDelete={() => onToast("请在资源库页执行删除操作")}
          onExport={() => onToast("请在资源库页执行导出操作")}
          gameId={gameId}
          onToast={onToast}
          onOpenClothing={(id) => {
            setDetailId(null);
            setClothingId(id);
          }}
        />
      )}

      {clothingId !== null && (
        <ClothingDrawer
          clothingId={clothingId}
          gameId={gameId}
          onClose={() => setClothingId(null)}
          onOpenPackage={(id) => {
            setClothingId(null);
            setDetailId(id);
          }}
          onGroupsChanged={() => setRefreshToken((value) => value + 1)}
          onToast={onToast}
        />
      )}
    </div>
  );
}

function TagFilterPanel({
  title,
  hint,
  group,
  tags,
  selected,
  onToggle,
  query,
  onQueryChange,
  loading,
  emptyHint,
  limit,
}: {
  title: string;
  hint: string;
  group: string;
  tags: ClothingTag[];
  selected: Set<string>;
  onToggle: (key: string) => void;
  query: string;
  onQueryChange: (value: string) => void;
  loading: boolean;
  emptyHint: string;
  limit?: number;
}) {
  const queryLower = query.trim().toLowerCase();
  const visible = useMemo(() => {
    const matched = queryLower
      ? tags.filter(
          (tag) =>
            tag.label.toLowerCase().includes(queryLower) ||
            tag.name.toLowerCase().includes(queryLower) ||
            tag.key.toLowerCase().includes(queryLower),
        )
      : tags;
    return limit ? matched.slice(0, limit) : matched;
  }, [tags, queryLower, limit]);

  return (
    <section className={`clothing-tag-panel group-${group}`}>
      <div className="clothing-tag-panel-head">
        <div>
          <strong>{title}</strong>
          <em>{hint}</em>
        </div>
        <span className="clothing-tag-panel-count">{tags.length} 个标签</span>
      </div>
      <input
        className="clothing-tag-search"
        value={query}
        onChange={(event) => onQueryChange(event.target.value)}
        placeholder="搜索标签（支持中文）…"
        spellCheck={false}
      />
      {loading ? (
        <p className="muted small">正在加载标签…</p>
      ) : tags.length === 0 ? (
        <p className="empty-hint">{emptyHint}</p>
      ) : visible.length === 0 ? (
        <p className="empty-hint">没有匹配的标签。</p>
      ) : (
        <div className="clothing-tag-grid">
          {visible.map((tag) => {
            const disabled = tag.count === 0;
            const text = clothingTagText(tag, true);
            return (
              <button
                key={tag.key}
                type="button"
                className={`clothing-tag-btn ${selected.has(tag.key) ? "selected" : ""}`}
                disabled={disabled}
                title={`${text} · ${tag.count} 件服装`}
                onClick={() => onToggle(tag.key)}
              >
                <span>{text}</span>
                <em>{tag.count}</em>
              </button>
            );
          })}
        </div>
      )}
      {limit && tags.length > visible.length && (
        <p className="hint">
          仅显示前 {visible.length} 个标签，使用上方搜索缩小范围。
        </p>
      )}
    </section>
  );
}

function ClothingCard({
  item,
  onOpen,
  onMenu,
  onTogglePin,
}: {
  item: ClothingSummary;
  onOpen: () => void;
  onMenu: (event: React.MouseEvent) => void;
  onTogglePin: () => void;
}) {
  const cardRef = useRef<HTMLButtonElement>(null);
  const [thumb, setThumb] = useState<string | null>(() => cachedClothingThumbnail(item.id));
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    setThumb(cachedClothingThumbnail(item.id));
  }, [item.id]);

  useEffect(() => {
    const node = cardRef.current;
    if (!node || thumb) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setVisible(true);
          observer.disconnect();
        }
      },
      { rootMargin: "240px" },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [thumb, item.id]);

  useEffect(() => {
    if (!visible || thumb) return;
    let alive = true;
    loadClothingThumbnail(item.id).then((url) => {
      if (alive) setThumb(url);
    });
    return () => {
      alive = false;
    };
  }, [visible, thumb, item.id]);

  const shownTags = item.tags.slice(0, 3);
  const moreTags = item.tags.length - shownTags.length;

  return (
    <button
      ref={cardRef}
      type="button"
      className="package-card character-card clothing-card"
      onClick={onOpen}
      onContextMenu={onMenu}
      title={item.internalPath}
    >
      <div className="card-thumb">
        {thumb ? (
          <img src={thumb} alt="" loading="lazy" className="privacy-blur" />
        ) : (
          <div className="thumb-fallback">
            <Icon name="shirt" size={30} />
          </div>
        )}
        {item.syncedFile ? (
          <span className="clothing-synced-badge" title={item.syncedFile}>
            已同步
          </span>
        ) : null}
        <span
          className={`character-dep-badge ${
            item.missingDependencyCount > 0 ? "missing" : "complete"
          }`}
          title={`共 ${item.dependencyCount} 个依赖，缺失 ${item.missingDependencyCount} 个`}
        >
          {item.missingDependencyCount > 0
            ? `缺失 ${item.missingDependencyCount}`
            : "依赖完整"}
        </span>
        {item.tagCount > 0 && (
          <span
            className="clothing-tagcount-badge"
            title={`包内标签 ${item.tagCount} 个`}
          >
            {item.tagCount} 标签
          </span>
        )}
        <span
          role="button"
          tabIndex={0}
          className={`pin-toggle ${item.pinned ? "on" : ""}`}
          aria-pressed={item.pinned}
          title={item.pinned ? "取消固定服装" : "固定服装（可同步到自定义资源）"}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            onTogglePin();
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              event.stopPropagation();
              onTogglePin();
            }
          }}
        >
          <Icon name="pin" size={13} />
        </span>
      </div>
      <div className="card-body">
        <div className="card-title">{item.displayName}</div>
        <div className="card-meta">
          <span className="card-author">
            {item.creator || item.packageAuthor || "未知作者"}
          </span>
          <span>v{item.packageVersion || "?"}</span>
          <span className="card-added" title="入库时间">{formatDate(item.addedAt)}</span>
        </div>
        <div className="card-meta character-package" title={item.packageFileName}>
          <Icon name="package" size={11} />
          <span>{item.packageTitle || item.packageFileName}</span>
        </div>
        {shownTags.length > 0 && (
          <div className="clothing-card-tags">
            {shownTags.map((tag) => (
              <span
                key={tag.key}
                className={`clothing-card-tag group-${tag.group}`}
                title={clothingTagText(tag, true)}
              >
                {clothingTagText(tag, false)}
              </span>
            ))}
            {moreTags > 0 && <span className="clothing-card-tag more">+{moreTags}</span>}
          </div>
        )}
      </div>
    </button>
  );
}
