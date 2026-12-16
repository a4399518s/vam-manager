import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { api } from "../api";
import { CharacterDrawer, genderLabel, sourceLabel } from "../components/CharacterDrawer";
import { ContextMenu, type ContextMenuItem } from "../components/ContextMenu";
import { DetailsDrawer } from "../components/DetailsDrawer";
import { GroupTree } from "../components/GroupTree";
import { Icon } from "../components/Icon";
import { Modal } from "../components/Modal";
import { Select } from "../components/Select";
import { formatDate } from "../utils";
import type {
  Bootstrap,
  CharacterExportPlan,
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
  { value: "", label: "性别" },
  { value: "female", label: "女" },
  { value: "male", label: "男" },
  { value: "futa", label: "扶他" },
  { value: "unknown", label: "未知" },
];

const SOURCE_OPTIONS = [
  { value: "", label: "来源" },
  { value: "vap", label: "外观预设 (.vap)" },
  { value: "scene", label: "场景人物" },
  { value: "legacy", label: "旧版存档" },
];

const DEP_OPTIONS = [
  { value: "", label: "依赖" },
  { value: "complete", label: "依赖完整" },
  { value: "missing", label: "依赖缺失" },
];

const PIN_OPTIONS = [
  { value: "", label: "固定" },
  { value: "pinned", label: "已固定" },
  { value: "unpinned", label: "未固定" },
];

