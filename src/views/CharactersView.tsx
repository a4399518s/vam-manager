import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  api,
  onCharacterIndexComplete,
  onCharacterIndexProgress,
} from "../api";
import { CharacterDrawer, genderLabel, sourceLabel } from "../components/CharacterDrawer";
import { ContextMenu, type ContextMenuItem } from "../components/ContextMenu";
import { DetailsDrawer } from "../components/DetailsDrawer";
import { GroupTree } from "../components/GroupTree";
import { Icon } from "../components/Icon";
import { Modal } from "../components/Modal";
import { Select } from "../components/Select";
import type {
  Bootstrap,
  CharacterExportPlan,
  CharacterIndexProgress,
  CharacterSummary,
  PackageGroup,
} from "../types";
import {
  cachedCharacterThumbnail,
  loadCharacterThumbnail,
} from "../thumbnails";

const PAGE_SIZE = 60;

// 外观预设按 VaM 约定以 Preset_ 前缀命名，PresetLoader 只列出 Preset_*.vap。
function presetFileName(name: string) {
  return /^preset_/i.test(name) ? name : `Preset_${name}`;
}

const GENDER_OPTIONS = [
  { value: "", label: "全部性别" },
  { value: "female", label: "女" },
  { value: "male", label: "男" },
  { value: "futa", label: "扶他" },
  { value: "unknown", label: "未知" },
];

const SOURCE_OPTIONS = [
  { value: "", label: "全部来源" },
  { value: "vap", label: "外观预设 (.vap)" },
  { value: "scene", label: "场景人物" },
  { value: "legacy", label: "旧版存档" },
];

