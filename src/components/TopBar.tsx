import type { Bootstrap } from "../types";
import { formatBytes } from "../utils";
import { Icon } from "./Icon";
import { Select } from "./Select";

interface TopBarProps {
  boot: Bootstrap;
  scanning: boolean;
  gameRunning: boolean;
  onSwitchGame: (gameId: string) => void;
  onScan: () => void;
  onLaunch: () => void;
  onOpenTrash: () => void;
}

export function TopBar({
  boot,
  scanning,
  gameRunning,
  onSwitchGame,
  onScan,
  onLaunch,
  onOpenTrash,
}: TopBarProps) {
  const current = boot.games.find((game) => game.id === boot.currentGameId);

  return (
    <header className="topbar">
      <div className="topbar-left">
        <Select
          className="game-select"
          ariaLabel="当前游戏"
          value={boot.currentGameId ?? ""}
          onChange={onSwitchGame}
          leadIcon={<Icon name="package" size={15} />}
          options={boot.games.map((game) => ({
            value: game.id,
            label: game.name,
            hint: game.rootDir,
          }))}
        />
        {current?.rootDir && (
          <span className="topbar-path mono" title={current.rootDir}>
            {current.rootDir}
          </span>
        )}
      </div>

      <div className="topbar-right">
        <div className="top-stats">
          <span className="stat-chip">
            <strong>{boot.totals.packages.toLocaleString("zh-CN")}</strong>
            <span>包</span>
          </span>
          <span className="stat-chip">
            <strong>{boot.totals.libraries}</strong>
            <span>资源库</span>
          </span>
          <span className="stat-chip">
            <strong>{formatBytes(boot.totals.diskBytes)}</strong>
            <span>占用</span>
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

        <div className="top-actions">
          {gameRunning && (
            <span className="running-pill">
              <span className="pulse-dot live" />
              运行中
            </span>
          )}
          <button
            type="button"
            className="icon-btn bordered"
            onClick={onScan}
            disabled={scanning || !boot.currentGameId}
            title={scanning ? "正在扫描…" : "更新数据库"}
            aria-label="更新数据库"
          >
            <Icon name="refresh" size={16} className={scanning ? "spin" : ""} />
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
