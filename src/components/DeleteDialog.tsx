import { useEffect, useState } from "react";

import { api } from "../api";
import type { DeletePreview, DeleteReport, DuplicateKeepPair } from "../types";
import { formatBytes, formatDate } from "../utils";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

interface DeleteDialogProps {
  packageIds: number[];
  /** 重复包移除时的保留项配对，用于记录被移除副本路径。 */
  duplicateKeep?: DuplicateKeepPair[] | null;
  onClose: () => void;
  onDone: (report: DeleteReport) => void;
  onError: (message: string) => void;
}

export function DeleteDialog({
  packageIds,
  duplicateKeep,
  onClose,
  onDone,
  onError,
}: DeleteDialogProps) {
  const [preview, setPreview] = useState<DeletePreview | null>(null);
  const [includeOrphans, setIncludeOrphans] = useState(false);
  const [busy, setBusy] = useState(false);
  const [report, setReport] = useState<DeleteReport | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    api
      .deletePreview(packageIds)
      .then((data) => {
        if (alive) setPreview(data);
      })
      .catch((cause) => {
        if (alive) setError(String(cause));
      });
    return () => {
      alive = false;
    };
  }, [packageIds]);

  async function execute() {
    setBusy(true);
    try {
      const result = await api.deletePackages(
        packageIds,
        includeOrphans,
        duplicateKeep ?? undefined,
      );
      setReport(result);
    } catch (cause) {
      setError(String(cause));
      onError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  const totalCount = (preview?.selected.length ?? 0) + (includeOrphans ? preview?.orphanCandidates.length ?? 0 : 0);

  if (report) {
    return (
      <Modal
        title="删除完成"
        subtitle="已标记为删除，磁盘上的 .var 文件没有移动"
        onClose={() => onDone(report)}
        footer={
          <button type="button" className="btn primary" onClick={() => onDone(report)}>
            完成
          </button>
        }
      >
        <div className="result-panel">
          <div className="result-icon good">
            <Icon name="check" size={22} />
          </div>
          <div>
            <strong>已将 {report.moved} 个包移入垃圾箱</strong>
            <p>涉及 {formatBytes(report.bytes)}，文件仍保留在原资源库位置。</p>
          </div>
        </div>
        {report.errors.length > 0 && (
          <div className="error-list">
            <h4>
              <Icon name="alert" size={14} /> {report.errors.length} 个包未能处理
            </h4>
            <ul>
              {report.errors.map((item) => (
                <li key={item}>{item}</li>
              ))}
            </ul>
          </div>
        )}
        <p className="trash-note">
          这里只修改索引状态，不会移动或删除任何 .var 文件。
        </p>
      </Modal>
    );
  }

  return (
    <Modal
      title="删除资源包"
      subtitle="只标记为删除，不会移动或删除磁盘上的 .var 文件"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn ghost" onClick={onClose} disabled={busy}>
            取消
          </button>
          <button
            type="button"
            className="btn danger"
            onClick={execute}
            disabled={busy || !preview || totalCount === 0}
          >
            <Icon name={busy ? "refresh" : "trash"} size={16} className={busy ? "spin" : ""} />
            {busy ? "正在处理…" : `移到垃圾箱（${totalCount} 个）`}
          </button>
        </>
      }
    >
      {error && (
        <div className="form-error">
          <Icon name="alert" size={15} /> {error}
        </div>
      )}
      {!preview && !error && (
        <>
          <div className="skeleton tall" />
          <p className="hint">
            <Icon name="refresh" size={13} className="spin" />
            正在分析所选包及其依赖关系，所选较多时需要几秒…
          </p>
        </>
      )}
      {preview && (
        <>
          {preview.gameRunning && (
            <div className="callout warning">
              <Icon name="alert" size={16} />
              VaM 正在运行。建议关闭游戏后再操作，避免按需启动链接状态不一致。
            </div>
          )}

          <div className="preview-block">
            <div className="preview-head">
              <strong>即将删除</strong>
              <span>{formatBytes(preview.totalBytes)}</span>
            </div>
            <ul className="name-list">
              {preview.selected.slice(0, 6).map((item) => (
                <li key={item.id} title={item.relPath}>
                  <span>{item.fileName}</span>
                  <em className="name-list-time">入库 {formatDate(item.firstSeenAt)}</em>
                </li>
              ))}
              {preview.selected.length > 6 && (
                <li className="muted">…以及另外 {preview.selected.length - 6} 个包</li>
              )}
            </ul>
          </div>

          {preview.reverseDependencies.length > 0 && (
            <div className="callout danger">
              <Icon name="alert" size={16} />
              <div>
                <strong>{preview.reverseDependencies.length} 个包将缺少依赖</strong>
                <p>自动改道到保留副本后仍无可用替代，可在“缺失依赖”筛选中查看。</p>
                <ul className="name-list compact">
                  {preview.reverseDependencies.slice(0, 5).map((item) => (
                    <li key={item.id}>{item.fileName}</li>
                  ))}
                </ul>
              </div>
            </div>
          )}

          {preview.orphanCandidates.length > 0 && (
            <label className="check-row">
              <input
                type="checkbox"
                checked={includeOrphans}
                onChange={(event) => setIncludeOrphans(event.target.checked)}
              />
              <span>
                一并清理 <strong>{preview.orphanCandidates.length}</strong> 个孤立依赖
                <em>仅当它们不再被其他已安装包引用</em>
              </span>
            </label>
          )}

          <p className="hint">
            <Icon name="shield" size={13} />
            只修改索引状态，文件仍在原资源库中；可在「垃圾箱」页面清除这些记录。
          </p>
        </>
      )}
    </Modal>
  );
}
