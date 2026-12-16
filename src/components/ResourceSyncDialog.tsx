import { useState } from "react";

import { Icon } from "./Icon";
import { Modal } from "./Modal";

interface ResourceSyncDialogProps {
  onClose: () => void;
  onQueue: (action: "sync" | "cleanup", characters: boolean, clothing: boolean) => void;
}

/** 资源同步：把固定的人物预设 / 服装导出到 VaM，或清理未固定的同步文件。 */
export function ResourceSyncDialog({ onClose, onQueue }: ResourceSyncDialogProps) {
  const [characters, setCharacters] = useState(true);
  const [clothing, setClothing] = useState(true);

  const empty = !characters && !clothing;

  function submit(action: "sync" | "cleanup") {
    if (empty) return;
    onQueue(action, characters, clothing);
  }

  return (
    <Modal
      title="资源同步"
      subtitle="「同步」把固定的人物预设与服装导出到 VaM；「清理」删除已取消固定的同步文件"
      onClose={onClose}
      width={560}
      footer={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="btn ghost"
            onClick={() => submit("cleanup")}
            disabled={empty}
          >
            <Icon name="trash" size={15} />
            清理
          </button>
          <button
            type="button"
            className="btn primary"
            onClick={() => submit("sync")}
            disabled={empty}
          >
            <Icon name="refresh" size={15} />
            同步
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
            <strong>人物资源</strong>
            <em>固定人物预设（Preset_*.vap）</em>
          </span>
        </label>
        <label className="check-row">
          <input
            type="checkbox"
            checked={clothing}
            onChange={(event) => setClothing(event.target.checked)}
          />
          <span>
            <strong>服装资源</strong>
            <em>固定服装（含人物自动关联的固定服装）</em>
          </span>
        </label>
      </div>

      <div className="ai-hint">
        清理只删除本工具导出且已取消固定的文件，不会影响手动放入 VaM 的资源。任务会加入队列，可在「任务」页面查看进度。
      </div>
    </Modal>
  );
}
