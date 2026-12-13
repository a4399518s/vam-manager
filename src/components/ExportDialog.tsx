import { useEffect, useState } from "react";

import { api, pickDirectory } from "../api";
import type { ExportPreview, ExportReport } from "../types";
import { formatBytes, typeLabel } from "../utils";
import { Icon } from "./Icon";
import { Modal } from "./Modal";
import { Select } from "./Select";

interface ExportDialogProps {
  packageIds: number[];
  onClose: () => void;
  onDone: (report: ExportReport) => void;
}

export function ExportDialog({ packageIds, onClose, onDone }: ExportDialogProps) {
  const [preview, setPreview] = useState<ExportPreview | null>(null);
  const [includeDependencies, setIncludeDependencies] = useState(true);
  const [targetDir, setTargetDir] = useState("");
  const [mode, setMode] = useState<"copy" | "move">("copy");
  const [conflict, setConflict] = useState<"skip" | "overwrite" | "rename">("rename");
  const [busy, setBusy] = useState(false);
  const [report, setReport] = useState<ExportReport | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setPreview(null);
    api
      .exportPreview(packageIds, includeDependencies)
      .then((data) => {
        if (alive) setPreview(data);
      })
      .catch((cause) => {
        if (alive) setError(String(cause));
      });
    return () => {
      alive = false;
    };
  }, [packageIds, includeDependencies]);

  async function chooseTarget() {
    const dir = await pickDirectory();
    if (dir) setTargetDir(dir);
  }

  async function execute() {
    if (!targetDir) {
      setError("请先选择导出目录");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const result = await api.exportPackages(
        packageIds,
        includeDependencies,
        targetDir,
        mode,
        conflict,
      );
      setReport(result);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  if (report) {
    return (
      <Modal
        title="导出完成"
        onClose={() => onDone(report)}
        footer={
          <button type="button" className="btn primary" onClick={() => onDone(report)}>
            完成
          </button>
        }
      >
        <div className="result-grid">
          <div>
            <strong>{report.copied}</strong>
            <span>复制</span>
          </div>
          <div>
            <strong>{report.moved}</strong>
            <span>移动</span>
          </div>
          <div>
            <strong>{report.skipped}</strong>
            <span>跳过</span>
          </div>
          <div>
            <strong className={report.failed ? "bad" : ""}>{report.failed}</strong>
            <span>失败</span>
          </div>
        </div>
        <p className="hint">共 {formatBytes(report.bytes)} 已写入目标目录。</p>
        {report.errors.length > 0 && (
          <div className="error-list">
            <h4>
              <Icon name="alert" size={14} /> 失败详情
            </h4>
            <ul>
              {report.errors.map((item) => (
                <li key={item}>{item}</li>
              ))}
            </ul>
          </div>
        )}
      </Modal>
    );
  }

  return (
    <Modal
      title="导出资源包"
      subtitle="可连同依赖一起打包，方便备份或分享"
      width={660}
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn ghost" onClick={onClose} disabled={busy}>
            取消
          </button>
          <button
            type="button"
            className="btn primary"
            onClick={execute}
            disabled={busy || !preview || !targetDir}
          >
            <Icon name={busy ? "refresh" : "download"} size={16} className={busy ? "spin" : ""} />
            {busy ? "正在导出…" : "开始导出"}
          </button>
        </>
      }
    >
      {error && (
        <div className="form-error">
          <Icon name="alert" size={15} /> {error}
        </div>
      )}

      <label className="check-row">
        <input
          type="checkbox"
          checked={includeDependencies}
          onChange={(event) => setIncludeDependencies(event.target.checked)}
        />
        <span>
          包含依赖
          <em>按精确版本优先解析依赖闭包</em>
        </span>
      </label>

      {!preview ? (
        <div className="skeleton tall" />
      ) : (
        <>
          <div className="preview-block">
            <div className="preview-head">
              <strong>导出清单</strong>
              <span>
                {preview.packages.length} 个包 · {formatBytes(preview.totalBytes)}
              </span>
            </div>
            <ul className="name-list">
              {preview.packages.slice(0, 8).map((item) => (
                <li key={item.id} title={item.relPath}>
                  <span className="content-type">{typeLabel(item.primaryType)}</span>
                  {item.fileName}
                </li>
              ))}
              {preview.packages.length > 8 && (
                <li className="muted">…以及另外 {preview.packages.length - 8} 个包</li>
              )}
            </ul>
          </div>

          {preview.missingDependencies.length > 0 && (
            <div className="callout warning">
              <Icon name="alert" size={16} />
              <div>
                <strong>{preview.missingDependencies.length} 个依赖无法解析</strong>
                <p>这些依赖不在本地索引中，导出包仍可用但可能缺少内容。</p>
                <ul className="name-list compact">
                  {preview.missingDependencies.slice(0, 5).map((dep) => (
                    <li key={dep.id} className="mono">
                      {dep.rawRef}
                    </li>
                  ))}
                </ul>
              </div>
            </div>
          )}
        </>
      )}

      <div className="field">
        <span className="field-label">目标目录</span>
        <div className="path-picker">
          <span className="mono" title={targetDir}>
            {targetDir || "尚未选择"}
          </span>
          <button type="button" className="btn ghost sm" onClick={chooseTarget}>
            <Icon name="folder" size={14} />
            浏览
          </button>
        </div>
      </div>

      <div className="field-row">
        <div className="field">
          <span className="field-label">导出方式</span>
          <Select
            ariaLabel="导出方式"
            value={mode}
            onChange={(value) => setMode(value as "copy" | "move")}
            options={[
              { value: "copy", label: "复制（保留原文件）" },
              { value: "move", label: "移动（原位置标记丢失）" },
            ]}
          />
        </div>
        <div className="field">
          <span className="field-label">同名冲突</span>
          <Select
            ariaLabel="同名冲突"
            value={conflict}
            onChange={(value) => setConflict(value as "skip" | "overwrite" | "rename")}
            options={[
              { value: "rename", label: "自动重命名" },
              { value: "skip", label: "跳过" },
              { value: "overwrite", label: "覆盖" },
            ]}
          />
        </div>
      </div>
    </Modal>
  );
}
