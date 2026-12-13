import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { api, pickSavePath } from "../api";
import { AiTagBackgroundDialog } from "../components/AiTagBackgroundDialog";
import { CharacterDrawer } from "../components/CharacterDrawer";
import { ContextMenu, type ContextMenuItem } from "../components/ContextMenu";
import { DeleteDialog } from "../components/DeleteDialog";
import { DetailsDrawer } from "../components/DetailsDrawer";
import { DuplicatePackagesDialog } from "../components/DuplicatePackagesDialog";
import { ExportDialog } from "../components/ExportDialog";
import { GroupTree } from "../components/GroupTree";
import { Icon } from "../components/Icon";
import { Modal } from "../components/Modal";
import { PackageCard } from "../components/PackageCard";
import { PersonDetectBackgroundDialog } from "../components/PersonDetectBackgroundDialog";
import { Select } from "../components/Select";
import type {
  Bootstrap,
  DeleteReport,
  DirectoryListing,
  ExportReport,
  LibraryCounts,
  PackageGroup,
  PackageSummary,
  Tag,
} from "../types";
import { TYPE_OPTIONS, formatBytes, statusLabel, typeLabel } from "../utils";

const PAGE_SIZE = 60;

const PERSON_FILTER_OPTIONS = [
  { value: "", label: "全部人物" },
  { value: "has", label: "有人物" },
  { value: "none", label: "无人物" },
  { value: "only_female", label: "仅女性" },
  { value: "female", label: "有女性" },
  { value: "only_male", label: "仅男性" },
  { value: "mixed", label: "男女都有" },
  { value: "multi", label: "两人及以上" },
  { value: "untested", label: "未检测" },
];

type ViewMode = "grid" | "directory";

