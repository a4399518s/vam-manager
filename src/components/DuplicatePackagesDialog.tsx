import { useEffect, useMemo, useState } from "react";

import { api } from "../api";
import type { DuplicateGroup, DuplicateKeepPair, DuplicateReport } from "../types";
import { formatBytes, formatDate, statusLabel } from "../utils";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

const PAGE_SIZE = 50;

interface DuplicatePackagesDialogProps {
  gameId: string;
  onClose: () => void;
  onDelete: (packageIds: number[], duplicateKeep: DuplicateKeepPair[]) => void;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
  /** 硬链接合并成功后刷新资源库列表，让被合并的副本立即消失。 */
  onMerged: () => void;
}

function matchesGroup(group: DuplicateGroup, needle: string) {
  if (!needle) return true;
  return (
    `${group.author}.${group.packageName}.${group.version}`.toLowerCase().includes(needle) ||
    group.packages.some((item) => item.fileName.toLowerCase().includes(needle))
  );
}

function slicePage(groups: DuplicateGroup[], page: number) {
  const totalPages = Math.max(1, Math.ceil(groups.length / PAGE_SIZE));
  const currentPage = Math.min(page, totalPages);
  return {
    totalPages,
    currentPage,
    visible: groups.slice((currentPage - 1) * PAGE_SIZE, currentPage * PAGE_SIZE),
  };
}

