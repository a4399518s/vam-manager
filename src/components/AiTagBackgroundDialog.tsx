import { useCallback, useEffect, useState } from "react";

import { api } from "../api";
import type { AiTagPreview, AiTagScope, Bootstrap } from "../types";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

interface AiTagBackgroundDialogProps {
  gameId: string;
  boot: Bootstrap;
  onClose: () => void;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

const SCOPES: Array<{ value: AiTagScope; label: string; hint: string }> = [
  { value: "both", label: "场景 + 人物", hint: "包含场景包与所有含人物内容的包（推荐）" },
  { value: "scene", label: "仅场景", hint: "只处理含场景内容的包" },
  { value: "person", label: "仅人物", hint: "含人物外观、服装、发型等人物内容的包" },
  { value: "all", label: "全部类型", hint: "包含贴图、插件、资产等所有包" },
];

/** 后台 AI 打标签配置：选择包类型、是否只处理未打标签的包、是否覆盖 AI 标签。 */
export function AiTagBackgroundDialog({
  gameId,
  boot,
  onClose,
  onToast,
}: AiTagBackgroundDialogProps) {
  const [scope, setScope] = useState<AiTagScope>("both");
  const [onlyUntagged, setOnlyUntagged] = useState(true);
  const [overwrite, setOverwrite] = useState(false);
  const [preview, setPreview] = useState<AiTagPreview | null>(null);
  const [previewBusy, setPreviewBusy] = useState(false);
  const [starting, setStarting] = useState(false);

  const configured = Boolean(
    boot.settings.llm_base_url?.trim() && boot.settings.llm_model?.trim(),
  );

  const loadPreview = useCallback(async () => {
    setPreviewBusy(true);
    try {
      const data = await api.aiTagPreview(gameId, scope, onlyUntagged, false);
      setPreview(data);
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setPreviewBusy(false);
    }
  }, [gameId, scope, onlyUntagged, onToast]);

  useEffect(() => {
    void loadPreview();
  }, [loadPreview]);

  async function start() {
    if (!configured) {
      onToast("请先在「设置 → 大模型」中填写接口地址与模型名称", "error");
      return;
    }
    setStarting(true);
    try {
      await api.aiTagStart(gameId, scope, onlyUntagged, overwrite, null, 100_000);
      onToast("已开始后台 AI 打标签，任务会在右下角显示进度", "success");
      onClose();
    } catch (error) {
      setStarting(false);
      onToast(String(error), "error");
    }
  }

  const count = preview?.total ?? 0;

  return (
    <Modal
      title="后台 AI 打标签"
      subtitle="按包类型批量调用大模型生成标签；任务在后台继续，可随时在右下角取消"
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
            <Icon name="sparkles" size={15} />
            {starting ? "启动中…" : `开始打标签 ${count.toLocaleString("zh-CN")} 个包`}
          </button>
        </>
      }
    >
      {!configured && (
        <div className="ai-config-banner">
          <Icon name="alert" size={16} />
          <div>
            <strong>尚未配置大模型</strong>
            <p>请到「设置 → 大模型」填写接口地址与模型名称后再启动。</p>
          </div>
        </div>
      )}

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
            checked={onlyUntagged}
            disabled={starting}
            onChange={(event) => setOnlyUntagged(event.target.checked)}
          />
          <span>
            仅处理<strong>未打标签</strong>的包
            <em>关闭后会对已有标签的包补充标签</em>
          </span>
        </label>
        <label className="check-row">
          <input
            type="checkbox"
            checked={overwrite}
            disabled={starting}
            onChange={(event) => setOverwrite(event.target.checked)}
          />
          <span>
            覆盖该包已有的 <strong>AI 标签</strong>
            <em>手动打的标签始终保留，不会被覆盖</em>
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
      </div>
    </Modal>
  );
}
