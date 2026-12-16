import { useState } from "react";

import type { Bootstrap } from "../types";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

export interface BackgroundTaskPlan {
  characters: boolean;
  clothing: boolean;
  tag: boolean;
  detect: boolean;
}

interface BackgroundTasksDialogProps {
  boot: Bootstrap;
  onClose: () => void;
  onStart: (plan: BackgroundTaskPlan, rebuild: boolean) => void;
}

/** 后台任务：勾选要执行的任务，再选择「同步」（增量）或「重建」（全量）。 */
export function BackgroundTasksDialog({
  boot,
  onClose,
  onStart,
}: BackgroundTasksDialogProps) {
  const [characters, setCharacters] = useState(true);
  const [clothing, setClothing] = useState(true);
  const [tag, setTag] = useState(false);
  const [detect, setDetect] = useState(false);

  const llmConfigured = Boolean(
    boot.settings.llm_base_url?.trim() && boot.settings.llm_model?.trim(),
  );
  // 首页「快捷操作」里的启用开关关闭后，对应任务置灰且不可勾选。
  const aiDisabled = boot.settings.ai_enabled === "0";
  const detectDisabled = boot.settings.person_detect_enabled === "0";
  const empty = !characters && !clothing && !tag && !detect;

  function start(rebuild: boolean) {
    if (empty) return;
    onStart({ characters, clothing, tag, detect }, rebuild);
    onClose();
  }

  return (
    <Modal
      title="后台任务"
      subtitle="按顺序执行：人物 / 服装索引 → AI 打标签 → 人物检测；任务在后台继续，可在右下角取消"
      onClose={onClose}
      width={600}
      footer={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="btn ghost"
            onClick={() => start(false)}
            disabled={empty}
            title="只处理新增内容，保留已有结果"
          >
            同步
          </button>
          <button
            type="button"
            className="btn primary"
            onClick={() => start(true)}
            disabled={empty}
            title="重新建立索引并覆盖已有结果"
          >
            <Icon name="refresh" size={15} />
            重建
          </button>
        </>
      }
    >
      <div className="ai-options">
        <label className="check-row">
          <input
            type="checkbox"
            checked={characters}
            onChange={(event) => setCharacters(event.target.checked)}
          />
          <span>
            建立<strong>人物索引</strong>
            <em>解析外观预设、场景与旧版存档中的人物</em>
          </span>
        </label>
        <label className="check-row">
          <input
            type="checkbox"
            checked={clothing}
            onChange={(event) => setClothing(event.target.checked)}
          />
          <span>
            建立<strong>服装索引</strong>
            <em>解析包内 Custom/Clothing 下的服装条目与标签</em>
          </span>
        </label>
        <label className={`check-row${aiDisabled ? " is-disabled" : ""}`}>
          <input
            type="checkbox"
            checked={tag && !aiDisabled}
            disabled={aiDisabled}
            onChange={(event) => setTag(event.target.checked)}
          />
          <span>
            <strong>AI 打标签</strong>
            <em className={aiDisabled || llmConfigured ? undefined : "danger-text"}>
              {aiDisabled
                ? "已在首页「快捷操作」中禁用 AI 能力，启用后才能运行"
                : llmConfigured
                  ? "索引完成后调用大模型生成包标签"
                  : "需要先在「设置 → 大模型」配置接口地址与模型名称"}
            </em>
          </span>
        </label>
        <label className={`check-row${detectDisabled ? " is-disabled" : ""}`}>
          <input
            type="checkbox"
            checked={detect && !detectDisabled}
            disabled={detectDisabled}
            onChange={(event) => setDetect(event.target.checked)}
          />
          <span>
            <strong>人物检测</strong>
            <em>
              {detectDisabled
                ? "已在首页「快捷操作」中禁用人物检测，启用后才能运行"
                : "需要已安装 Python 环境；索引完成后运行 YOLO + MiVOLO v2"}
            </em>
          </span>
        </label>
      </div>

      <div className="ai-hint">
        「同步」只处理缺少记录的内容，不覆盖已有结果；「重建」会重新解析全部资源包并覆盖结果。
      </div>
    </Modal>
  );
}