export function DuplicatePackagesDialog({
  gameId,
  onClose,
  onDelete,
  onToast,
  onMerged,
}: DuplicatePackagesDialogProps) {
  const [report, setReport] = useState<DuplicateReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(1);
  const [similarPage, setSimilarPage] = useState(1);
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const [keepByGroup, setKeepByGroup] = useState<Record<string, number>>({});
  const [reloadKey, setReloadKey] = useState(0);
  const [mergingKey, setMergingKey] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    api
      .findDuplicatePackages(gameId)
      .then((data) => {
        if (!alive) return;
        setReport(data);
        // 完全重复默认勾选；会造成缺失依赖的组和疑似重复默认不勾选，由用户确认。
        setSelected(
          new Set(
            data.groups.filter((group) => !group.risky).map((group) => group.key),
          ),
        );
        setKeepByGroup(
          Object.fromEntries(
            [...data.groups, ...data.similarGroups].map((group) => [
              group.key,
              group.packages[0]?.id ?? 0,
            ]),
          ),
        );
      })
      .catch((cause) => {
        if (alive) setError(String(cause));
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [gameId, reloadKey]);

  const needle = query.trim().toLowerCase();
  const exactGroups = useMemo(
    () => (report ? report.groups.filter((group) => matchesGroup(group, needle)) : []),
    [report, needle],
  );
  const similarGroups = useMemo(
    () => (report ? report.similarGroups.filter((group) => matchesGroup(group, needle)) : []),
    [report, needle],
  );
  const allGroups = useMemo(
    () => (report ? [...report.groups, ...report.similarGroups] : []),
    [report],
  );

  const exactPage = slicePage(exactGroups, page);
  const similarPageData = slicePage(similarGroups, similarPage);

  const selectedGroups = useMemo(
    () => allGroups.filter((group) => selected.has(group.key)),
    [allGroups, selected],
  );

  const selectedIds = useMemo(
    () =>
      selectedGroups.flatMap((group) =>
        group.packages
          .filter((item) => item.id !== keepByGroup[group.key])
          .map((item) => item.id),
      ),
    [selectedGroups, keepByGroup],
  );

  const selectedBytes = useMemo(
    () =>
      selectedGroups
        .flatMap((group) =>
          group.packages.filter((item) => item.id !== keepByGroup[group.key]),
        )
        .reduce((sum, item) => sum + item.sizeBytes, 0),
    [selectedGroups, keepByGroup],
  );

  // 一键移除：逐个副本判断自身被多少包依赖，只移出依赖数为 0 的副本；
  // 被依赖的副本（哪怕当前选为“保留”的是另一个）都会保留。
  const safeRemovalIds = useMemo(
    () =>
      allGroups.flatMap((group) => {
        const counts = new Map(
          group.dependentCounts.map((entry) => [entry.packageId, entry.dependentCount]),
        );
        const zeroDeps = group.packages.filter(
          (pkg) => (counts.get(pkg.id) ?? 0) === 0,
        );
        if (zeroDeps.length === 0) return [];
        if (zeroDeps.length === group.packages.length) {
          // 所有副本都没有依赖，保留当前选择的一个，其余移出。
          const keepId = keepByGroup[group.key] ?? group.packages[0]?.id ?? 0;
          return zeroDeps.filter((pkg) => pkg.id !== keepId).map((pkg) => pkg.id);
        }
        // 存在被依赖的副本：只移出依赖数为 0 的副本。
        return zeroDeps.map((pkg) => pkg.id);
      }),
    [allGroups, keepByGroup],
  );

  // 删除时一并提交「保留包 / 被移除包」配对，供详情页展示灰色路径与文件夹筛选。
  const selectedKeepPairs = useMemo(
    () =>
      selectedGroups.flatMap((group) => {
        const keepId = keepByGroup[group.key] ?? group.packages[0]?.id ?? 0;
        return group.packages
          .filter((item) => item.id !== keepId)
          .map((item) => ({ keptId: keepId, removedId: item.id }));
      }),
    [selectedGroups, keepByGroup],
  );

  const safeRemovalPairs = useMemo(() => {
    const removable = new Set(safeRemovalIds);
    return allGroups.flatMap((group) => {
      const keepId = keepByGroup[group.key] ?? group.packages[0]?.id ?? 0;
      return group.packages
        .filter((item) => removable.has(item.id))
        .map((item) => ({ keptId: keepId, removedId: item.id }));
    });
  }, [allGroups, keepByGroup, safeRemovalIds]);

  function toggleGroup(key: string) {
    setSelected((previous) => {
      const next = new Set(previous);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }

  function toggleAllExact() {
    setSelected((previous) => {
      const next = new Set(previous);
      const allSelected =
        exactGroups.length > 0 && exactGroups.every((group) => next.has(group.key));
      for (const group of exactGroups) {
        if (allSelected) next.delete(group.key);
        else next.add(group.key);
      }
      return next;
    });
  }

  function renderPagination(
    data: { totalPages: number; currentPage: number },
    setter: (value: number) => void,
  ) {
    if (data.totalPages <= 1) return null;
    return (
      <div className="pagination">
        <button
          type="button"
          className="btn ghost sm"
          disabled={data.currentPage <= 1}
          onClick={() => setter(Math.max(1, data.currentPage - 1))}
        >
          上一页
        </button>
        <span>
          {data.currentPage} / {data.totalPages}
        </span>
        <button
          type="button"
          className="btn ghost sm"
          disabled={data.currentPage >= data.totalPages}
          onClick={() => setter(Math.min(data.totalPages, data.currentPage + 1))}
        >
          下一页
        </button>
      </div>
    );
  }

  async function handleHardlinkMerge(group: DuplicateGroup) {
    const keepId = keepByGroup[group.key] ?? group.packages[0]?.id ?? 0;
    const removeIds = group.packages
      .filter((item) => item.id !== keepId)
      .map((item) => item.id);
    if (!keepId || removeIds.length === 0) return;
    const keepSize = group.packages.find((item) => item.id === keepId)?.sizeBytes;
    if (group.packages.some((item) => item.sizeBytes !== keepSize)) {
      onToast("副本文件大小不同，无法硬链接合并；可勾选后移入垃圾箱", "error");
      return;
    }
    setMergingKey(group.key);
    try {
      const result = await api.mergeDuplicateHardlink(gameId, keepId, removeIds);
      if (result.merged > 0) {
        onToast(
          `已硬链接合并 ${result.merged} 个副本，节省 ${formatBytes(result.bytes)}`,
          "success",
        );
      }
      if (result.errors.length > 0) {
        onToast(
          `${result.errors.length} 个副本未能合并：${result.errors[0]}`,
          "error",
        );
      }
      if (result.merged > 0) {
        setReloadKey((value) => value + 1);
        onMerged();
      }
    } catch (cause) {
      onToast(String(cause), "error");
    } finally {
      setMergingKey(null);
    }
  }

  function renderGroup(group: DuplicateGroup) {
    const keepId = keepByGroup[group.key] ?? group.packages[0]?.id ?? 0;
    const keep = group.packages.find((item) => item.id === keepId) ?? group.packages[0];
    const sameSize = group.packages.every(
      (item) => item.sizeBytes === group.packages[0]?.sizeBytes,
    );
    const removals = group.packages.filter((item) => item.id !== keep?.id);
    const reclaimable = removals.reduce((sum, item) => sum + item.sizeBytes, 0);
    const dependentsOf = (packageId: number) =>
      group.dependentCounts.find((item) => item.packageId === packageId)?.dependentCount ?? 0;
    const removalDependents = removals.reduce(
      (sum, item) => sum + dependentsOf(item.id),
      0,
    );

    return (
      <div
        key={group.key}
        className={`duplicate-group ${selected.has(group.key) ? "selected" : ""} ${
          group.risky ? "risky" : ""
        }`}
      >
        <div className="duplicate-group-head">
          <label className="check-row">
            <input
              type="checkbox"
              checked={selected.has(group.key)}
              onChange={() => toggleGroup(group.key)}
            />
            <span className="duplicate-title">
              <strong>
                {group.author}.{group.packageName}
                {group.version ? ` ${group.version}` : ""}
              </strong>
              <em>{group.packages.length} 个副本</em>
              {group.risky && (
                <span className="duplicate-risk" title="移除多余副本后会有包缺少依赖">
                  <Icon name="alert" size={11} />
                  将缺依赖
                </span>
              )}
            </span>
          </label>
          <span className="muted small">
            保留项被 {dependentsOf(keep?.id ?? 0)} 个包依赖 · 移除项被 {removalDependents} 个包依赖 ·{" "}
            {formatBytes(reclaimable)}
          </span>
          <button
            type="button"
            className="btn ghost sm"
            disabled={group.packages.length < 2 || mergingKey !== null || !sameSize}
            title={
              sameSize
                ? "保留所选副本，把其余副本替换为指向它的硬链接：两个文件名都会保留、内容不变，且必须位于同一磁盘分区"
                : "副本文件大小不同，无法硬链接合并；可勾选后移入垃圾箱"
            }
            onClick={() => void handleHardlinkMerge(group)}
          >
            <Icon name="package" size={14} />
            {mergingKey === group.key ? "合并中…" : "硬链接合并"}
          </button>
        </div>
        <div className="duplicate-group-body">
          <span className="duplicate-keep">保留</span>
          <select
            value={keep?.id ?? 0}
            onChange={(event) =>
              setKeepByGroup((previous) => ({
                ...previous,
                [group.key]: Number(event.target.value),
              }))
            }
          >
            {group.packages.map((item) => {
              const dependents = dependentsOf(item.id);
              return (
                <option key={item.id} value={item.id}>
                  {item.fileName}
                  {item.status !== "ok" ? `（${statusLabel(item.status)}）` : ""}
                  {` · 入库 ${formatDate(item.firstSeenAt)}`}
                  {dependents > 0 ? ` · ${dependents} 个包依赖` : ""}
                </option>
              );
            })}
          </select>
          <span className="duplicate-remove-count">移除 {removals.length} 个</span>
        </div>
        <details className="duplicate-details">
          <summary>查看待移除副本</summary>
          <ul>
            {removals.map((item) => {
              const dependents = dependentsOf(item.id);
              return (
                <li key={item.id}>
                  <span title={item.relPath}>{item.fileName}</span>
                  <em>
                    {dependents > 0 ? `${dependents} 个包依赖 · ` : ""}
                    入库 {formatDate(item.firstSeenAt)} · {formatBytes(item.sizeBytes)}
                  </em>
                </li>
              );
            })}
          </ul>
        </details>
      </div>
    );
  }

  return (
    <Modal
      title="清理重复包"
      subtitle="完全重复按作者 + 包名 + 版本识别；大小相同且名称基本一致的包会单独列为疑似重复。标红的组移除后会造成缺失依赖，默认不勾选，请自行确认。每组默认保留入库时间最早的副本，其余移入垃圾箱，不删除磁盘文件（下拉框中可改为保留其他副本）。也可对单组执行「硬链接合并」：保留所选副本，其余副本替换为指向它的硬链接（需同一磁盘分区且内容完全一致）；合并后的副本不再在资源库中显示，仅在启动 VaM / 应用按需链接时以原文件名链接到 AddonPackages 的 link 目录。"
      width={920}
      onClose={onClose}
      footer={
        <>
          <span className="duplicate-footer-summary">
            已选 {selectedIds.length} 个包，约 {formatBytes(selectedBytes)}
          </span>
          <button type="button" className="btn ghost" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="btn danger"
            disabled={loading || !report || selectedIds.length === 0}
            onClick={() => onDelete(selectedIds, selectedKeepPairs)}
          >
            <Icon name="trash" size={16} />
            移到垃圾箱（{selectedIds.length} 个）
          </button>
        </>
      }
    >
      {error && (
        <div className="form-error">
          <Icon name="alert" size={15} /> {error}
        </div>
      )}
      {loading && (
        <>
          <div className="skeleton tall" />
          <p className="hint">
            <Icon name="refresh" size={13} className="spin" />
            正在分析资源库中的重复副本…
          </p>
        </>
      )}
      {!loading && !error && report && (
        <>
          <div className="duplicate-summary">
            <div>
              <strong>{report.groupCount.toLocaleString("zh-CN")}</strong>
              <span>组完全重复</span>
            </div>
            <div>
              <strong>{report.duplicateCount.toLocaleString("zh-CN")}</strong>
              <span>个多余副本</span>
            </div>
            <div>
              <strong>{formatBytes(report.reclaimableBytes)}</strong>
              <span>可释放空间</span>
            </div>
          </div>

          {report.groups.length === 0 && report.similarGroups.length === 0 ? (
            <div className="empty-state">
              <h3>没有发现重复包</h3>
              <p>当前资源库中不存在同版本副本，也没有发现大小相同且名称基本一致的包。</p>
            </div>
          ) : (
            <>
              <div className="duplicate-toolbar">
                <div className="search-field">
                  <Icon name="search" size={16} />
                  <input
                    value={query}
                    onChange={(event) => {
                      setQuery(event.target.value);
                      setPage(1);
                      setSimilarPage(1);
                    }}
                    placeholder="搜索作者、包名、版本或文件名…"
                    spellCheck={false}
                  />
                </div>
                <label className="check-row">
                  <input
                    type="checkbox"
                    checked={
                      exactGroups.length > 0 &&
                      exactGroups.every((group) => selected.has(group.key))
                    }
                    onChange={toggleAllExact}
                  />
                  <span>全选完全重复</span>
                </label>
                <button
                  type="button"
                  className="btn ghost sm"
                  disabled={safeRemovalIds.length === 0}
                  title="逐个副本判断依赖数，只移出依赖数为 0 的副本；被依赖的副本会保留。仍会先显示删除预览"
                  onClick={() => onDelete(safeRemovalIds, safeRemovalPairs)}
                >
                  一键移除无依赖副本（{safeRemovalIds.length}）
                </button>
              </div>

              <section className="duplicate-section">
                <div className="duplicate-section-head">
                  <h4>完全重复（{report.groups.length}）</h4>
                  <span>同一作者 + 包名 + 版本</span>
                </div>
                {exactGroups.length === 0 ? (
                  <p className="muted small">没有匹配的完全重复包。</p>
                ) : (
                  <>
                    <div className="duplicate-list">{exactPage.visible.map(renderGroup)}</div>
                    {renderPagination(exactPage, setPage)}
                  </>
                )}
              </section>

              {report.similarGroups.length > 0 && (
                <section className="duplicate-section">
                  <div className="duplicate-section-head">
                    <h4>疑似重复（{report.similarGroups.length}）</h4>
                    <span>大小接近 · 名称基本一致 · 默认不勾选</span>
                  </div>
                  {similarGroups.length === 0 ? (
                    <p className="muted small">没有匹配的疑似重复包。</p>
                  ) : (
                    <>
                      <div className="duplicate-list">
                        {similarPageData.visible.map(renderGroup)}
                      </div>
                      {renderPagination(similarPageData, setSimilarPage)}
                    </>
                  )}
                </section>
              )}
            </>
          )}
        </>
      )}
    </Modal>
  );
}
