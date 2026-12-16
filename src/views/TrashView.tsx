import { useCallback, useEffect, useState } from "react";

import { api } from "../api";
import { Icon } from "../components/Icon";
import { Modal } from "../components/Modal";
import type { Bootstrap, TrashList } from "../types";
import { formatBytes, formatDate, typeLabel } from "../utils";

interface TrashViewProps {
  boot: Bootstrap;
  onRefreshBootstrap: () => void;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

export function TrashView({ boot, onRefreshBootstrap, onToast }: TrashViewProps) {
  const [list, setList] = useState<TrashList | null>(null);
  const [loading, setLoading] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [deleteFiles, setDeleteFiles] = useState(true);
  const [busy, setBusy] = useState(false);
  const [restoringId, setRestoringId] = useState<number | null>(null);
  const [restoringAll, setRestoringAll] = useState(false);

  const load = useCallback(async () => {
    if (!boot.currentGameId) {
      setList(null);
      return;
    }
    setLoading(true);
    try {
      setList(await api.trashList(boot.currentGameId));
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setLoading(false);
    }
  }, [boot.currentGameId, onToast]);

  useEffect(() => {
    void load();
  }, [load, boot.totals.missing]);

  async function openTrashDir() {
    const target = boot.libraries[0]?.path || list?.trashDir || boot.trashDir;
    try {
      await api.openFolder(target);
    } catch (error) {
      onToast(String(error), "error");
    }
  }

  async function handleEmpty() {
    if (!boot.currentGameId) return;
    setBusy(true);
    try {
      const report = await api.trashEmpty(boot.currentGameId, deleteFiles);
      const parts = [`清除 ${report.recordsRemoved} 条记录`];
      if (deleteFiles) {
        parts.push(`删除 ${report.filesRemoved} 个文件`, `释放 ${formatBytes(report.bytes)}`);
      }
      if (report.errors.length > 0) {
        onToast(`${parts.join("，")}；${report.errors.length} 项失败`, "error");
      } else {
        onToast(
          `垃圾箱已清空：${parts.join("，")}${deleteFiles ? "" : "（未删除任何文件）"}`,
          "success",
        );
      }
      setConfirming(false);
      await load();
      onRefreshBootstrap();
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setBusy(false);
    }
  }

  async function handleOpenLocation(packageId: number) {
    try {
      await api.openPackageFolder(packageId);
    } catch (error) {
      onToast(String(error), "error");
    }
  }

  async function handleRestore(packageId: number) {
    setRestoringId(packageId);
    try {
      const count = await api.restorePackages([packageId]);
      if (count > 0) {
        onToast("已恢复到资源库", "success");
      } else {
        onToast("文件不在原位置，无法恢复", "error");
      }
      await load();
      onRefreshBootstrap();
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setRestoringId(null);
    }
  }

  async function handleRestoreAll() {
    const ids = entries.filter((entry) => entry.filePresent).map((entry) => entry.packageId);
    if (ids.length === 0) {
      onToast("文件均已不在原位置，没有可恢复的资源包", "info");
      return;
    }
    setRestoringAll(true);
    try {
      const count = await api.restorePackages(ids);
      const failed = ids.length - count;
      if (count === 0) {
        onToast("文件均已不在原位置，无法恢复", "error");
      } else if (failed > 0) {
        onToast(`已恢复 ${count} 个资源包，${failed} 个文件缺失未能恢复`, "info");
      } else {
        onToast(`已恢复 ${count} 个资源包`, "success");
      }
      await load();
      onRefreshBootstrap();
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setRestoringAll(false);
    }
  }

  const entries = list?.entries ?? [];
  const restorableCount = entries.filter((entry) => entry.filePresent).length;
  const canEmpty = entries.length > 0 && !busy && !restoringAll;

  return (
    <div className="trash-view">
      <div className="page-head">
        <div>
          <h1>已删除的资源包</h1>
          <p>
            删除只会把资源包标记到垃圾箱，不会移动或删除磁盘上的 .var 文件；清空时可选择仅清除索引，或同时删除文件。
          </p>
        </div>
        <div className="page-actions">
          <button type="button" className="btn ghost" onClick={() => void openTrashDir()}>
            <Icon name="folder-open" size={16} />
            打开资源库
          </button>
          <button
            type="button"
            className="btn subtle"
            onClick={() => void load()}
            disabled={loading}
          >
            <Icon name="refresh" size={16} className={loading ? "spin" : ""} />
            刷新
          </button>
          <button
            type="button"
            className="btn subtle"
            onClick={() => void handleRestoreAll()}
            disabled={restorableCount === 0 || busy || restoringAll}
            title={
              restorableCount === 0
                ? "文件均已不在原位置，无法恢复"
                : `恢复全部 ${restorableCount} 个文件仍在原位置的资源包`
            }
          >
            <Icon name="refresh" size={16} className={restoringAll ? "spin" : ""} />
            {restoringAll ? "恢复中…" : "一键恢复"}
          </button>
          <button
            type="button"
            className="btn danger"
            onClick={() => {
              setConfirming(true);
            }}
            disabled={!canEmpty}
          >
            <Icon name="trash" size={16} />
            清空垃圾箱
          </button>
        </div>
      </div>

      <div className="trash-summary">
        <div className="stat-card">
          <span className="stat-icon">
            <Icon name="trash" size={18} />
          </span>
          <div>
            <strong>{entries.length.toLocaleString("zh-CN")}</strong>
            <span>垃圾箱记录</span>
          </div>
        </div>
        <div className="stat-card">
          <span className="stat-icon">
            <Icon name="database" size={18} />
          </span>
          <div>
            <strong>{formatBytes(list?.totalBytes ?? 0)}</strong>
            <span>文件总大小</span>
          </div>
        </div>
        <div className="stat-card">
          <span className="stat-icon">
            <Icon name="folder" size={18} />
          </span>
          <div>
            <strong>{list?.totalFiles ?? 0}</strong>
            <span>文件仍在原位置</span>
          </div>
        </div>
      </div>

      <section className="panel trash-panel">
        {entries.length === 0 ? (
          <div className="empty-state compact">
            <span className="empty-icon">
              <Icon name="trash" size={26} />
            </span>
            <h3>垃圾箱是空的</h3>
            <p>在资源库中删除的包会出现在这里；磁盘文件始终留在原位置。</p>
          </div>
        ) : (
          <ul className="trash-list">
            <li className="trash-list-head">
              <span>资源包</span>
              <span>类型</span>
              <span>大小</span>
              <span>删除时间</span>
              <span>文件</span>
              <span className="trash-op-head">操作</span>
            </li>
            {entries.map((entry) => (
              <li key={entry.packageId} className="trash-row">
                <div className="trash-main">
                  <span className={`type-dot type-${entry.primaryType || "other"}`} />
                  <div className="recent-main">
                    <strong>{entry.title || entry.packageName || entry.fileName}</strong>
                    <span className="mono">{entry.fileName}</span>
                  </div>
                </div>
                <span className="trash-type">{typeLabel(entry.primaryType || "other")}</span>
                <span className="trash-size">{formatBytes(entry.sizeBytes)}</span>
                <span className="trash-time">{formatDate(entry.deletedAt)}</span>
                <span
                  className={`trash-file ${entry.filePresent ? "present" : "gone"}`}
                  title={entry.filePresent ? "文件仍在原资源库位置" : "原位置未找到该文件"}
                >
                  {entry.filePresent ? "文件仍在" : "文件缺失"}
                </span>
                <span className="trash-op">
                  <button
                    type="button"
                    className="btn ghost xs"
                    disabled={!entry.filePresent}
                    onClick={() => void handleOpenLocation(entry.packageId)}
                    title={entry.filePresent ? "在资源管理器中打开文件位置" : "文件已不在原位置"}
                  >
                    <Icon name="folder-open" size={12} />
                    打开位置
                  </button>
                  <button
                    type="button"
                    className="btn ghost xs"
                    disabled={!entry.filePresent || restoringId === entry.packageId}
                    onClick={() => void handleRestore(entry.packageId)}
                    title={entry.filePresent ? "恢复到资源库" : "文件已不在原位置，无法恢复"}
                  >
                    {restoringId === entry.packageId ? "恢复中…" : "恢复"}
                  </button>
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>

      <p className="trash-note">
        <Icon name="info" size={14} />
        清空垃圾箱默认同时删除磁盘文件；取消勾选“同时删除磁盘文件”则只移除索引记录，文件保留在原位置。
      </p>

      {confirming && (
        <Modal
          title="清空垃圾箱？"
          subtitle={deleteFiles ? "将永久删除对应文件，此操作无法撤销" : "只会清除索引记录，不会删除任何文件"}
          onClose={() => setConfirming(false)}
          footer={
            <>
              <button
                type="button"
                className="btn ghost"
                onClick={() => setConfirming(false)}
                disabled={busy}
              >
                取消
              </button>
              <button
                type="button"
                className="btn danger"
                onClick={() => void handleEmpty()}
                disabled={busy}
              >
                {busy
                  ? "处理中…"
                  : deleteFiles
                    ? `清空并删除 ${entries.length} 项`
                    : `确认清空 ${entries.length} 项`}
              </button>
            </>
          }
        >
          <ul className="name-list compact">
            {entries.slice(0, 8).map((entry) => (
              <li key={entry.packageId}>{entry.fileName}</li>
            ))}
            {entries.length > 8 && <li className="muted">…以及另外 {entries.length - 8} 项</li>}
          </ul>
          <label className="check-row trash-delete-option">
            <input
              type="checkbox"
              checked={deleteFiles}
              disabled={busy}
              onChange={(event) => setDeleteFiles(event.target.checked)}
            />
            <span>
              同时删除磁盘文件
              <em>永久删除 {list?.totalFiles ?? 0} 个 .var 文件，释放约 {formatBytes(list?.totalBytes ?? 0)} 空间</em>
            </span>
          </label>
          {deleteFiles ? (
            <div className="callout danger">
              <Icon name="alert" size={16} />
              <div>
                <strong>文件删除后无法从垃圾箱恢复</strong>
                <p>仅删除当前游戏垃圾箱条目对应的资源包文件，不会扫描或删除其他文件。</p>
              </div>
            </div>
          ) : (
            <p className="hint">
              <Icon name="shield" size={13} />
              共 {entries.length} 项；文件仍保留在磁盘上，下次扫描会重新入库。
            </p>
          )}
        </Modal>
      )}
    </div>
  );
}
