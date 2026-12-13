import { useEffect, useState } from "react";

import { api } from "../api";
import { GroupTree } from "../components/GroupTree";
import { Icon } from "../components/Icon";
import type { Bootstrap, Page, PackageGroup } from "../types";
import { formatBytes, formatDate } from "../utils";

interface HomeViewProps {
  boot: Bootstrap;
  scanning: boolean;
  gameRunning: boolean;
  onScan: () => void;
  onLaunch: () => void;
  onNavigate: (page: Page) => void;
  onRefreshBootstrap: () => void;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

export function HomeView({
  boot,
  scanning,
  gameRunning,
  onScan,
  onLaunch,
  onNavigate,
  onRefreshBootstrap,
  onToast,
}: HomeViewProps) {
  const game = boot.games.find((item) => item.id === boot.currentGameId);
  const launchMode = game?.launchMode === "vr" ? "vr" : "desktop";
  const [groups, setGroups] = useState<PackageGroup[]>([]);
  const [checkedGroupIds, setCheckedGroupIds] = useState<Set<string>>(new Set());
  const [missingDeps, setMissingDeps] = useState(0);

  useEffect(() => {
    if (!boot.currentGameId) return;
    let alive = true;
    Promise.all([
      api.listPackages({
        gameId: boot.currentGameId,
        depState: "missing",
        limit: 1,
      }),
      api.groupList(boot.currentGameId),
      api.odStatus(boot.currentGameId),
    ])
      .then(([missingPage, groupList, status]) => {
        if (!alive) return;
        setMissingDeps(missingPage.total);
        setGroups(groupList);
        const validIds = new Set(groupList.map((group) => group.id));
        setCheckedGroupIds(new Set(status.checkedGroupIds.filter((id) => validIds.has(id))));
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [boot.currentGameId, boot.totals.packages]);

  const primaryLibrary = boot.libraries.find((library) => library.enabled) ?? boot.libraries[0];
  const addonPath = primaryLibrary?.path ?? "";
  const lastScan = boot.lastScan;
  // VaM 的版本号写在安装目录名里，例如 C:\Games\VaM\1.22.0.3
  const gameVersion = game?.rootDir
    ?.replace(/[\\/]+$/, "")
    .split(/[\\/]/)
    .pop();

  async function openPath(path: string) {
    if (!path) return;
    try {
      await api.openFolder(path);
    } catch (error) {
      onToast(String(error), "error");
    }
  }

  async function changeLaunchMode(mode: "desktop" | "vr") {
    if (!game || launchMode === mode) return;
    try {
      await api.updateGame(game.id, game.name, mode);
      onRefreshBootstrap();
      onToast(
        mode === "vr" ? "启动方式已切换为 VR 模式" : "启动方式已切换为桌面模式",
        "success",
      );
    } catch (error) {
      onToast(String(error), "error");
    }
  }

  return (
    <div className="home-view">
      <section className="hero">
        <div className="hero-glow" />
        <div className="hero-content">
          <span className="eyebrow">当前游戏</span>
          <h1>{game?.name ?? "尚未添加游戏"}</h1>
          <div className="hero-facts">
            <div className="hero-fact">
              <Icon name="folder" size={14} />
              <span className="hero-fact-label">资源库路径</span>
              <span className="hero-fact-value mono" title={addonPath}>
                {addonPath || "尚未添加资源库，请在设置中添加你的包目录"}
              </span>
            </div>
            {gameVersion && (
              <div className="hero-fact">
                <Icon name="package" size={14} />
                <span className="hero-fact-label">版本</span>
                <span className="hero-fact-value mono">{gameVersion}</span>
              </div>
            )}
          </div>
          <div className="hero-actions">
            <button
              type="button"
              className="btn primary lg"
              onClick={onLaunch}
              disabled={!game}
            >
              <Icon name="play" size={16} />
              启动 VaM
            </button>
            <div className="launch-mode" role="group" aria-label="启动方式">
              <button
                type="button"
                className={launchMode === "desktop" ? "active" : ""}
                onClick={() => void changeLaunchMode("desktop")}
                disabled={!game}
                title="使用根目录的 VaM (Desktop Mode).bat 启动"
              >
                桌面模式
              </button>
              <button
                type="button"
                className={launchMode === "vr" ? "active" : ""}
                onClick={() => void changeLaunchMode("vr")}
                disabled={!game}
                title="使用根目录的 VaM (OpenVR).bat 启动"
              >
                VR 模式
              </button>
            </div>
            <button
              type="button"
              className="btn ghost lg"
              onClick={onScan}
              disabled={scanning || !game}
            >
              <Icon name="database" size={16} className={scanning ? "spin" : ""} />
              {scanning ? "正在扫描…" : "更新数据库"}
            </button>
            {gameRunning && (
              <span className="running-pill">
                <span className="pulse-dot live" />
                游戏运行中
              </span>
            )}
          </div>
        </div>
        <div className="hero-orbit">
          <div className="orbit-ring" />
          <div className="orbit-core">
            <Icon name="package" size={32} />
          </div>
        </div>
      </section>

      <section className="stat-grid">
        <button type="button" className="stat-card" onClick={() => onNavigate("library")}>
          <span className="stat-icon">
            <Icon name="package" size={18} />
          </span>
          <div>
            <strong>{boot.totals.packages.toLocaleString("zh-CN")}</strong>
            <span>已索引资源包</span>
          </div>
          <Icon name="chevron-right" size={15} className="stat-arrow" />
        </button>
        <div className="stat-card">
          <span className="stat-icon">
            <Icon name="database" size={18} />
          </span>
          <div>
            <strong>{formatBytes(boot.totals.diskBytes)}</strong>
            <span>资源总占用</span>
          </div>
        </div>
        <button
          type="button"
          className={`stat-card ${boot.totals.missing > 0 ? "warn" : ""}`}
          onClick={() => onNavigate("trash")}
        >
          <span className="stat-icon">
            <Icon name="trash" size={18} />
          </span>
          <div>
            <strong>{boot.totals.missing}</strong>
            <span>垃圾箱中的资源</span>
          </div>
          <Icon name="chevron-right" size={15} className="stat-arrow" />
        </button>
        <button
          type="button"
          className="stat-card"
          onClick={() => onNavigate("settings")}
        >
          <span className="stat-icon">
            <Icon name="library" size={18} />
          </span>
          <div>
            <strong>{boot.totals.libraries}</strong>
            <span>资源库位置</span>
          </div>
          <Icon name="chevron-right" size={15} className="stat-arrow" />
        </button>
        <button
          type="button"
          className={`stat-card ${missingDeps > 0 ? "warn" : ""}`}
          onClick={() => onNavigate("library")}
        >
          <span className="stat-icon">
            <Icon name="alert" size={18} />
          </span>
          <div>
            <strong>{missingDeps}</strong>
            <span>依赖不完整的包</span>
          </div>
          <Icon name="chevron-right" size={15} className="stat-arrow" />
        </button>
      </section>

      <div className="home-columns">
        <section className="panel">
          <div className="panel-head">
            <h3>分组选择情况</h3>
            <button type="button" className="link-btn" onClick={() => onNavigate("groups")}>
              管理分组 <Icon name="chevron-right" size={13} />
            </button>
          </div>
          {groups.length === 0 ? (
            <p className="empty-hint">
              还没有分组。前往「分组」新建分组后，在按需启动页勾选要加载的组。
            </p>
          ) : (
            <>
              <p className="muted small home-group-summary">
                已选 {checkedGroupIds.size} / {groups.length} 个分组
              </p>
              <GroupTree
                groups={groups}
                activeIds={checkedGroupIds}
                className="plain"
                onSelect={() => onNavigate("groups")}
                renderRight={(group) => (
                  <>
                    <span className="group-tree-count" title="本分组的包数量（不含子分组）">
                      {group.directCount}
                    </span>
                    <span className={`pill ${checkedGroupIds.has(group.id) ? "" : "muted"}`}>
                      {checkedGroupIds.has(group.id) ? "已选择" : "未选择"}
                    </span>
                  </>
                )}
              />
            </>
          )}
        </section>

        <div className="home-side">
          <section className="panel">
            <div className="panel-head">
              <h3>上次扫描</h3>
              {lastScan && (
                <span className={`scan-status ${lastScan.status}`}>
                  {lastScan.status === "completed" ? "已完成" : lastScan.status}
                </span>
              )}
            </div>
            {lastScan ? (
              <>
                <p className="scan-time">{formatDate(lastScan.finishedAt || lastScan.startedAt)}</p>
                <div className="scan-metrics">
                  <div>
                    <strong>{lastScan.total}</strong>
                    <span>文件</span>
                  </div>
                  <div>
                    <strong>+{lastScan.added}</strong>
                    <span>新增</span>
                  </div>
                  <div>
                    <strong>{lastScan.updated}</strong>
                    <span>更新</span>
                  </div>
                  <div>
                    <strong>{lastScan.missing}</strong>
                    <span>丢失</span>
                  </div>
                </div>
                {lastScan.corrupt > 0 && (
                  <p className="text-warn small">
                    <Icon name="alert" size={13} /> {lastScan.corrupt} 个包无法解析
                  </p>
                )}
              </>
            ) : (
              <p className="empty-hint">尚未执行扫描。</p>
            )}
          </section>

          <section className="panel">
            <div className="panel-head">
              <h3>快捷操作</h3>
            </div>
            <div className="quick-actions">
              <button type="button" onClick={() => openPath(addonPath)} disabled={!addonPath}>
                <Icon name="folder-open" size={17} />
                <span>
                  打开 AddonPackages
                  <em className="mono">{addonPath}</em>
                </span>
              </button>
              <button type="button" onClick={() => onNavigate("library")}>
                <Icon name="library" size={17} />
                <span>浏览资源库</span>
              </button>
              <button type="button" onClick={() => onNavigate("settings")}>
                <Icon name="settings" size={17} />
                <span>管理资源库与设置</span>
              </button>
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}