// 警告可能上百条，提示里只展示前几条，避免整屏被遮挡。
function joinWarnings(warnings: string[]): string {
  const head = warnings.slice(0, 3);
  return warnings.length > head.length
    ? `${head.join("；")}；…等 ${warnings.length} 条`
    : head.join("；");
}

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
  const [depState, setDepState] = useState("");
  const [pinState, setPinState] = useState("");
  const [sort, setSort] = useState("added");
  const [groupFilter, setGroupFilter] = useState("");
  const [groupFilterTreeOpen, setGroupFilterTreeOpen] = useState(false);
  const [items, setItems] = useState<CharacterSummary[]>([]);
  const [total, setTotal] = useState(0);
  const [page, setPage] = useState(1);
  const [loading, setLoading] = useState(true);
  const [refreshToken, setRefreshToken] = useState(0);
  const [presetBusy, setPresetBusy] = useState<string | null>(null);
  const [characterId, setCharacterId] = useState<number | null>(null);
  const [detailId, setDetailId] = useState<number | null>(null);
  const [menu, setMenu] = useState<{ item: CharacterSummary; x: number; y: number } | null>(null);
  const [groupModal, setGroupModal] = useState(false);
  const [groupAddPackageIds, setGroupAddPackageIds] = useState<number[]>([]);
  const [groupOptions, setGroupOptions] = useState<PackageGroup[]>([]);
  const [groupMemberCounts, setGroupMemberCounts] = useState<Map<string, number>>(() => new Map());
  const [groupDraft, setGroupDraft] = useState<Map<string, boolean>>(() => new Map());
  const [pendingNewGroups, setPendingNewGroups] = useState<string[]>([]);
  const [groupQuery, setGroupQuery] = useState("");
  const [groupBusy, setGroupBusy] = useState(false);
  const [selecting, setSelecting] = useState(false);
  // 选择集合按归属资源包去重：一个人物被选中即其归属包被选中。
  const [selected, setSelected] = useState<Set<number>>(() => new Set());
  const lastSelectIndex = useRef<number | null>(null);
  const contentRootRef = useRef<HTMLDivElement>(null);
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
    ) &&
    !pendingNewGroups.some((name) => name.toLowerCase() === groupQueryTrimmed.toLowerCase());

  const groupModalTotal = groupAddPackageIds.length;
  const groupCheckedIds = useMemo(() => {
    const checked = new Set<string>();
    if (!groupModal || groupModalTotal === 0) return checked;
    for (const group of groupOptions) {
      const draft = groupDraft.get(group.id);
      if (draft !== undefined) {
        if (draft) checked.add(group.id);
      } else if ((groupMemberCounts.get(group.id) ?? 0) >= groupModalTotal) {
        checked.add(group.id);
      }
    }
    return checked;
  }, [groupModal, groupModalTotal, groupOptions, groupDraft, groupMemberCounts]);

  const groupMixedIds = useMemo(() => {
    const mixed = new Set<string>();
    if (!groupModal || groupModalTotal === 0) return mixed;
    for (const group of groupOptions) {
      if (groupDraft.has(group.id)) continue;
      const count = groupMemberCounts.get(group.id) ?? 0;
      if (count > 0 && count < groupModalTotal) mixed.add(group.id);
    }
    return mixed;
  }, [groupModal, groupModalTotal, groupOptions, groupDraft, groupMemberCounts]);

  useEffect(() => {
    const timer = window.setTimeout(() => setSearch(searchInput.trim()), 220);
    return () => window.clearTimeout(timer);
  }, [searchInput]);

  useEffect(() => {
    setPage(1);
  }, [search, gender, sourceType, groupFilter, depState, sort]);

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
        depState || undefined,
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
    gender,
    sourceType,
    groupFilter,
    depState,
    pinState,
    sort,
    refreshToken,
    version,
    onToast,
  ]);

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

  // 翻页（快捷键或分页按钮）后回到内容区顶部，避免停留在上一页的滚动位置。
  useEffect(() => {
    contentRootRef.current?.closest<HTMLElement>(".content")?.scrollTo({ top: 0 });
  }, [page]);

  // A / D 快捷键翻页；输入框、下拉框或抽屉/弹窗打开时不响应，避免误触。
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target;
      if (
        target instanceof HTMLElement &&
        target.closest("input, textarea, select, .ui-select, [contenteditable='true']")
      ) {
        return;
      }
      if (
        characterId !== null ||
        detailId !== null ||
        groupModal ||
        exportIds !== null
      ) {
        return;
      }
      const key = event.key.toLowerCase();
      if (key === "a" && page > 1 && !loading) {
        event.preventDefault();
        setPage(page - 1);
      } else if (key === "d" && page < totalPages && !loading) {
        event.preventDefault();
        setPage(page + 1);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [page, totalPages, loading, characterId, detailId, groupModal, exportIds]);

  const openGroupModal = useCallback(
    async (packageIds: number[]) => {
      if (packageIds.length === 0) return;
      try {
        const [list, counts] = await Promise.all([
          api.groupList(gameId),
          api.groupMembershipCounts(gameId, packageIds),
        ]);
        setGroupOptions(list);
        setGroupMemberCounts(new Map(counts.map((item) => [item.groupId, item.count])));
        setGroupDraft(new Map());
        setPendingNewGroups([]);
        setGroupQuery("");
        setGroupAddPackageIds(packageIds);
        setGroupModal(true);
      } catch (cause) {
        onToast(String(cause), "error");
      }
    },
    [gameId, onToast],
  );

  const closeGroupModal = useCallback(() => {
    if (groupBusy) return;
    setGroupModal(false);
    setGroupAddPackageIds([]);
  }, [groupBusy]);

  const toggleGroupDraft = useCallback((groupId: string, checked: boolean) => {
    setGroupDraft((previous) => {
      const next = new Map(previous);
      next.set(groupId, checked);
      return next;
    });
  }, []);

  const toggleGroupRow = useCallback(
    (group: PackageGroup) => {
      toggleGroupDraft(group.id, !groupCheckedIds.has(group.id));
    },
    [groupCheckedIds, toggleGroupDraft],
  );

  const addPendingNewGroup = useCallback(() => {
    const name = groupQuery.trim();
    if (!name) return;
    setPendingNewGroups((previous) =>
      previous.some((item) => item.toLowerCase() === name.toLowerCase())
        ? previous
        : [...previous, name],
    );
    setGroupQuery("");
  }, [groupQuery]);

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
      if (report.warnings.length) {
        onToast(joinWarnings(report.warnings), "info");
      }
      setExportIds(null);
      setExportPlan(null);
      setExportPlanError(null);
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setExportBusy(false);
    }
  }, [exportIds, exportBusy, exportPlan, exportOverwrite, exportThumb, exportName, onToast]);

  // 固定预设：单人切换，或多选归属包后批量固定。
  const togglePin = useCallback(
    async (character: CharacterSummary) => {
      const pinned = !character.pinnedPreset;
      setPresetBusy(`pin-${character.id}`);
      try {
        await api.characterSetPinned([character.id], pinned);
        setItems((current) =>
          current.map((item) =>
            item.id === character.id ? { ...item, pinnedPreset: pinned } : item,
          ),
        );
      } catch (cause) {
        onToast(String(cause), "error");
      } finally {
        setPresetBusy(null);
      }
    },
    [onToast],
  );

  const pinSelected = useCallback(
    async (pinned: boolean) => {
      if (selected.size === 0) return;
      setPresetBusy("pin-batch");
      try {
        const ids: number[] = [];
        for (const packageId of selected) {
          const characters = await api.ensurePackageCharacters(packageId);
          for (const character of characters) ids.push(character.id);
        }
        if (ids.length === 0) {
          onToast("所选归属包中没有人物", "error");
          return;
        }
        await api.characterSetPinned(ids, pinned);
        onToast(`${pinned ? "已固定" : "已取消固定"} ${ids.length} 个人物`, "success");
        setRefreshToken((token) => token + 1);
      } catch (cause) {
        onToast(String(cause), "error");
      } finally {
        setPresetBusy(null);
      }
    },
    [selected, onToast],
  );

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
    const targetIds = groupAddPackageIds;
    if (targetIds.length === 0) return;
    const total = targetIds.length;
    const addGroupIds: string[] = [];
    const removeGroupIds: string[] = [];
    for (const group of groupOptions) {
      if (!groupDraft.has(group.id)) continue;
      const checked = Boolean(groupDraft.get(group.id));
      const initialCount = groupMemberCounts.get(group.id) ?? 0;
      if (checked) {
        if (initialCount < total) addGroupIds.push(group.id);
      } else if (initialCount > 0) {
        removeGroupIds.push(group.id);
      }
    }
    const newNames = pendingNewGroups;
    const finish = () => {
      setGroupModal(false);
      setGroupAddPackageIds([]);
      if (!quickGroupId) {
        setSelected(new Set());
        lastSelectIndex.current = null;
        setSelecting(false);
      }
    };
    if (addGroupIds.length === 0 && removeGroupIds.length === 0 && newNames.length === 0) {
      finish();
      return;
    }
    setGroupBusy(true);
    try {
      const report = await api.groupApplyMembership(gameId, targetIds, addGroupIds, removeGroupIds, newNames);
      const parts: string[] = [];
      if (report.createdGroups > 0) parts.push(`新建 ${report.createdGroups} 个分组`);
      if (report.added > 0) parts.push(`加入 ${report.added} 个归属包`);
      if (report.removed > 0) parts.push(`移出 ${report.removed} 个归属包`);
      onToast(
        parts.length > 0 ? `分组已更新：${parts.join("，")}` : "分组未变更",
        parts.length > 0 ? "success" : "info",
      );
      // 只静默刷新分组列表（数量与新建分组），不重新加载当前人物列表。
      api.groupList(gameId).then((list) => setGroupOptions(list)).catch(() => {});
      // 快捷分组激活且改动命中它时，同步本地勾选与批量选择集合。
      if (quickGroupId && (addGroupIds.includes(quickGroupId) || removeGroupIds.includes(quickGroupId))) {
        const add = addGroupIds.includes(quickGroupId);
        const applyTo = (previous: Set<number>) => {
          const next = new Set(previous);
          for (const id of targetIds) {
            if (add) next.add(id);
            else next.delete(id);
          }
          return next;
        };
        setQuickGroupMemberIds(applyTo);
        setSelected(applyTo);
      }
      // 当前按分组筛选且取消了该分组时，列表成员会变化，只需重新拉取人物列表。
      if (groupFilter && removeGroupIds.includes(groupFilter)) {
        const removedPackages = groupMemberCounts.get(groupFilter) ?? 0;
        if (removedPackages > 0) {
          setRefreshToken((value) => value + 1);
        }
      }
      finish();
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setGroupBusy(false);
    }
  }, [
    gameId,
    groupAddPackageIds,
    groupOptions,
    groupDraft,
    groupMemberCounts,
    pendingNewGroups,
    groupFilter,
    quickGroupId,
    onToast,
  ]);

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
      if (!quickGroupId || quickGroupMembersLoading) return;
      const groupId = quickGroupId;
      const inGroup = quickGroupMemberIds.has(packageId);
      // 先本地翻转再后台保存，避免等待返回期间勾选无反馈、看起来像界面卡死。
      const applyLocal = (add: boolean) => {
        setQuickGroupMemberIds((previous) => {
          const next = new Set(previous);
          if (add) next.add(packageId);
          else next.delete(packageId);
          return next;
        });
        setSelected((previous) => {
          const next = new Set(previous);
          if (add) next.add(packageId);
          else next.delete(packageId);
          return next;
        });
      };
      setQuickGroupBusyId(packageId);
      applyLocal(!inGroup);
      try {
        if (inGroup) {
          await api.groupRemovePackages(groupId, [packageId]);
          onToast(`已从「${quickGroupName}」移出归属包`, "success");
        } else {
          await api.groupAddPackages(groupId, [packageId]);
          onToast(`已将归属包加入「${quickGroupName}」`, "success");
        }
      } catch (error) {
        applyLocal(inGroup);
        onToast(String(error), "error");
      } finally {
        setQuickGroupBusyId(null);
      }
    },
    [quickGroupId, quickGroupMembersLoading, quickGroupMemberIds, quickGroupName, onToast],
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
        label: item.pinnedPreset ? "取消固定预设" : "设为固定预设",
        icon: "pin",
        onSelect: () => void togglePin(item),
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
  }, [menu, openGroupModal, openExport, togglePin]);

  // 默认只看女性不算“主动筛选”。
  const hasActiveFilter =
    Boolean(search || sourceType || groupFilter || depState || pinState) ||
    gender !== "female";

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
          <button
            type="button"
            title="上一页（快捷键 A）"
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
            title="下一页（快捷键 D）"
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
    <div className="characters-view" ref={contentRootRef}>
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
        <Select ariaLabel="性别" value={gender} onChange={setGender} options={GENDER_OPTIONS} />
        <Select
          ariaLabel="来源"
          value={sourceType}
          onChange={setSourceType}
          options={SOURCE_OPTIONS}
        />
        <Select
          ariaLabel="依赖"
          value={depState}
          onChange={setDepState}
          options={DEP_OPTIONS}
        />
        <Select
          ariaLabel="固定"
          value={pinState}
          onChange={(value) => {
            setPinState(value);
            setPage(1);
          }}
          options={PIN_OPTIONS}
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
          <span className="ui-select-label">{groupFilterName}</span>
          <Icon name="chevron-down" size={14} className="ui-select-caret" />
        </button>
      </div>

      <div className="action-bar">
        {(search || gender !== "female" || sourceType || groupFilter || depState || pinState) && (
          <button
            type="button"
            className="btn subtle sm"
            onClick={() => {
              setSearchInput("");
              setGender("female");
              setSourceType("");
              setGroupFilter("");
              setDepState("");
              setPinState("");
            }}
          >
            清除筛选
          </button>
        )}
        <div className="filter-actions">
          <button
            type="button"
            className={`btn ghost sm ${selecting ? "toggle-on" : ""}`}
            onClick={toggleSelectMode}
            title="多选模式"
          >
            <Icon name="check" size={15} />
            多选
          </button>
        </div>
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
              disabled={selected.size === 0 || presetBusy !== null}
              onClick={() => void pinSelected(true)}
              title="把所选归属包内的人物标记为固定预设"
            >
              <Icon name="pin" size={14} />
              固定预设
            </button>
            <button
              type="button"
              className="btn ghost sm"
              disabled={selected.size === 0 || presetBusy !== null}
              onClick={() => void pinSelected(false)}
            >
              取消固定
            </button>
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
              : "人物从资源包中抽取：外观预设 (.vap)、场景内嵌人物与旧版存档。点击顶部「后台任务」开始解析；平时浏览资源包详情时会按需解析单个包。"}
          </p>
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
              onTogglePin={() => void togglePin(item)}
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
          subtitle={
            groupAddPackageIds.length === 1
              ? "人物的分组跟随归属资源包：勾选表示归属包已在该分组中，取消勾选将移出"
              : `为 ${groupAddPackageIds.length} 个归属资源包设置分组：已全部加入的显示为勾选，部分加入的显示为半选`
          }
          onClose={closeGroupModal}
          footer={
            <>
              <button type="button" className="btn ghost" disabled={groupBusy} onClick={closeGroupModal}>
                取消
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={groupBusy}
                onClick={() => void handleAddToGroup()}
              >
                {groupBusy ? "处理中…" : "确定"}
              </button>
            </>
          }
        >
          <div className="field">
            <label>勾选要加入的分组</label>
            <div className="group-combobox">
              <input
                className="group-combobox-input"
                value={groupQuery}
                placeholder="搜索分组，或输入名称后新建"
                maxLength={60}
                onChange={(event) => setGroupQuery(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    if (canCreateGroup) addPendingNewGroup();
                  }
                }}
              />
              {canCreateGroup && (
                <button type="button" className="group-create-option" onClick={addPendingNewGroup}>
                  <Icon name="plus" size={13} />
                  新建分组「{groupQueryTrimmed}」
                </button>
              )}
              {pendingNewGroups.length > 0 && (
                <div className="group-tree-box group-new-list">
                  {pendingNewGroups.map((name) => (
                    <div key={name} className="group-tree-row">
                      <span className="group-tree-toggle" />
                      <label className="group-tree-check">
                        <input
                          type="checkbox"
                          checked
                          onChange={() =>
                            setPendingNewGroups((previous) =>
                              previous.filter((item) => item !== name),
                            )
                          }
                        />
                      </label>
                      <Icon name="folder" size={15} className="group-tree-icon" />
                      <span className="group-tree-name" title={name}>
                        {name}
                      </span>
                      <span className="group-new-badge">新建</span>
                    </div>
                  ))}
                </div>
              )}
              {filteredGroupOptions.length > 0 ? (
                <GroupTree
                  groups={filteredGroupOptions}
                  checkedIds={groupCheckedIds}
                  indeterminateIds={groupMixedIds}
                  allowEmptyCheck
                  onToggle={(group, checked) => toggleGroupDraft(group.id, checked)}
                  onSelect={toggleGroupRow}
                />
              ) : canCreateGroup ? null : (
                <p className="muted small">
                  {groupOptions.length === 0 ? "暂无分组，输入名称即可新建" : "没有匹配的分组"}
                </p>
              )}
            </div>
          </div>
          <p className="hint">
            {groupAddPackageIds.length > 1
              ? "半选表示只有部分归属包在该分组中，勾选将全部加入，取消勾选将全部移出；只修改分组关联，不会删除资源包。"
              : "只修改分组关联，不会删除资源包本身。"}
          </p>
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
  onTogglePin,
  selecting = false,
  selected = false,
  onToggleSelect,
}: {
  item: CharacterSummary;
  onOpen: () => void;
  onMenu: (event: React.MouseEvent) => void;
  onTogglePin: () => void;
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
        {item.syncedPreset && (
          <span className="sync-badge" title={`已同步到 VaM：${item.syncedPreset}.vap`}>
            <Icon name="refresh" size={11} />
            同步
          </span>
        )}
        <span
          role="button"
          tabIndex={0}
          className={`pin-toggle ${item.pinnedPreset ? "on" : ""}`}
          aria-pressed={item.pinnedPreset}
          title={item.pinnedPreset ? "取消固定预设" : "设为固定预设（同步预设时导出到 VaM）"}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            onTogglePin();
          }}
          onKeyDown={(event) => {
            if (event.key !== "Enter" && event.key !== " ") return;
            event.preventDefault();
            event.stopPropagation();
            onTogglePin();
          }}
        >
          <Icon name="pin" size={12} />
        </span>
      </div>
      <div className="card-body">
        <div className="card-title">{item.displayName}</div>
        <div className="card-meta">
          <span className="card-author">{item.packageAuthor || "未知作者"}</span>
          <span>v{item.packageVersion || "?"}</span>
          <span className="card-added" title="入库时间">{formatDate(item.addedAt)}</span>
        </div>
        <div className="card-meta character-package" title={item.packageFileName}>
          <Icon name="package" size={11} />
          <span>{item.packageTitle || item.packageFileName}</span>
        </div>
      </div>
    </button>
  );
}