interface LibraryViewProps {
  boot: Bootstrap;
  scanning: boolean;
  scanVersion: number;
  onScan: () => void;
  onRefreshBootstrap: () => void;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

export function LibraryView({
  boot,
  scanning,
  scanVersion,
  onScan,
  onRefreshBootstrap,
  onToast,
}: LibraryViewProps) {
  const gameId = boot.currentGameId!;
  const [rootId, setRootId] = useState("all");
  const [searchInput, setSearchInput] = useState("");
  const [search, setSearch] = useState("");
  const [primaryType, setPrimaryType] = useState("");
  const [depState, setDepState] = useState("");
  const [status, setStatus] = useState("");
  const [sort, setSort] = useState("name");
  const [direction, setDirection] = useState("asc");
  const [viewMode, setViewMode] = useState<ViewMode>("grid");
  const [dirPrefix, setDirPrefix] = useState("");

  const [items, setItems] = useState<PackageSummary[]>([]);
  const [total, setTotal] = useState(0);
  const [page, setPage] = useState(1);
  const [loading, setLoading] = useState(true);
  const [directory, setDirectory] = useState<DirectoryListing | null>(null);
  const [dirLoading, setDirLoading] = useState(false);

  const [counts, setCounts] = useState<Record<string, LibraryCounts>>({});
  const [detailId, setDetailId] = useState<number | null>(null);
  const [characterId, setCharacterId] = useState<number | null>(null);
  const [deleteIds, setDeleteIds] = useState<number[] | null>(null);
  const [exportIds, setExportIds] = useState<number[] | null>(null);
  const [menu, setMenu] = useState<{ pkg: PackageSummary; x: number; y: number } | null>(null);
  const [selecting, setSelecting] = useState(false);
  const [selected, setSelected] = useState<Set<number>>(() => new Set());
  const [refreshToken, setRefreshToken] = useState(0);
  const [groupModal, setGroupModal] = useState(false);
  const [groupAddIds, setGroupAddIds] = useState<number[]>([]);
  const [groupOptions, setGroupOptions] = useState<PackageGroup[]>([]);
  const [groupTarget, setGroupTarget] = useState("");
  const [newGroupName, setNewGroupName] = useState("");
  const [groupBusy, setGroupBusy] = useState(false);
  const [quickGroupId, setQuickGroupId] = useState("");
  const [quickGroupMemberIds, setQuickGroupMemberIds] = useState<Set<number>>(() => new Set());
  const [quickGroupMembersLoading, setQuickGroupMembersLoading] = useState(false);
  const [quickGroupBusyId, setQuickGroupBusyId] = useState<number | null>(null);
  const [quickGroupTreeOpen, setQuickGroupTreeOpen] = useState(false);
  const [groupsLoading, setGroupsLoading] = useState(false);
  const [missingBusy, setMissingBusy] = useState(false);
  const [exportBusy, setExportBusy] = useState(false);
  const [duplicateOpen, setDuplicateOpen] = useState(false);
  const [bgDetectOpen, setBgDetectOpen] = useState(false);
  const [bgAiOpen, setBgAiOpen] = useState(false);
  const [tagFilter, setTagFilter] = useState("");
  const [personFilter, setPersonFilter] = useState("");
  const [groupFilter, setGroupFilter] = useState("");
  const [groupFilterTreeOpen, setGroupFilterTreeOpen] = useState(false);
  const [tagOptions, setTagOptions] = useState<Tag[]>([]);
  const [bulkTagOpen, setBulkTagOpen] = useState(false);
  const [bulkTagDraft, setBulkTagDraft] = useState("");
  const [bulkTagBusy, setBulkTagBusy] = useState(false);
  const [groupQuery, setGroupQuery] = useState("");

  const groupQueryTrimmed = groupQuery.trim();
  // 搜索时保留命中分组的上级路径，树状结构不被打散。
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

  const lastSelectIndex = useRef<number | null>(null);

  useEffect(() => {
    const timer = window.setTimeout(() => setSearch(searchInput.trim()), 220);
    return () => window.clearTimeout(timer);
  }, [searchInput]);

  const refresh = useCallback(() => {
    setRefreshToken((value) => value + 1);
    onRefreshBootstrap();
  }, [onRefreshBootstrap]);

  useEffect(() => {
    setDirPrefix("");
  }, [rootId, search, primaryType, depState, status, tagFilter, personFilter, groupFilter]);

  useEffect(() => {
    let alive = true;
    Promise.all(
      boot.libraries.map((library) =>
        api.libraryCounts(library.id).catch(() => null),
      ),
    ).then((results) => {
      if (!alive) return;
      const next: Record<string, LibraryCounts> = {};
      for (const result of results) {
        if (result) next[result.rootId] = result;
      }
      setCounts(next);
    });
    return () => {
      alive = false;
    };
  }, [boot.libraries, scanVersion, refreshToken]);

  const baseQuery = useMemo(
    () => ({
      gameId,
      rootId: rootId === "all" ? undefined : rootId,
      search: search || undefined,
      primaryType: primaryType || undefined,
      depState: depState || undefined,
      status: status || "all",
      tagIds: tagFilter.startsWith("id:") ? [Number(tagFilter.slice(3))] : undefined,
      untagged: tagFilter === "untagged" || undefined,
      personState: personFilter || undefined,
      groupId: groupFilter || undefined,
    }),
    [gameId, rootId, search, primaryType, depState, status, tagFilter, personFilter, groupFilter],
  );

  useEffect(() => {
    let alive = true;
    api
      .tagOverview(gameId)
      .then((data) => {
        if (alive) setTagOptions(data.tags);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [gameId, scanVersion, refreshToken]);

  useEffect(() => {
    setSelected(new Set());
    lastSelectIndex.current = null;
    setPage(1);
  }, [baseQuery, sort, direction, viewMode, scanVersion]);

  useEffect(() => {
    if (viewMode !== "grid") return;
    let alive = true;
    setLoading(true);
    api
      .listPackages({
        ...baseQuery,
        sort,
        direction,
        limit: PAGE_SIZE,
        offset: (page - 1) * PAGE_SIZE,
      })
      .then((result) => {
        if (!alive) return;
        setItems(result.items);
        setTotal(result.total);
      })
      .catch((error) => {
        if (!alive) return;
        onToast(String(error), "error");
        setItems([]);
        setTotal(0);
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [baseQuery, sort, direction, viewMode, page, scanVersion, refreshToken, onToast]);

  useEffect(() => {
    if (viewMode !== "directory") return;
    let alive = true;
    setDirLoading(true);
    api
      .browseDirectory({ ...baseQuery, dirPrefix: dirPrefix || undefined })
      .then((listing) => {
        if (alive) setDirectory(listing);
      })
      .catch((error) => {
        if (!alive) return;
        onToast(String(error), "error");
        setDirectory(null);
      })
      .finally(() => {
        if (alive) setDirLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [baseQuery, dirPrefix, viewMode, scanVersion, refreshToken, onToast]);

  const aggregateCounts = useMemo(() => {
    if (rootId !== "all") {
      return counts[rootId] ?? { rootId, dbCount: 0, diskCount: 0 };
    }
    return Object.values(counts).reduce(
      (acc, value) => ({
        rootId: "all",
        dbCount: acc.dbCount + value.dbCount,
        diskCount: acc.diskCount + value.diskCount,
      }),
      { rootId: "all", dbCount: 0, diskCount: 0 },
    );
  }, [counts, rootId]);

  const pendingOnDisk = aggregateCounts.diskCount - aggregateCounts.dbCount;
  const activeFilters =
    Boolean(search) || Boolean(primaryType) || Boolean(depState) || Boolean(status) ||
    Boolean(tagFilter) || Boolean(personFilter) || Boolean(groupFilter);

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

  const tagFilterOptions = useMemo(
    () => [
      { value: "", label: "全部标签" },
      { value: "untagged", label: "未打标签" },
      ...tagOptions.map((tag) => ({
        value: `id:${tag.id}`,
        label: `${tag.category ? `${tag.category}:` : ""}${tag.name} (${tag.packageCount})`,
      })),
    ],
    [tagOptions],
  );

  async function applyBulkTags() {
    const parts = bulkTagDraft
      .split(/[,，、\n]/)
      .map((value) => value.trim())
      .filter(Boolean);
    if (parts.length === 0 || selected.size === 0) return;
    setBulkTagBusy(true);
    try {
      const count = await api.tagBulkAdd([...selected], parts.map((name) => ({ name })));
      onToast(`已为 ${selected.size} 个包添加标签，新增 ${count} 条关联`, "success");
      setBulkTagOpen(false);
      setBulkTagDraft("");
      setSelected(new Set());
      lastSelectIndex.current = null;
      refresh();
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setBulkTagBusy(false);
    }
  }

  async function startAiTagForSelection() {
    const ids = [...selected];
    if (ids.length === 0) return;
    try {
      await api.aiTagStart(gameId, "all", false, false, ids, ids.length);
      onToast(`已开始为 ${ids.length} 个包打标签`);
    } catch (error) {
      onToast(String(error), "error");
    }
  }

  async function startPersonDetectForSelection() {
    const ids = [...selected];
    if (ids.length === 0) return;
    try {
      await api.personDetectStart(gameId, "all", ids, ids.length, true);
      onToast(`已开始检测 ${ids.length} 个包`);
    } catch (error) {
      onToast(String(error), "error");
    }
  }

  function resetFilters() {
    setSearchInput("");
    setPrimaryType("");
    setDepState("");
    setStatus("");
    setTagFilter("");
    setPersonFilter("");
    setGroupFilter("");
  }

  function handleDeleteDone(report: DeleteReport) {
    setDeleteIds(null);
    setDetailId(null);
    setSelected(new Set());
    lastSelectIndex.current = null;
    onToast(
      `已将 ${report.moved} 个包移入垃圾箱（磁盘文件未移动）${report.errors.length ? `，${report.errors.length} 个失败` : ""}`,
      report.errors.length ? "error" : "success",
    );
    refresh();
  }

  function handleExportDone(report: ExportReport) {
    setExportIds(null);
    setDetailId(null);
    onToast(
      `导出完成：复制 ${report.copied}，移动 ${report.moved}，失败 ${report.failed}`,
      report.failed ? "error" : "success",
    );
    refresh();
  }

  const breadcrumb = dirPrefix ? dirPrefix.split("/") : [];

  const openMenu = useCallback((pkg: PackageSummary, x: number, y: number) => {
    setMenu({ pkg, x, y });
  }, []);

  const toggleSelectMode = useCallback(() => {
    setSelecting((value) => !value);
    setSelected(new Set());
    lastSelectIndex.current = null;
  }, []);

  useEffect(() => {
    if (!gameId) return;
    let alive = true;
    setGroupsLoading(true);
    api.groupList(gameId)
      .then((list) => {
        if (!alive) return;
        setGroupOptions(list);
        setQuickGroupId((current) => list.some((group) => group.id === current) ? current : "");
        setGroupFilter((current) => list.some((group) => group.id === current) ? current : "");
      })
      .catch((error) => {
        if (alive) onToast(String(error), "error");
      })
      .finally(() => {
        if (alive) setGroupsLoading(false);
      });
    return () => { alive = false; };
  }, [gameId, onToast, refreshToken]);

  useEffect(() => {
    if (!quickGroupId) {
      setQuickGroupMemberIds(new Set());
      setQuickGroupMembersLoading(false);
      return;
    }
    let alive = true;
    setQuickGroupMembersLoading(true);
    // group_packages 只包含该分组的直属包（不含子分组）。
    api.groupPackages(quickGroupId)
      .then((packages) => {
        if (!alive) return;
        const ids = new Set(packages.map((pkg) => pkg.id));
        setQuickGroupMemberIds(ids);
        // 快捷分组激活时，勾选状态即分组成员，同步到多选集合与批量操作保持一致。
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
    return () => { alive = false; };
  }, [quickGroupId, refreshToken, onToast]);

  const openGroupModal = useCallback(async (packageIds: number[]) => {
    if (!boot.currentGameId || packageIds.length === 0) return;
    try {
      const list = await api.groupList(boot.currentGameId);
      setGroupOptions(list);
      setGroupTarget(list[0]?.id ?? "");
      setNewGroupName("");
      setGroupQuery("");
      setGroupAddIds(packageIds);
      setGroupModal(true);
    } catch (cause) {
      onToast(String(cause), "error");
    }
  }, [boot.currentGameId, onToast]);

  const handleAddToGroup = useCallback(async () => {
    if (!boot.currentGameId || groupAddIds.length === 0) return;
    setGroupBusy(true);
    try {
      let groupId = groupTarget;
      const name = newGroupName.trim();
      if (name) {
        groupId = await api.groupCreate(boot.currentGameId, name, null);
      }
      if (!groupId) {
        onToast("请选择或新建一个分组", "error");
        return;
      }
      const added = await api.groupAddPackages(groupId, groupAddIds);
      onToast(`已加入分组，新增 ${added} 个包`, "success");
      refresh();
      setGroupModal(false);
      setGroupAddIds([]);
      setSelected(new Set());
      lastSelectIndex.current = null;
      setSelecting(false);
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setGroupBusy(false);
    }
  }, [boot.currentGameId, groupAddIds, groupTarget, newGroupName, onToast, refresh]);

  const handleDownloadMissing = useCallback(async () => {
    if (!boot.currentGameId) return;
    setMissingBusy(true);
    try {
      const plan = await api.hubInstallMissingDeps(boot.currentGameId);
      const parts = [`开始下载 ${plan.totalFiles} 个缺失依赖`];
      if (plan.unresolved.length > 0) {
        parts.push(`${plan.unresolved.length} 个依赖无法在 Hub 解析，可导出清单手动补齐`);
      }
      onToast(`${parts.join("，")}…`, plan.unresolved.length > 0 ? "info" : "success");
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setMissingBusy(false);
    }
  }, [boot.currentGameId, onToast]);

  const handleExportMissing = useCallback(async () => {
    if (!boot.currentGameId) return;
    const path = await pickSavePath("缺失依赖清单.csv");
    if (!path) return;
    setExportBusy(true);
    try {
      const count = await api.exportMissingDependencies(boot.currentGameId, path);
      onToast(`已导出 ${count} 条缺失依赖清单`, "success");
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setExportBusy(false);
    }
  }, [boot.currentGameId, onToast]);

  const toggleSelectedPkg = useCallback((ids: number[], index: number, shiftKey: boolean) => {
    if (index < 0) return;
    // 必须先同步读取：setSelected 的 updater 是延迟执行的，届时 ref 已指向新下标
    const last = lastSelectIndex.current;
    setSelected((previous) => {
      const next = new Set(previous);
      if (shiftKey && last !== null && last >= 0 && last < ids.length && last !== index) {
        const from = Math.min(last, index);
        const to = Math.max(last, index);
        for (let i = from; i <= to; i += 1) next.add(ids[i]);
      } else if (next.has(ids[index])) {
        next.delete(ids[index]);
      } else {
        next.add(ids[index]);
      }
      return next;
    });
    lastSelectIndex.current = index;
  }, []);

  const toggleGridSelect = useCallback(
    (pkg: PackageSummary, shiftKey: boolean) => {
      const ids = items.map((item) => item.id);
      toggleSelectedPkg(ids, ids.indexOf(pkg.id), shiftKey);
    },
    [items, toggleSelectedPkg],
  );

  const quickGroupName = useMemo(
    () => groupOptions.find((group) => group.id === quickGroupId)?.name ?? "当前分组",
    [groupOptions, quickGroupId],
  );

  const groupFilterName = useMemo(
    () => groupOptions.find((group) => group.id === groupFilter)?.name ?? "全部分组",
    [groupOptions, groupFilter],
  );

  // 快捷分组激活时，勾选代表“已在组内”，否则代表普通多选。
  const isPkgChecked = (id: number) =>
    quickGroupId ? quickGroupMemberIds.has(id) : selected.has(id);

  const toggleQuickGroupMember = useCallback(
    async (pkg: PackageSummary) => {
      if (!quickGroupId || quickGroupBusyId !== null) return;
      const inGroup = quickGroupMemberIds.has(pkg.id);
      setQuickGroupBusyId(pkg.id);
      try {
        if (inGroup) {
          await api.groupRemovePackages(quickGroupId, [pkg.id]);
          setQuickGroupMemberIds((previous) => {
            const next = new Set(previous);
            next.delete(pkg.id);
            return next;
          });
          setSelected((previous) => {
            const next = new Set(previous);
            next.delete(pkg.id);
            return next;
          });
          onToast(`已从「${quickGroupName}」移出`, "success");
        } else {
          await api.groupAddPackages(quickGroupId, [pkg.id]);
          setQuickGroupMemberIds((previous) => new Set(previous).add(pkg.id));
          setSelected((previous) => new Set(previous).add(pkg.id));
          onToast(`已加入「${quickGroupName}」`, "success");
        }
      } catch (error) {
        onToast(String(error), "error");
      } finally {
        setQuickGroupBusyId(null);
      }
    },
    [quickGroupId, quickGroupBusyId, quickGroupMemberIds, quickGroupName, onToast],
  );

  const handleGridSelect = useCallback(
    (pkg: PackageSummary, shiftKey: boolean) => {
      if (quickGroupId) {
        void toggleQuickGroupMember(pkg);
        return;
      }
      toggleGridSelect(pkg, shiftKey);
    },
    [quickGroupId, toggleQuickGroupMember, toggleGridSelect],
  );

  const toggleDirSelect = useCallback(
    (pkg: PackageSummary, shiftKey: boolean) => {
      const ids = directory?.packages.map((item) => item.id) ?? [];
      toggleSelectedPkg(ids, ids.indexOf(pkg.id), shiftKey);
    },
    [directory, toggleSelectedPkg],
  );

  const handleDirSelect = useCallback(
    (pkg: PackageSummary, shiftKey: boolean) => {
      if (quickGroupId) {
        void toggleQuickGroupMember(pkg);
        return;
      }
      toggleDirSelect(pkg, shiftKey);
    },
    [quickGroupId, toggleQuickGroupMember, toggleDirSelect],
  );

  const [selectAllBusy, setSelectAllBusy] = useState(false);

  const selectAllLoaded = useCallback(async () => {
    if (selectAllBusy) return;
    setSelectAllBusy(true);
    try {
      // “全选”指当前筛选条件下的全部结果，而非首屏已加载的 120 个包。
      // 目录视图同样按完整筛选结果选择，避免把“本页/本目录”误当成全库。
      const ids: number[] = [];
      const pageSize = 1000;
      while (true) {
        const page = await api.listPackages({
          ...baseQuery,
          sort,
          direction,
          limit: pageSize,
          offset: ids.length,
        });
        ids.push(...page.items.map((item) => item.id));
        if (page.items.length < pageSize || ids.length >= page.total) break;
      }
      if (ids.length === 0) return;
      setSelected(new Set(ids));
      lastSelectIndex.current = null;
      onToast(`已选择全部 ${ids.length} 个包`, "success");
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setSelectAllBusy(false);
    }
  }, [selectAllBusy, baseQuery, sort, direction, onToast]);

  const menuItems = useMemo<ContextMenuItem[]>(() => {
    if (!menu) return [];
    const pkg = menu.pkg;
    return [
      { label: "打开详情 / 编辑标签", icon: "tag", onSelect: () => setDetailId(pkg.id) },
      {
        label: "加入分组",
        icon: "folder",
        onSelect: () => void openGroupModal([pkg.id]),
      },
      {
        label: "打开文件位置",
        icon: "folder",
        disabled: pkg.status === "missing",
        onSelect: () => {
          api.openPackageFolder(pkg.id).catch((cause) => onToast(String(cause), "error"));
        },
      },
      { label: "导出…", icon: "download", onSelect: () => setExportIds([pkg.id]) },
      { label: "删除包", icon: "trash", danger: true, onSelect: () => setDeleteIds([pkg.id]) },
    ];
  }, [menu, onToast, openGroupModal]);

  // 顶部分页与底部分页复用同一套控件，避免两处状态不一致。
  function renderPagination(bottom = false) {
    return (
      <div className={`pagination-bar${bottom ? " bottom" : ""}`}>
        <span className="pagination-info">
          共 {total.toLocaleString("zh-CN")} 个结果 · 第 {page} / {totalPages} 页 · 每页 {PAGE_SIZE} 个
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
    <div className="library-view">
      <div className="page-head">
        <div>
          <span className="eyebrow">资源库</span>
          <h1>所有内容</h1>
          <p>
            {viewMode === "grid"
              ? `已索引 ${aggregateCounts.dbCount.toLocaleString("zh-CN")} 个包`
              : `目录浏览${dirPrefix ? ` · ${dirPrefix}` : ""}`}
          </p>
        </div>
        <div className="page-actions">
          <div className="segmented" role="group" aria-label="视图模式">
            <button
              type="button"
              className={viewMode === "grid" ? "active" : ""}
              onClick={() => setViewMode("grid")}
              title="网格视图"
            >
              <Icon name="grid" size={16} />
            </button>
            <button
              type="button"
              className={viewMode === "directory" ? "active" : ""}
              onClick={() => setViewMode("directory")}
              title="目录视图"
            >
              <Icon name="list" size={16} />
            </button>
          </div>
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
            onClick={() => setBgDetectOpen(true)}
            title="按包类型批量运行人物检测，可选择是否覆盖已有结果"
          >
            <Icon name="user" size={16} />
            后台检测
          </button>
          <button
            type="button"
            className="btn ghost"
            onClick={() => setBgAiOpen(true)}
            title="按包类型批量运行 AI 打标签，可选择是否覆盖"
          >
            <Icon name="sparkles" size={16} />
            后台打标
          </button>
          <button type="button" className="btn ghost" onClick={refresh} disabled={scanning}>
            <Icon name="refresh" size={16} className={scanning ? "spin" : ""} />
            刷新
          </button>
          <button type="button" className="btn primary" onClick={onScan} disabled={scanning}>
            <Icon name="database" size={16} />
            {scanning ? "扫描中…" : "更新数据库"}
          </button>
        </div>
      </div>

      <div className="library-bar">
        <Select
          className="library-select"
          ariaLabel="资源库"
          value={rootId}
          onChange={setRootId}
          leadIcon={<Icon name="library" size={16} />}
          options={[
            { value: "all", label: "全部资源库" },
            ...boot.libraries.map((library) => ({
              value: library.id,
              label: `${library.path}${library.enabled ? "" : "（已停用）"}`,
            })),
          ]}
        />
        <div className="library-counts">
          <span>
            数据库 <strong>{aggregateCounts.dbCount.toLocaleString("zh-CN")}</strong>
          </span>
          <span>
            磁盘 <strong>{aggregateCounts.diskCount.toLocaleString("zh-CN")}</strong>
          </span>
          {pendingOnDisk > 0 && (
            <span className="count-warn">
              <Icon name="alert" size={12} />
              {pendingOnDisk} 个尚未入库
            </span>
          )}
        </div>
      </div>

      <div className="filter-bar">
        <div className="search-field">
          <Icon name="search" size={17} />
          <input
            value={searchInput}
            onChange={(event) => setSearchInput(event.target.value)}
            placeholder="搜索包名、作者、文件名…"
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
          ariaLabel="全部类型"
          value={primaryType}
          onChange={setPrimaryType}
          options={TYPE_OPTIONS}
        />

        <Select
          ariaLabel="全部标签"
          value={tagFilter}
          onChange={setTagFilter}
          options={tagFilterOptions}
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

        <Select
          ariaLabel="全部人物"
          value={personFilter}
          onChange={setPersonFilter}
          options={PERSON_FILTER_OPTIONS}
        />

        <Select
          ariaLabel="全部依赖"
          value={depState}
          onChange={setDepState}
          options={[
            { value: "", label: "全部依赖" },
            { value: "missing", label: "缺失依赖" },
            { value: "complete", label: "依赖完整" },
            { value: "reverse", label: "被其他包依赖" },
          ]}
        />

        <Select
          ariaLabel="全部状态"
          value={status}
          onChange={setStatus}
          options={[
            { value: "", label: "全部状态" },
            { value: "ok", label: "正常" },
            { value: "missing", label: "已删除" },
            { value: "disabled", label: "已禁用" },
            { value: "corrupt", label: "损坏" },
          ]}
        />

        <div className="sort-group">
          <Select
            ariaLabel="排序"
            value={sort}
            onChange={setSort}
            options={[
              { value: "name", label: "名称" },
              { value: "mtime", label: "修改时间" },
              { value: "size", label: "文件大小" },
              { value: "version", label: "版本" },
            ]}
          />
          <button
            type="button"
            className="icon-btn bordered"
            onClick={() => setDirection(direction === "asc" ? "desc" : "asc")}
            title={direction === "asc" ? "升序" : "降序"}
          >
            <Icon
              name="chevron-down"
              size={15}
              style={{ transform: direction === "asc" ? "rotate(180deg)" : undefined }}
            />
          </button>
        </div>

        <button
          type="button"
          className="btn ghost sm"
          onClick={() => setDuplicateOpen(true)}
          title="检测同一作者 + 包名的多个版本，并清理多余版本"
        >
          <Icon name="package" size={14} />
          重复包
        </button>

        {depState === "missing" && (
          <>
            <button
              type="button"
              className="btn primary sm"
              onClick={() => void handleDownloadMissing()}
              disabled={missingBusy}
              title="汇总当前游戏全部缺失依赖，从 Hub 批量下载"
            >
              <Icon name="download" size={14} />
              {missingBusy ? "准备中…" : "一键下载缺失依赖"}
            </button>
            <button
              type="button"
              className="btn ghost sm"
              onClick={() => void handleExportMissing()}
              disabled={exportBusy}
              title="导出无法自动下载的依赖清单，便于手动补齐"
            >
              <Icon name="list" size={14} />
              {exportBusy ? "导出中…" : "导出缺失清单"}
            </button>
          </>
        )}

        {activeFilters && (
          <button type="button" className="btn subtle sm" onClick={resetFilters}>
            清除筛选
          </button>
        )}
      </div>

      {viewMode === "grid" && renderPagination()}

      {selecting && (
        <div className="select-bar">
          <div className="select-bar-info">
            <span className="select-count">
              {quickGroupId
                ? `「${quickGroupName}」组内 ${quickGroupMemberIds.size} 个包`
                : selected.size > 0
                  ? `已选 ${selected.size} 个包`
                  : "点击卡片选择多个包"}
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
                onClick={() => void selectAllLoaded()}
                disabled={selectAllBusy || loading}
                title="选择当前筛选条件下的全部资源包，不限本页"
              >
                {selectAllBusy ? "正在全选…" : `全选全部${total > 0 ? `（${total.toLocaleString()}）` : ""}`}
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
              disabled={selected.size === 0}
              onClick={() => setBulkTagOpen(true)}
            >
              <Icon name="tag" size={14} />
              批量打标签
            </button>
            <button
              type="button"
              className="btn ghost sm"
              disabled={selected.size === 0}
              onClick={() => void startAiTagForSelection()}
            >
              <Icon name="sparkles" size={14} />
              AI 打标签
            </button>
            <button
              type="button"
              className="btn ghost sm"
              disabled={selected.size === 0}
              onClick={() => void startPersonDetectForSelection()}
            >
              <Icon name="user" size={14} />
              人物检测
            </button>
            <button
              type="button"
              className="btn ghost sm"
              disabled={selected.size === 0}
              onClick={() => setExportIds([...selected])}
            >
              <Icon name="download" size={14} />
              导出所选
            </button>
            <button
              type="button"
              className="btn danger ghost sm"
              disabled={selected.size === 0}
              onClick={() => setDeleteIds([...selected])}
            >
              <Icon name="trash" size={14} />
              删除所选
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
            {groupsLoading ? <span className="muted">正在加载分组…</span> : groupOptions.length === 0 ? (
              <button type="button" className="btn ghost sm" onClick={() => void openGroupModal([...selected])} disabled={selected.size === 0}>
                新建分组
              </button>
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
                    ? (groupOptions.find((group) => group.id === quickGroupId)?.name ?? "选择分组")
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
                    : "选择分组后，勾选状态即是否在组内"}
            </span>
          </div>
        </div>
      )}

      {viewMode === "grid" ? (
        <>
          {loading ? (
            <div className="package-grid library-grid">
              {Array.from({ length: 12 }).map((_, index) => (
                <div key={index} className="card-skeleton">
                  <div className="skeleton thumb" />
                  <div className="skeleton" />
                  <div className="skeleton short" />
                </div>
              ))}
            </div>
          ) : items.length === 0 ? (
            <div className="empty-state">
              <div className="empty-icon">
                <Icon name={activeFilters ? "search" : "package"} size={30} />
              </div>
              <h3>{activeFilters ? "没有匹配的资源包" : "还没有可索引的资源库"}</h3>
              <p>
                {activeFilters
                  ? "换个关键词或清除筛选条件试试。"
                  : "请在「设置 → 资源库位置」中添加你自己的包目录；VaM 本体自带的 AddonPackages 只用于启动时链接，不参与索引。"}
              </p>
              {activeFilters ? (
                <button type="button" className="btn ghost" onClick={resetFilters}>
                  清除筛选
                </button>
              ) : boot.libraries.length > 0 ? (
                <button type="button" className="btn primary" onClick={onScan} disabled={scanning}>
                  <Icon name="database" size={16} />
                  {scanning ? "扫描中…" : "开始扫描"}
                </button>
              ) : null}
            </div>
          ) : (
            <>
              <div className="package-grid library-grid">
                {items.map((pkg) => (
                  <PackageCard
                    key={pkg.id}
                    pkg={pkg}
                    onOpen={setDetailId}
                    onMenu={openMenu}
                    selecting={selecting}
                    selected={isPkgChecked(pkg.id)}
                    onToggleSelect={(pkg, shiftKey) => void handleGridSelect(pkg, shiftKey)}
                  />
                ))}
              </div>
              {renderPagination(true)}
            </>
          )}
        </>
      ) : (
        <div className="directory-view">
          <div className="breadcrumb">
            <button type="button" onClick={() => setDirPrefix("")}>
              <Icon name="library" size={14} />
              {rootId === "all"
                ? "全部资源库"
                : boot.libraries.find((library) => library.id === rootId)?.path ?? "资源库"}
            </button>
            {breadcrumb.map((segment, index) => (
              <span key={`${segment}-${index}`} className="crumb">
                <Icon name="chevron-right" size={12} />
                <button
                  type="button"
                  onClick={() => setDirPrefix(breadcrumb.slice(0, index + 1).join("/"))}
                >
                  {segment}
                </button>
              </span>
            ))}
          </div>

          {dirLoading ? (
            <div className="dir-loading">
              <div className="skeleton" />
              <div className="skeleton" />
              <div className="skeleton short" />
            </div>
          ) : !directory || (directory.directories.length === 0 && directory.packages.length === 0) ? (
            <div className="empty-state compact">
              <div className="empty-icon">
                <Icon name="folder-open" size={28} />
              </div>
              <h3>这个目录没有匹配的包</h3>
              <p>返回上级目录，或调整筛选条件。</p>
            </div>
          ) : (
            <>
              {directory.directories.length > 0 && (
                <div className="dir-grid">
                  {directory.directories.map((entry) => (
                    <button
                      key={entry.path}
                      type="button"
                      className="dir-tile"
                      onClick={() => setDirPrefix(entry.path)}
                    >
                      <Icon name="folder" size={22} />
                      <div>
                        <strong>{entry.name}</strong>
                        <span>{entry.count} 个包</span>
                      </div>
                      <Icon name="chevron-right" size={15} className="dir-arrow" />
                    </button>
                  ))}
                </div>
              )}

              {directory.packages.length > 0 && (
                <div className="table-wrap">
                  <table className="package-table">
                    <thead>
                      <tr>
                        {selecting && <th className="check-col" />}
                        <th>名称</th>
                        <th>类型</th>
                        <th>版本</th>
                        <th>大小</th>
                        <th>依赖</th>
                        <th>状态</th>
                      </tr>
                    </thead>
                    <tbody>
                      {directory.packages.map((pkg) => (
                        <tr
                          key={pkg.id}
                          className={`${pkg.status === "missing" ? "is-missing" : ""} ${
                            isPkgChecked(pkg.id) ? "is-selected" : ""
                          }`}
                          onClick={(event) => {
                            if (selecting) {
                              void handleDirSelect(pkg, event.shiftKey);
                            } else {
                              setDetailId(pkg.id);
                            }
                          }}
                          onContextMenu={(event) => {
                            event.preventDefault();
                            openMenu(pkg, event.clientX, event.clientY);
                          }}
                        >
                          {selecting && (
                            <td className="check-col">
                              <span className={`select-check sm ${isPkgChecked(pkg.id) ? "on" : ""}`}>
                                {isPkgChecked(pkg.id) && <Icon name="check" size={10} />}
                              </span>
                            </td>
                          )}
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
                          <td>
                            {pkg.missingDependencyCount > 0 ? (
                              <span className="text-warn">{pkg.missingDependencyCount} 缺失</span>
                            ) : (
                              <span className="muted">{pkg.dependencyCount}</span>
                            )}
                          </td>
                          <td>
                            {pkg.status === "ok" ? (
                              <span className="muted">正常</span>
                            ) : (
                              <span className={`status-badge inline status-${pkg.status}`}>
                                {statusLabel(pkg.status)}
                              </span>
                            )}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </>
          )}
        </div>
      )}

      {bgDetectOpen && (
        <PersonDetectBackgroundDialog
          gameId={gameId}
          onClose={() => setBgDetectOpen(false)}
          onToast={onToast}
        />
      )}

      {bgAiOpen && (
        <AiTagBackgroundDialog
          gameId={gameId}
          boot={boot}
          onClose={() => setBgAiOpen(false)}
          onToast={onToast}
        />
      )}

      {detailId !== null && (
        <DetailsDrawer
          packageId={detailId}
          onClose={() => setDetailId(null)}
          onOpenPackage={setDetailId}
          onDelete={(packageId) => setDeleteIds([packageId])}
          onExport={(packageId) => setExportIds([packageId])}
          gameId={gameId}
          onToast={onToast}
          onGroupsChanged={() => setRefreshToken((value) => value + 1)}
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
        />
      )}

      {duplicateOpen && (
        <DuplicatePackagesDialog
          gameId={gameId}
          onClose={() => setDuplicateOpen(false)}
          onToast={onToast}
          onMerged={refresh}
          onDelete={(packageIds) => {
            setDuplicateOpen(false);
            setDeleteIds(packageIds);
          }}
        />
      )}

      {deleteIds && (
        <DeleteDialog
          packageIds={deleteIds}
          onClose={() => setDeleteIds(null)}
          onDone={handleDeleteDone}
          onError={(message) => onToast(message, "error")}
        />
      )}

      {exportIds && (
        <ExportDialog
          packageIds={exportIds}
          onClose={() => setExportIds(null)}
          onDone={handleExportDone}
        />
      )}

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
          subtitle="选择分组后只显示该分组的直属包（不含子分组）；不会修改分组内容"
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
          subtitle="选择后，资源卡片的勾选状态代表是否已在组内，可随时勾选或取消，改动即时保存"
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
          <GroupTree
            groups={groupOptions}
            selectedId={quickGroupId}
            onSelect={(group) => {
              setQuickGroupId(group.id);
              setQuickGroupTreeOpen(false);
            }}
          />
        </Modal>
      )}

      {groupModal && (
        <Modal
          title="加入分组"
          subtitle={`将 ${groupAddIds.length} 个包加入分组`}
          onClose={() => setGroupModal(false)}
          footer={
            <>
              <button
                type="button"
                className="btn ghost"
                onClick={() => setGroupModal(false)}
              >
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
              ) : (
                canCreateGroup ? null : (
                  <p className="muted small">
                    {groupOptions.length === 0 ? "暂无分组，输入名称即可新建" : "没有匹配的分组"}
                  </p>
                )
              )}
            </div>
          </div>
        </Modal>
      )}

      {bulkTagOpen && (
        <Modal
          title="批量打标签"
          subtitle={`为选中的 ${selected.size} 个资源包添加标签`}
          onClose={() => setBulkTagOpen(false)}
          footer={
            <>
              <button type="button" className="btn ghost" onClick={() => setBulkTagOpen(false)}>
                取消
              </button>
              <button
                type="button"
                className="btn primary"
                onClick={() => void applyBulkTags()}
                disabled={bulkTagBusy || !bulkTagDraft.trim()}
              >
                {bulkTagBusy ? "添加中…" : "添加标签"}
              </button>
            </>
          }
        >
          <div className="field">
            <label>标签（支持「分类:值」，多个用逗号分隔）</label>
            <input
              value={bulkTagDraft}
              onChange={(event) => setBulkTagDraft(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") void applyBulkTags();
              }}
              placeholder="人物:美女，身材:纤细，场景:卧室"
              autoFocus
            />
          </div>
          <p className="hint">
            例如：<span className="mono">人物:美女，身材:纤细，身材:丰润</span>。同名同分类的标签会自动复用，不会重复创建。
          </p>
        </Modal>
      )}

    </div>
  );
}
