import { useCallback, useEffect, useState } from "react";

import { api } from "../api";
import type { AiTagPreview, AiTagScope } from "../types";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

interface PersonDetectBackgroundDialogProps {
  gameId: string;
  onClose: () => void;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

const SCOPES: Array<{ value: AiTagScope; label: string; hint: string }> = [
  { value: "both", label: "场景 + 人物", hint: "包含场景包与所有含人物内容的包（推荐）" },
  { value: "scene", label: "仅场景", hint: "只处理含场景内容的包" },
  { value: "person", label: "仅人物", hint: "含人物外观、服装、发型等人物内容的包" },
  { value: "all", label: "全部类型", hint: "包含贴图、插件、资产等所有包" },
];

/** 后台人物检测配置：选择包类型与是否覆盖已有检测结果。 */
export function PersonDetectBackgroundDialog({
  gameId,
  onClose,
  onToast,
}: PersonDetectBackgroundDialogProps) {
  const [scope, setScope] = useState<AiTagScope>("both");
  const [overwrite, setOverwrite] = useState(false);
  const [preview, setPreview] = useState<AiTagPreview | null>(null);
  const [previewBusy, setPreviewBusy] = useState(false);
  const [starting, setStarting] = useState(false);

  const loadPreview = useCallback(async () => {
    setPreviewBusy(true);
    try {
      // 关闭覆盖时只统计尚未检测过的包。
      const data = await api.aiTagPreview(gameId, scope, false, !overwrite);
      setPreview(data);
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setPreviewBusy(false);
    }
  }, [gameId, scope, overwrite, onToast]);

  useEffect(() => {
    void loadPreview();
  }, [loadPreview]);

  async function start() {
    setStarting(true);
    try {
      await api.personDetectStart(gameId, scope, null, 100_000, overwrite);
      onToast(
        overwrite
          ? "已开始后台人物检测：将覆盖已有检测结果"
          : "已开始后台人物检测：跳过已检测过的包",
        "success",
      );
      onClose();
    } catch (error) {
      setStarting(false);
      onToast(String(error), "error");
    }
  }

  const count = preview?.total ?? 0;

  return (
    <Modal
      title="后台人物检测"
      subtitle="按包类型批量运行 YOLO + MiVOLO v2，结果写入独立人物属性；任务在后台继续，可随时在右下角取消"
      onClose={onClose}
      width={620}
      footer={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="btn primary"
            onClick={() => void start()}
            disabled={starting || count === 0}
          >
            <Icon name="user" size={15} />
            {starting ? "启动中…" : `开始检测 ${count.toLocaleString("zh-CN")} 个包`}
          </button>
        </>
      }
    >
      <div className="ai-field">
        <label>包类型</label>
        <div className="ai-scope-grid">
          {SCOPES.map((item) => (
            <button
              key={item.value}
              type="button"
              className={`ai-scope-btn ${scope === item.value ? "active" : ""}`}
              onClick={() => setScope(item.value)}
              title={item.hint}
              disabled={starting}
            >
              <strong>{item.label}</strong>
              <em>{item.hint}</em>
            </button>
          ))}
        </div>
      </div>

      <div className="ai-options">
        <label className="check-row">
          <input
            type="checkbox"
            checked={overwrite}
            disabled={starting}
            onChange={(event) => setOverwrite(event.target.checked)}
          />
          <span>
            覆盖已有<strong>检测结果</strong>
            <em>关闭时只检测尚未检测过的包，避免重复推理</em>
          </span>
        </label>
      </div>

      <div className="ai-preview">
        {previewBusy ? (
          <span>正在统计…</span>
        ) : preview ? (
          <>
            <span>
              符合条件 <strong>{count.toLocaleString("zh-CN")}</strong> 个包
            </span>
            <span className="ai-preview-breakdown">
              场景 {preview.scene} · 人物 {preview.person}
              {preview.other > 0 && ` · 其他 ${preview.other}`}
            </span>
          </>
        ) : (
          <span>无法统计</span>
        )}
        <span className="ai-vision-pill">
          <Icon name="shield" size={13} />
          本地推理 · 不上传图片
        </span>
      </div>
    </Modal>
  );
}
