import { useState } from "react";

import { api, pickExe } from "../api";
import type { GameInstall } from "../types";
import { Icon } from "./Icon";

interface OnboardingProps {
  onAdded: (game: GameInstall) => void;
  onError: (message: string) => void;
}

export function Onboarding({ onAdded, onError }: OnboardingProps) {
  const [busy, setBusy] = useState(false);

  async function chooseGame() {
    const exePath = await pickExe();
    if (!exePath) return;
    setBusy(true);
    try {
      const game = await api.addGame(exePath);
      onAdded(game);
    } catch (error) {
      onError(String(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="onboarding">
      <div className="onboarding-glow" />
      <div className="onboarding-card">
        <div className="brand-mark large">
          <span>V</span>
        </div>
        <h1>欢迎使用 VaM Manager</h1>
        <p className="onboarding-lead">
          为 Virt-a-Mate 打造的本地资源管理器。完全离线，索引、浏览、依赖检查和删除保护都在本机完成。
        </p>

        <ol className="onboarding-steps">
          <li>
            <span className="step-index">1</span>
            <div>
              <strong>选择游戏本体</strong>
              <p>定位 VaM.exe，自动识别安装目录；随后在设置中添加你自己的资源库目录。</p>
            </div>
          </li>
          <li>
            <span className="step-index">2</span>
            <div>
              <strong>索引资源库</strong>
              <p>扫描你指定的包目录，只读取包内元数据，不修改、不移动任何文件。</p>
            </div>
          </li>
          <li>
            <span className="step-index">3</span>
            <div>
              <strong>开始管理</strong>
              <p>搜索、检查依赖、安全删除与导出，一站式完成。</p>
            </div>
          </li>
        </ol>

        <button type="button" className="btn primary xl" onClick={chooseGame} disabled={busy}>
          <Icon name={busy ? "refresh" : "folder-open"} size={18} className={busy ? "spin" : ""} />
          {busy ? "正在识别游戏目录…" : "选择 VaM.exe"}
        </button>

        <div className="onboarding-note">
          <Icon name="shield" size={14} />
          扫描只读，不会解压或改写 .var 文件
        </div>
      </div>
    </div>
  );
}
