import { api } from "../api";
import type { Bootstrap } from "../types";
import { formatBytes } from "../utils";
import { Icon } from "./Icon";

interface TopBarProps {
  boot: Bootstrap;
  scanning: boolean;
  gameRunning: boolean;
  onScan: () => void;
  onLaunch: () => void;
  onOpenTrash: () => void;
  onOpenTasks: () => void;
  onOpenSync: () => void;
  onSyncLinks: () => void;
  syncingLinks: boolean;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

export function TopBar({
  boot,
  scanning,
  gameRunning,
  onScan,
  onLaunch,
  onOpenTrash,
  onOpenTasks,
  onOpenSync,
  onSyncLinks,
  syncingLinks,
  onToast,
}: TopBarProps) {
  return (
    <header className="topbar">
      {/* 顶部不再提供游戏本体切换与目录展示：一个应用只绑定一个游戏本体。 */}
      <div className="topbar-left">
        <div className="top-stats">
          <span className="stat-chip">
            <strong>{boot.totals.packages.toLocaleString("zh-CN")}</strong>
            <span>包</span>
          </span>
          <span className="stat-chip">
            <strong>{formatBytes(boot.totals.diskBytes)}</strong>
            <span>占用</span>
          </span>
          <span className="stat-chip">
            <strong>{boot.totals.characters.toLocaleString("zh-CN")}</strong>
            <span>人物</span>
          </span>
          <span className="stat-chip">
            <strong>{boot.totals.clothing.toLocaleString("zh-CN")}</strong>
            <span>服装</span>
          </span>
          {boot.totals.missing > 0 && (
            <button
              type="button"
              className="stat-chip warning clickable"
              onClick={onOpenTrash}
              title="打开垃圾箱"
            >
              <strong>{boot.totals.missing}</strong>
              <span>垃圾箱</span>
            </button>
          )}
        </div>
      </div>

      <div className="topbar-right">
        {boot.isAdmin ? (
          <span className="admin-pill elevated" title="当前以管理员身份运行">
            <Icon name="shield" size={13} />
            管理员权限
          </span>
        ) : (
          <button
            type="button"
            className="admin-pill"
            onClick={() =>
              void api.relaunchAsAdmin().catch((cause) => onToast(String(cause), "error"))
            }
            title="当前为普通权限；点击以管理员身份重启（跨盘链接、受保护文件的同步需要管理员权限）"
          >
            <Icon name="shield" size={13} />
            普通权限
          </button>
        )}

        <div className="top-actions">
          {gameRunning && (
            <span className="running-pill">
              <span className="pulse-dot live" />
              运行中
            </span>
          )}
          <button
            type="button"
            className="btn ghost"
            onClick={onScan}
            disabled={scanning || !boot.currentGameId}
            title={scanning ? "正在扫描…" : "重新扫描资源库并更新本地索引"}
          >
            {scanning ? "扫描中…" : "更新数据库"}
          </button>
          <button
            type="button"
            className="btn ghost"
            onClick={onOpenTasks}
            disabled={!boot.currentGameId}
            title="索引、AI 打标签与人物检测"
          >
            <Icon name="bolt" size={15} />
            后台任务
          </button>
          <button
            type="button"
            className="btn ghost"
            onClick={onOpenSync}
            disabled={!boot.currentGameId}
            title="把固定的人物预设与服装同步到 VaM"
          >
            <Icon name="upload" size={15} />
            资源同步
          </button>
          <button
            type="button"
            className="btn ghost"
            onClick={onSyncLinks}
            disabled={syncingLinks || !boot.currentGameId}
            title="按「按需启动」页勾选的分组应用链接与收藏"
          >
            <Icon name="package" size={15} />
            {syncingLinks ? "同步中…" : "同步链接"}
          </button>
          <button
            type="button"
            className="btn primary"
            onClick={onLaunch}
            disabled={!boot.currentGameId}
          >
            <Icon name="play" size={15} />
            启动 VaM
          </button>
        </div>
      </div>
    </header>
  );
}