interface CharactersViewProps {
  boot: Bootstrap;
  /** 索引完成等外部原因导致的自增版本号，用于触发列表刷新。 */
  version?: number;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

export function CharactersView({ boot, version, onToast }: CharactersViewProps) {
  const gameId = boot.currentGameId!;
  const [searchInput, setSearchInput] = useState("");
  const [search, setSearch] = useState("");
  // 性别默认只看女性；清空筛选也回到该默认值。
  const [gender, setGender] = useState("female");
  const [sourceType, setSourceType] = useState("");
  const [groupFilter, setGroupFilter] = useState("");
  const [groupFilterTreeOpen, setGroupFilterTreeOpen] = useState(false);
  const [items, setItems] = useState<CharacterSummary[]>([]);
  const [total, setTotal] = useState(0);
  const [page, setPage] = useState(1);
  const [loading, setLoading] = useState(true);
  const [refreshToken, setRefreshToken] = useState(0);
  const [progress, setProgress] = useState<CharacterIndexProgress | null>(null);
  const [confirmIndex, setConfirmIndex] = useState(false);
  const [characterId, setCharacterId] = useState<number | null>(null);
  const [detailId, setDetailId] = useState<number | null>(null);
  const [menu, setMenu] = useState<{ item: CharacterSummary; x: number; y: number } | null>(null);
  const [groupModal, setGroupModal] = useState(false);
  const [groupAddPackageIds, setGroupAddPackageIds] = useState<number[]>([]);
  const [groupOptions, setGroupOptions] = useState<PackageGroup[]>([]);
  const [groupTarget, setGroupTarget] = useState("");
  const [newGroupName, setNewGroupName] = useState("");
  const [groupQuery, setGroupQuery] = useState("");
  const [groupBusy, setGroupBusy] = useState(false);
  const [selecting, setSelecting] = useState(false);
  // 选择集合按归属资源包去重：一个人物被选中即其归属包被选中。
  const [selected, setSelected] = useState<Set<number>>(() => new Set());
  const lastSelectIndex = useRef<number | null>(null);
  const [quickGroupId, setQuickGroupId] = useState("");
  const [quickGroupMemberIds, setQuickGroupMemberIds] = useState<Set<number>>(() => new Set());
  const [quickGroupMembersLoading, setQuickGroupMembersLoading] = useState(false);
  const [quickGroupBusyId, setQuickGroupBusyId] = useState<number | null>(null);
  const [quickGroupTreeOpen, setQuickGroupTreeOpen] = useState(false);
  const [groupsLoading, setGroupsLoading] = useState(false);
  const [exportIds, setExportIds] = useState<number[] | null>(null);
  const [exportPlan, setExportPlan] = useState<CharacterExportPlan | null>(null);
  const [exportPlanError, setExportPlanError] = useState<string | null>(null);
  const [exportName, setExportName] = useState("");
  const [exportOverwrite, setExportOverwrite] = useState(false);
  const [exportThumb, setExportThumb] = useState(true);
  const [exportBusy, setExportBusy] = useState(false);
  const [exportGather, setExportGather] = useState(false);

  const groupQueryTrimmed = groupQuery.trim();
  const filteredGroupOptions = useMemo(() => {
    const query = groupQueryTrimmed.toLowerCase();
    if (!query) return groupOptions;
    const byId = new Map(groupOptions.map((group) => [group.id, group]));
    const visible = new Set(
      groupOptions
        .filter((group) => group.name.toLowerCase().includes(query))
        .map((group) => group.id),
    );
    for (const id of [...visible]) {
      let parent = byId.get(id)?.parentId ?? null;
      while (parent && !visible.has(parent)) {
        visible.add(parent);
        parent = byId.get(parent)?.parentId ?? null;
      }
    }
    return groupOptions.filter((group) => visible.has(group.id));
  }, [groupOptions, groupQueryTrimmed]);
  const canCreateGroup =
    groupQueryTrimmed.length > 0 &&
    !groupOptions.some(
      (group) => group.name.toLowerCase() === groupQueryTrimmed.toLowerCase(),
    );

  useEffect(() => {
    const timer = window.setTimeout(() => setSearch(searchInput.trim()), 220);
    return () => window.clearTimeout(timer);
  }, [searchInput]);

  useEffect(() => {
    setPage(1);
  }, [search, gender, sourceType, groupFilter]);

  useEffect(() => {
    let alive = true;
    api
      .characterIndexStatus()
      .then((status) => {
        if (alive && status.running) setProgress(status);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisteners: Array<() => void> = [];
    Promise.all([
      onCharacterIndexProgress((payload) => {
        if (!disposed) setProgress(payload.running ? payload : null);
      }),
      onCharacterIndexComplete((report) => {
        if (disposed) return;
        setProgress(null);
        // 完成提示与列表刷新由 App 统一处理（version 自增会触发重新查询）。
        if (report.processed === 0) {
          onToast("人物索引完成：没有需要解析的资源包", "success");
        }
      }),
    ]).then((list) => {
      if (disposed) list.forEach((unlisten) => unlisten());
      else unlisteners = list;
    });
    return () => {
      disposed = true;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [onToast]);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    api
      .charactersList(
        gameId,
        page,
        PAGE_SIZE,
        search,
        gender,
        null,
        sourceType || undefined,
        groupFilter || undefined,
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
  }, [gameId, page, search, gender, sourceType, groupFilter, refreshToken, version, onToast]);

  useEffect(() => {
    let alive = true;
    setGroupsLoading(true);
    api
      .groupList(gameId)
      .then((list) => {
        if (!alive) return;
        setGroupOptions(list);
        setQuickGroupId((current) =>
          list.some((group) => group.id === current) ? current : "",
        );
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

  useEffect(() => {
    if (!quickGroupId) {
      setQuickGroupMemberIds(new Set());
      setQuickGroupMembersLoading(false);
      return;
    }
    let alive = true;
    setQuickGroupMembersLoading(true);
    // group_packages 只包含该分组的直属包（不含子分组）。
    api
      .groupPackages(quickGroupId)
      .then((packages) => {
        if (!alive) return;
        const ids = new Set(packages.map((pkg) => pkg.id));
        setQuickGroupMemberIds(ids);
        // 快捷分组激活时，勾选状态即分组成员，同步到批量操作集合。
        setSelected(ids);
        lastSelectIndex.current = null;
      })
      .catch((error) => {
        if (alive) {
          setQuickGroupMemberIds(new Set());
          onToast(String(error), "error");
        }
      })
      .finally(() => {
        if (alive) setQuickGroupMembersLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [quickGroupId, refreshToken, onToast]);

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

  const startIndex = useCallback(async () => {
    setConfirmIndex(false);
    try {
      await api.characterIndexStart(gameId);
      onToast("已开始重建人物索引，可随时取消", "success");
    } catch (cause) {
      onToast(String(cause), "error");
    }
  }, [gameId, onToast]);

  const cancelIndex = useCallback(async () => {
    try {
      await api.characterIndexCancel();
      onToast("正在取消人物索引…");
    } catch (cause) {
      onToast(String(cause), "error");
    }
  }, [onToast]);

  const openGroupModal = useCallback(
    async (packageIds: number[]) => {
      if (packageIds.length === 0) return;
      try {
        const list = await api.groupList(gameId);
        setGroupOptions(list);
        setGroupTarget(list[0]?.id ?? "");
        setNewGroupName("");
        setGroupQuery("");
        setGroupAddPackageIds(packageIds);
        setGroupModal(true);
      } catch (cause) {
        onToast(String(cause), "error");
      }
    },
    [gameId, onToast],
  );

  const openExport = useCallback(async (ids: number[]) => {
    if (ids.length === 0) return;
    setExportIds(ids);
    setExportPlan(null);
    setExportPlanError(null);
    setExportName("");
    setExportOverwrite(false);
    setExportThumb(true);
    try {
      const plan = await api.characterExportPlan(ids);
      setExportPlan(plan);
      if (plan.items.length === 1) setExportName(plan.items[0].suggestedFileName);
    } catch (cause) {
      setExportPlanError(String(cause));
    }
  }, []);

  const closeExport = useCallback(() => {
    if (exportBusy) return;
    setExportIds(null);
    setExportPlan(null);
    setExportPlanError(null);
  }, [exportBusy]);

  const runExport = useCallback(async () => {
    if (!exportIds || exportBusy) return;
    setExportBusy(true);
    try {
      const single = exportPlan?.items.length === 1;
      const report = await api.characterExport(
        exportIds,
        exportOverwrite,
        exportThumb,
        single ? exportName.trim() || null : null,
      );
      const parts = [`导出成功 ${report.exported} 个`];
      if (report.failed) parts.push(`失败 ${report.failed} 个`);
      if (report.missingRefs.length) {
        parts.push(`${report.missingRefs.length} 个引用缺来源包（保留原 UID）`);
      }
      onToast(parts.join("，"), report.failed ? "error" : "success");
      setExportIds(null);
      setExportPlan(null);
      setExportPlanError(null);
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setExportBusy(false);
    }
  }, [exportIds, exportBusy, exportPlan, exportOverwrite, exportThumb, exportName, onToast]);

  // 多选导出的选择集合是归属包：导出所选包内的全部人物。
  const openBatchExport = useCallback(async () => {
    if (selected.size === 0 || exportGather) return;
    setExportGather(true);
    try {
      const ids: number[] = [];
      for (const packageId of selected) {
        const characters = await api.ensurePackageCharacters(packageId);
        for (const character of characters) ids.push(character.id);
      }
      if (ids.length === 0) {
        onToast("所选归属包中没有解析到人物", "error");
        return;
      }
      await openExport(ids);
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setExportGather(false);
    }
  }, [selected, exportGather, openExport, onToast]);

  const handleAddToGroup = useCallback(async () => {
    if (groupAddPackageIds.length === 0) return;
    setGroupBusy(true);
    try {
      let groupId = groupTarget;
      const name = newGroupName.trim();
      if (name) groupId = await api.groupCreate(gameId, name, null);
      if (!groupId) {
        onToast("请选择或新建一个分组", "error");
        return;
      }
      const added = await api.groupAddPackages(groupId, groupAddPackageIds);
      onToast(
        groupAddPackageIds.length === 1
          ? added > 0
            ? "已把归属资源包加入分组"
            : "归属资源包已在该分组中"
          : `已加入分组，新增 ${added} 个归属包`,
        "success",
      );
      setGroupModal(false);
      setGroupAddPackageIds([]);
      setSelected(new Set());
      lastSelectIndex.current = null;
      setSelecting(false);
      setRefreshToken((value) => value + 1);
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setGroupBusy(false);
    }
  }, [gameId, groupAddPackageIds, groupTarget, newGroupName, onToast]);

  const quickGroupName = useMemo(
    () => groupOptions.find((group) => group.id === quickGroupId)?.name ?? "当前分组",
    [groupOptions, quickGroupId],
  );

  const groupFilterName = useMemo(
    () => groupOptions.find((group) => group.id === groupFilter)?.name ?? "全部分组",
    [groupOptions, groupFilter],
  );

  // 快捷分组激活时，勾选代表“归属包已在组内”，否则代表普通多选。
  const isItemChecked = (item: CharacterSummary) =>
    quickGroupId ? quickGroupMemberIds.has(item.packageId) : selected.has(item.packageId);

  const toggleQuickGroupMember = useCallback(
    async (packageId: number) => {
      if (!quickGroupId || quickGroupBusyId !== null) return;
      const inGroup = quickGroupMemberIds.has(packageId);
      setQuickGroupBusyId(packageId);
      try {
        if (inGroup) {
          await api.groupRemovePackages(quickGroupId, [packageId]);
          setQuickGroupMemberIds((previous) => {
            const next = new Set(previous);
            next.delete(packageId);
            return next;
          });
          setSelected((previous) => {
            const next = new Set(previous);
            next.delete(packageId);
            return next;
          });
          onToast(`已从「${quickGroupName}」移出归属包`, "success");
        } else {
          await api.groupAddPackages(quickGroupId, [packageId]);
          setQuickGroupMemberIds((previous) => new Set(previous).add(packageId));
          setSelected((previous) => new Set(previous).add(packageId));
          onToast(`已将归属包加入「${quickGroupName}」`, "success");
        }
      } catch (error) {
        onToast(String(error), "error");
      } finally {
        setQuickGroupBusyId(null);
      }
    },
    [quickGroupId, quickGroupBusyId, quickGroupMemberIds, quickGroupName, onToast],
  );

  const toggleGridSelect = useCallback(
    (item: CharacterSummary, shiftKey: boolean) => {
      const currentIndex = items.findIndex((entry) => entry.id === item.id);
      setSelected((previous) => {
        const next = new Set(previous);
        const lastIndex = lastSelectIndex.current;
        if (shiftKey && lastIndex !== null && currentIndex >= 0 && lastIndex !== currentIndex) {
          const [lo, hi] =
            lastIndex < currentIndex ? [lastIndex, currentIndex] : [currentIndex, lastIndex];
          const range = new Set(items.slice(lo, hi + 1).map((entry) => entry.packageId));
          if (next.has(item.packageId)) {
            for (const id of range) next.delete(id);
          } else {
            for (const id of range) next.add(id);
          }
        } else if (next.has(item.packageId)) {
          next.delete(item.packageId);
        } else {
          next.add(item.packageId);
        }
        return next;
      });
      lastSelectIndex.current = currentIndex >= 0 ? currentIndex : null;
    },
    [items],
  );

  const handleCardSelect = useCallback(
    (item: CharacterSummary, shiftKey: boolean) => {
      if (quickGroupId) {
        void toggleQuickGroupMember(item.packageId);
        return;
      }
      toggleGridSelect(item, shiftKey);
    },
    [quickGroupId, toggleQuickGroupMember, toggleGridSelect],
  );

  const toggleSelectMode = useCallback(() => {
    setSelecting((value) => !value);
    setSelected(new Set());
    lastSelectIndex.current = null;
  }, []);

  const selectAllPage = useCallback(() => {
    setSelected((previous) => {
      const next = new Set(previous);
      for (const entry of items) next.add(entry.packageId);
      return next;
    });
  }, [items]);

  const menuItems = useMemo<ContextMenuItem[]>(() => {
    if (!menu) return [];
    const item = menu.item;
    return [
      {
        label: "查看人物",
        icon: "user",
        onSelect: () => setCharacterId(item.id),
      },
      {
        label: "打开归属资源包",
        icon: "package",
        onSelect: () => setDetailId(item.packageId),
      },
      {
        label: "将归属包加入分组",
        icon: "folder",
        onSelect: () => void openGroupModal([item.packageId]),
      },
      {
        label: "导出到 VaM 预设",
        icon: "download",
        onSelect: () => void openExport([item.id]),
      },
    ];
  }, [menu, openGroupModal, openExport]);

  // 默认只看女性不算“主动筛选”。
  const hasActiveFilter =
    Boolean(search || sourceType || groupFilter) || gender !== "female";
  const indexing = progress !== null;
  const indexPercent =
    progress && progress.total > 0
      ? Math.min(100, (progress.processed / progress.total) * 100)
      : 0;

  function renderPagination(bottom = false) {
    return (
      <div className={`pagination-bar${bottom ? " bottom" : ""}`}>
        <span className="pagination-info">
          共 {total.toLocaleString("zh-CN")} 个人物 · 第 {page} / {totalPages} 页 ·
          每页 {PAGE_SIZE} 个
        </span>
        <div className="pagination-actions">
          <button type="button" disabled={page <= 1 || loading} onClick={() => setPage(1)}>
            首页
          </button>
          <button type="button" disabled={page <= 1 || loading} onClick={() => setPage(page - 1)}>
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
    <div className="characters-view">
      <div className="page-head">
        <div>
          <span className="eyebrow">人物库</span>
          <h1>人物</h1>
          <p>
            {indexing && progress
              ? `重建索引中：${progress.processed.toLocaleString("zh-CN")} / ${progress.total.toLocaleString("zh-CN")} 个包 · 已发现 ${progress.characters.toLocaleString("zh-CN")} 个人物`
              : `已收录 ${total.toLocaleString("zh-CN")} 个人物，来自外观预设、场景与旧版存档`}
          </p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className={`btn ghost ${selecting ? "toggle-on" : ""}`}
            onClick={toggleSelectMode}
            title="多选模式"
          >
            <Icon name="check" size={16} />
            多选
          </button>
          <button
            type="button"
            className="btn ghost"
            onClick={() => setRefreshToken((value) => value + 1)}
            disabled={loading}
          >
            <Icon name="refresh" size={16} className={loading ? "spin" : ""} />
            刷新
          </button>
          {indexing ? (
            <button type="button" className="btn danger" onClick={() => void cancelIndex()}>
              <Icon name="close" size={16} />
              取消索引
            </button>
          ) : (
            <button
              type="button"
              className="btn primary"
              onClick={() => setConfirmIndex(true)}
            >
              <Icon name="user" size={16} />
              重建人物索引
            </button>
          )}
        </div>
      </div>

      {indexing && (
        <div className="character-progress">
          <div className="character-progress-head">
            <span className="pulse-dot live" />
            <strong>正在解析包含人物的资源包</strong>
            <span className="muted mono" title={progress?.current ?? ""}>
              {progress?.current || "准备中…"}
            </span>
          </div>
          <div className="scan-bar">
            <span style={{ width: `${indexPercent || 3}%` }} />
          </div>
        </div>
      )}

      <div className="filter-bar">
        <div className="search-field">
          <Icon name="search" size={17} />
          <input
            value={searchInput}
            onChange={(event) => setSearchInput(event.target.value)}
            placeholder="搜索人物名、包名、作者…"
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
        <Select ariaLabel="全部性别" value={gender} onChange={setGender} options={GENDER_OPTIONS} />
        <Select
          ariaLabel="全部来源"
          value={sourceType}
          onChange={setSourceType}
          options={SOURCE_OPTIONS}
        />
        <button
          type="button"
          className="ui-select"
          aria-label="按分组筛选"
          aria-haspopup="dialog"
          onClick={() => setGroupFilterTreeOpen(true)}
          title="按分组筛选（仅本组，不含子分组）"
        >
          <span className="ui-select-lead">
            <Icon name="folder" size={15} />
          </span>
          <span className="ui-select-label">{groupFilterName}</span>
          <Icon name="chevron-down" size={14} className="ui-select-caret" />
        </button>
        {(search || gender !== "female" || sourceType || groupFilter) && (
          <button
            type="button"
            className="btn subtle sm"
            onClick={() => {
              setSearchInput("");
              setGender("female");
              setSourceType("");
              setGroupFilter("");
            }}
          >
            清除筛选
          </button>
        )}
      </div>

      {renderPagination()}

      {selecting && (
        <div className="select-bar">
          <div className="select-bar-info">
            <span className="select-count">
              {quickGroupId
                ? `「${quickGroupName}」组内 ${quickGroupMemberIds.size} 个归属包`
                : selected.size > 0
                  ? `已选 ${selected.size} 个归属包`
                  : "点击人物卡片选择归属包"}
            </span>
            <span className="muted">
              {quickGroupId ? "勾选加入，取消勾选移出" : "Shift 点击可连选"}
            </span>
          </div>
          <div className="select-bar-actions">
            {!quickGroupId && (
              <button
                type="button"
                className="btn subtle sm"
                onClick={selectAllPage}
                disabled={loading || items.length === 0}
                title="选择当前页所有人物对应的归属资源包"
              >
                全选本页（{items.length}）
              </button>
            )}
            <button
              type="button"
              className="btn ghost sm"
              disabled={selected.size === 0}
              onClick={() => void openGroupModal([...selected])}
            >
              <Icon name="folder" size={14} />
              加入分组
            </button>
            <button
              type="button"
              className="btn ghost sm"
              disabled={selected.size === 0 || exportGather}
              onClick={() => void openBatchExport()}
              title="导出所选归属包内的全部人物"
            >
              <Icon name="download" size={14} />
              {exportGather ? "正在收集…" : "导出预设"}
            </button>
            <button type="button" className="btn subtle sm" onClick={toggleSelectMode}>
              退出多选
            </button>
          </div>
          <div className="quick-group-row">
            <span className="quick-group-label">
              <Icon name="folder" size={14} />
              快捷分组
            </span>
            {groupsLoading ? (
              <span className="muted">正在加载分组…</span>
            ) : groupOptions.length === 0 ? (
              <span className="muted">还没有分组，请先到「分组」页面创建。</span>
            ) : (
              <div className="quick-group-picker">
                <button
                  type="button"
                  className={`quick-group-chip ${quickGroupId ? "active" : ""}`}
                  onClick={() => setQuickGroupTreeOpen(true)}
                  aria-haspopup="dialog"
                  title="打开分组树选择快捷分组"
                >
                  <Icon name="folder" size={13} />
                  {quickGroupId
                    ? (groupOptions.find((group) => group.id === quickGroupId)?.name ??
                      "选择分组")
                    : "选择分组"}
                  <Icon name="chevron-down" size={12} />
                </button>
                {quickGroupId && (
                  <button
                    type="button"
                    className="btn ghost xs"
                    onClick={() => setQuickGroupId("")}
                    title="清除快捷分组"
                  >
                    清除
                  </button>
                )}
              </div>
            )}
            <span className={`quick-group-hint ${quickGroupId ? "active" : ""}`}>
              {quickGroupBusyId !== null
                ? "正在保存…"
                : quickGroupMembersLoading
                  ? "正在加载组内成员…"
                  : quickGroupId
                    ? `「${quickGroupName}」组内 ${quickGroupMemberIds.size} 个包（仅本组）· 勾选加入，取消勾选移出`
                    : "选择分组后，勾选状态即归属包是否在组内"}
            </span>
          </div>
        </div>
      )}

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
            <Icon name="user" size={26} />
          </span>
          <h3>{hasActiveFilter ? "没有匹配的人物" : "人物库还是空的"}</h3>
          <p>
            {hasActiveFilter
              ? "换个关键词或清除筛选再试（性别默认只看女性，可切换为全部性别）。"
              : "人物从资源包中抽取：外观预设 (.vap)、场景内嵌人物与旧版存档。点击右上角「重建人物索引」开始解析；平时浏览资源包详情时会按需解析单个包。"}
          </p>
          {!hasActiveFilter && !indexing && (
            <button type="button" className="btn primary" onClick={() => setConfirmIndex(true)}>
              <Icon name="user" size={16} />
              重建人物索引
            </button>
          )}
        </div>
      ) : (
        <div className="package-grid library-grid">
          {items.map((item) => (
            <CharacterCard
              key={item.id}
              item={item}
              selecting={selecting}
              selected={isItemChecked(item)}
              onToggleSelect={(shiftKey) => handleCardSelect(item, shiftKey)}
              onOpen={() => setCharacterId(item.id)}
              onMenu={(event) => {
                event.preventDefault();
                if (selecting) return;
                setMenu({ item, x: event.clientX, y: event.clientY });
              }}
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

      {confirmIndex && (
        <Modal
          title="重建人物索引？"
          subtitle="逐个解析包含人物候选的资源包，不修改任何 .var 文件"
          onClose={() => setConfirmIndex(false)}
          footer={
            <>
              <button type="button" className="btn ghost" onClick={() => setConfirmIndex(false)}>
                取消
              </button>
              <button type="button" className="btn primary" onClick={() => void startIndex()}>
                开始索引
              </button>
            </>
          }
        >
          <p>
            会解析数据库中所有包含 <span className="mono">Custom/Atom/Person/Appearance/*.vap</span>、
            <span className="mono">Saves/scene/*.json</span> 与
            <span className="mono"> Saves/Person</span> 存档的资源包。场景包文件可能很大，建议在不用电脑时运行；过程中可随时取消。
          </p>
          <p className="hint">
            平时在资源包详情里打开「人物」页签时，只会按需解析当前这一个包，不会触发全量索引。
          </p>
        </Modal>
      )}

      {groupFilterTreeOpen && (
        <Modal
          title="按分组筛选"
          subtitle="选择分组后只显示归属于该分组直属包的人物（不含子分组）；不会修改分组内容"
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
          {groupOptions.length === 0 ? (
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

      {quickGroupTreeOpen && (
        <Modal
          title="选择快捷分组"
          subtitle="选择后，人物卡片的勾选状态代表其归属包是否已在组内，可随时勾选或取消，改动即时保存"
          onClose={() => setQuickGroupTreeOpen(false)}
          footer={
            <button
              type="button"
              className="btn ghost"
              onClick={() => setQuickGroupTreeOpen(false)}
            >
              取消
            </button>
          }
        >
          {groupOptions.length === 0 ? (
            <p className="muted small">还没有分组。请先到「分组」页面创建分组并加入包。</p>
          ) : (
            <GroupTree
              groups={groupOptions}
              selectedId={quickGroupId || null}
              onSelect={(group) => {
                setQuickGroupId(group.id);
                setQuickGroupTreeOpen(false);
              }}
            />
          )}
        </Modal>
      )}

      {groupModal && (
        <Modal
          title="加入分组"
          subtitle="人物的分组跟随归属资源包：这里会把整个包加入分组"
          onClose={() => setGroupModal(false)}
          footer={
            <>
              <button type="button" className="btn ghost" onClick={() => setGroupModal(false)}>
                取消
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={groupBusy || (!groupTarget && !newGroupName.trim())}
                onClick={() => void handleAddToGroup()}
              >
                {groupBusy ? "处理中…" : "确定"}
              </button>
            </>
          }
        >
          <div className="field">
            <label>选择或新建分组</label>
            <div className="group-combobox">
              <input
                className="group-combobox-input"
                value={groupQuery}
                placeholder="搜索分组，或输入名称后新建"
                maxLength={60}
                onChange={(event) => {
                  setGroupQuery(event.target.value);
                  setNewGroupName("");
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    if (canCreateGroup) setNewGroupName(groupQueryTrimmed);
                  }
                }}
              />
              {canCreateGroup && (
                <button
                  type="button"
                  className={`group-create-option ${newGroupName ? "active" : ""}`}
                  onClick={() => setNewGroupName(groupQueryTrimmed)}
                >
                  <Icon name="plus" size={13} />
                  新建分组「{groupQueryTrimmed}」
                </button>
              )}
              {filteredGroupOptions.length > 0 ? (
                <GroupTree
                  groups={filteredGroupOptions}
                  selectedId={newGroupName ? null : groupTarget}
                  onSelect={(group) => {
                    setGroupTarget(group.id);
                    setNewGroupName("");
                    setGroupQuery("");
                  }}
                />
              ) : canCreateGroup ? null : (
                <p className="muted small">
                  {groupOptions.length === 0 ? "暂无分组，输入名称即可新建" : "没有匹配的分组"}
                </p>
              )}
            </div>
          </div>
        </Modal>
      )}

      {exportIds && (
        <Modal
          title="导出到 VaM 预设（自包含）"
          subtitle="复制人物与全部引用资源到游戏 Custom 目录；不修改任何 .var 文件"
          onClose={closeExport}
          footer={
            <>
              <button
                type="button"
                className="btn ghost"
                onClick={closeExport}
                disabled={exportBusy}
              >
                取消
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={!exportPlan || exportBusy || exportPlan.items.length === 0}
                onClick={() => void runExport()}
              >
                {exportBusy ? "正在导出…" : "开始导出"}
              </button>
            </>
          }
        >
          {exportPlanError ? (
            <div className="form-error">
              <Icon name="alert" size={15} />
              <span>{exportPlanError}</span>
            </div>
          ) : !exportPlan ? (
            <p className="muted small">正在检查引用与命名冲突…</p>
          ) : (
            <>
              <div className="field">
                <label>导出目标</label>
                <p className="mono small">{exportPlan.targetDir}</p>
                <p className="hint">
                  <Icon name="folder" size={12} />
                  引用的头发/服饰/变形/贴图按包内原始路径复制到 {exportPlan.resourceRoot}
                  ，VaM 启动时才能注册；已有同名文件不会覆盖
                </p>
              </div>
              {exportPlan.items.length === 1 && (
                <div className="field">
                  <label>预设文件名</label>
                  <input
                    value={exportName}
                    maxLength={80}
                    spellCheck={false}
                    placeholder={exportPlan.items[0].suggestedFileName}
                    onChange={(event) => setExportName(event.target.value)}
                  />
                  <p className="hint">
                    保存为「{presetFileName(exportName.trim() || exportPlan.items[0].suggestedFileName)}.vap」与同名 .jpg
                    缩略图
                  </p>
                </div>
              )}
              <div className="field">
                <label>人物清单（{exportPlan.items.length}）</label>
                <ul className="content-list">
                  {exportPlan.items.map((item) => (
                    <li key={item.characterId}>
                      <span className="content-type">{sourceLabel(item.sourceType)}</span>
                      <span className="content-name" title={item.displayName}>
                        {item.displayName}
                      </span>
                      <span className="content-path mono" title={item.packageFileName}>
                        {item.packageAuthor} · v{item.packageVersion || "?"} ·{" "}
                        {item.suggestedFileName}.vap
                      </span>
                    </li>
                  ))}
                </ul>
              </div>
              {exportPlan.warnings.length > 0 && (
                <div className="callout warning">
                  <Icon name="alert" size={16} />
                  <div>
                    {exportPlan.warnings.map((text, index) => (
                      <p key={index}>{text}</p>
                    ))}
                  </div>
                </div>
              )}
              <label className="check-row">
                <input
                  type="checkbox"
                  checked={exportOverwrite}
                  onChange={(event) => setExportOverwrite(event.target.checked)}
                />
                <span>覆盖同名文件（默认自动重命名，如「名字 (2).vap」）</span>
              </label>
              <label className="check-row">
                <input
                  type="checkbox"
                  checked={exportThumb}
                  onChange={(event) => setExportThumb(event.target.checked)}
                />
                <span>同时导出 270×270 缩略图（.jpg）</span>
              </label>
              <p className="hint">
                <Icon name="info" size={12} />
                游戏运行中导出后，需重开 Presets 面板或重载场景才能在 Appearance 列表中看到新预设。
              </p>
            </>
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
          onOpenCharacter={(id) => setCharacterId(id)}
        />
      )}

      {characterId !== null && (
        <CharacterDrawer
          characterId={characterId}
          gameId={gameId}
          onClose={() => setCharacterId(null)}
          onOpenPackage={(id) => {
            setCharacterId(null);
            setDetailId(id);
          }}
          onGroupsChanged={() => setRefreshToken((value) => value + 1)}
          onToast={onToast}
          onExport={(id) => void openExport([id])}
        />
      )}
    </div>
  );
}

function CharacterCard({
  item,
  onOpen,
  onMenu,
  selecting = false,
  selected = false,
  onToggleSelect,
}: {
  item: CharacterSummary;
  onOpen: () => void;
  onMenu: (event: React.MouseEvent) => void;
  selecting?: boolean;
  selected?: boolean;
  onToggleSelect?: (shiftKey: boolean) => void;
}) {
  const cardRef = useRef<HTMLButtonElement>(null);
  const [thumb, setThumb] = useState<string | null>(() => cachedCharacterThumbnail(item.id));
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    setThumb(cachedCharacterThumbnail(item.id));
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
    loadCharacterThumbnail(item.id).then((url) => {
      if (alive) setThumb(url);
    });
    return () => {
      alive = false;
    };
  }, [visible, thumb, item.id]);

  return (
    <button
      ref={cardRef}
      type="button"
      className={`package-card character-card ${selected ? "is-selected" : ""}`}
      aria-pressed={selecting ? selected : undefined}
      onClick={(event) => {
        if (selecting && onToggleSelect) {
          onToggleSelect(event.shiftKey);
          return;
        }
        onOpen();
      }}
      onContextMenu={onMenu}
      title={item.internalPath}
    >
      <div className="card-thumb">
        {thumb ? (
          <img src={thumb} alt="" loading="lazy" className="privacy-blur" />
        ) : (
          <div className="thumb-fallback">
            <Icon name="user" size={30} />
          </div>
        )}
        {selecting ? (
          <span className={`select-check ${selected ? "on" : ""}`}>
            {selected && <Icon name="check" size={12} />}
          </span>
        ) : (
          <span className={`type-badge gender-${item.gender}`}>
            {genderLabel(item.gender)}
          </span>
        )}
        <span className="source-badge">{sourceLabel(item.sourceType)}</span>
      </div>
      <div className="card-body">
        <div className="card-title">{item.displayName}</div>
        <div className="card-meta">
          <span className="card-author">{item.packageAuthor || "未知作者"}</span>
          <span>v{item.packageVersion || "?"}</span>
        </div>
        <div className="card-meta character-package" title={item.packageFileName}>
          <Icon name="package" size={11} />
          <span>{item.packageTitle || item.packageFileName}</span>
        </div>
      </div>
    </button>
  );
}
