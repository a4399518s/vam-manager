import { useCallback, useEffect, useState } from "react";

import { api } from "../api";
import { GroupTree } from "../components/GroupTree";
import { Icon } from "../components/Icon";
import type { Bootstrap, OdSelectionPreview, Page, PackageGroup } from "../types";
import { formatBytes } from "../utils";

interface HomeViewProps {
  boot: Bootstrap;
  /** 顶部「同步链接」完成后的自增版本号，用于刷新链接概览。 */
  odVersion?: number;
  onNavigate: (page: Page) => void;
  onRefreshBootstrap: () => void;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

export function HomeView({
  boot,
  odVersion,
  onNavigate,
  onRefreshBootstrap,
  onToast,
}: HomeViewProps) {
  const [groups, setGroups] = useState<PackageGroup[]>([]);
  const [checkedGroupIds, setCheckedGroupIds] = useState<Set<string>>(new Set());
  const [savingGroups, setSavingGroups] = useState(false);
  const [missingDeps, setMissingDeps] = useState(0);
  const [busy, setBusy] = useState<string | null>(null);
  const [preview, setPreview] = useState<OdSelectionPreview | null>(null);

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

  // 勾选变化后刷新「同步链接」概览：连续勾选只发一次请求。
  useEffect(() => {
    const gameId = boot.currentGameId;
    if (!gameId) return;
    let alive = true;
    const timer = window.setTimeout(() => {
      api
        .odPreviewGroups(gameId, [...checkedGroupIds])
        .then((data) => {
          if (alive) setPreview(data);
        })
        .catch(() => {
          if (alive) setPreview(null);
        });
    }, 180);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
    // boot 每次刷新（索引完成等）都会产生新对象，odVersion 在同步链接后自增，二者都会触发重算。
  }, [boot, checkedGroupIds, odVersion]);

  const primaryLibrary = boot.libraries.find((library) => library.enabled) ?? boot.libraries[0];
  const game = boot.games.find((item) => item.id === boot.currentGameId) ?? boot.games[0];
  const launchMode = game?.launchMode === "vr" ? "vr" : "desktop";
  // VaM 的版本号写在安装目录名里，例如 C:\Games\VaM\1.22.0.3
  const gameVersion = game?.rootDir?.replace(/[\\/]+$/, "").split(/[\\/]/).pop();
  const aiConfigured = Boolean(
    boot.settings.llm_base_url?.trim() && boot.settings.llm_model?.trim(),
  );
  const aiEnabled = aiConfigured && boot.settings.ai_enabled !== "0";
  const detectConfigured = Boolean(
    boot.settings.person_detect_python?.trim() ||
      boot.settings.person_detect_venv_dir?.trim() ||
      boot.settings.person_detect_yolo?.trim(),
  );
  const detectEnabled = detectConfigured && boot.settings.person_detect_enabled !== "0";
  const proxyEnabled = boot.settings.proxy_enabled !== "0";
  const proxyAddress = `${boot.settings.proxy_host?.trim() || "127.0.0.1"}:${
    boot.settings.proxy_port?.trim() || "10088"
  }`;

  // 同步链接概览：跟随当前勾选的分组实时计算。
  const linkTotal = preview?.total ?? 0;
  const linkLinked = preview?.linkedCount ?? 0;
  const linkRoot = preview?.rootPackages.length ?? 0;
  const linkDependency = preview?.dependencyPackages.length ?? 0;
  const linkPercent = linkTotal > 0 ? Math.round((linkLinked / linkTotal) * 100) : 0;
  const linkStale = linkTotal !== linkLinked;

  async function openPath(path: string) {
    if (!path) return;
    try {
      await api.openFolder(path);
    } catch (error) {
      onToast(String(error), "error");
    }
  }

  /** 快捷操作里的开关 / 启动方式：执行后刷新 bootstrap 让状态回显。 */
  async function runAction(key: string, action: () => Promise<unknown>, success: string) {
    setBusy(key);
    try {
      await action();
      onRefreshBootstrap();
      onToast(success, "success");
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setBusy(null);
    }
  }

  function changeLaunchMode(mode: "desktop" | "vr") {
    if (!game || launchMode === mode) return;
    void runAction(
      "launch-mode",
      () => api.updateGame(game.id, game.name, mode),
      mode === "vr" ? "启动方式已切换为 VR" : "启动方式已切换为桌面",
    );
  }

  // 首页直接勾选分组：先本地回显，再写入按需启动的选择集，失败时回滚。
  const toggleGroup = useCallback(
    async (group: PackageGroup, checked: boolean) => {
      const gameId = boot.currentGameId;
      if (!gameId) return;
      const previous = checkedGroupIds;
      const next = new Set(previous);
      if (checked) next.add(group.id);
      else next.delete(group.id);
      setCheckedGroupIds(next);
      setSavingGroups(true);
      try {
        await api.odSaveGroups(gameId, [...next]);
      } catch (error) {
        setCheckedGroupIds(previous);
        onToast(String(error), "error");
      } finally {
        setSavingGroups(false);
      }
    },
    [boot.currentGameId, checkedGroupIds, onToast],
  );

  return (
    <div className="home-view">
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

      {boot.currentGameId && (
        <section className="panel od-preview-panel">
          <div className="panel-head">
            <div>
              <h3>同步链接</h3>
              <span className="muted small">
                {preview?.linksDir ?? "游戏 AddonPackages/link 目录"}
              </span>
            </div>
            <span className="muted small">
              {preview?.gameRunning
                ? "VaM 正在运行，操作已锁定"
                : "链接仅占目录项，选择包自动写入 VaM 收藏"}
            </span>
          </div>

          <div className="od-preview-stats">
            <div>
              <strong>{linkTotal}</strong>
              <span>共计包</span>
            </div>
            <div>
              <strong>{linkLinked}</strong>
              <span>已链接</span>
            </div>
            <div>
              <strong>{linkRoot}</strong>
              <span>选择包</span>
            </div>
            <div>
              <strong>{linkDependency}</strong>
              <span>依赖关联包</span>
            </div>
          </div>

          {linkTotal > 0 && (
            <div className="od-progress" title={`已链接 ${linkLinked} / ${linkTotal}`}>
              <div className="od-progress-fill" style={{ transform: `scaleX(${linkPercent / 100})` }} />
            </div>
          )}

          {linkStale ? (
            <p className="home-sync-warn">
              <Icon name="alert" size={13} />
              共 {linkTotal} 个包，已链接 {linkLinked} 个，请在顶部点击「同步链接」应用当前选择
            </p>
          ) : (
            <p className="muted small">
              {checkedGroupIds.size === 0
                ? "未勾选分组：链接与当前分组一致"
                : `已勾选 ${checkedGroupIds.size} 个分组，链接已与当前选择一致`}
            </p>
          )}

          {preview && preview.missing.length > 0 && (
            <div className="od-banner warn">
              <Icon name="alert" size={16} />
              <span>
                {preview.missing.length} 个依赖本地缺失：
                {preview.missing.slice(0, 3).join("、")}
                {preview.missing.length > 3 ? "…" : ""}
              </span>
            </div>
          )}
        </section>
      )}

      <div className="home-columns">
        <section className="panel home-panel-groups">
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
                {savingGroups ? " · 保存中…" : " · 勾选后自动保存"}
              </p>
              <GroupTree
                groups={groups}
                activeIds={checkedGroupIds}
                checkedIds={checkedGroupIds}
                onToggle={(group, checked) => void toggleGroup(group, checked)}
                className="plain home-group-tree"
                renderRight={(group) => (
                  <span className="group-tree-count" title="本分组的包数量（不含子分组）">
                    {group.directCount}
                  </span>
                )}
              />
            </>
          )}
        </section>

        <div className="home-side">
          <section className="panel">
            <div className="panel-head">
              <h3>游戏本体</h3>
              {gameVersion && <span className="pill mono">{gameVersion}</span>}
            </div>
            {game ? (
              <>
                <button
                  type="button"
                  className="config-path"
                  onClick={() => void openPath(game.rootDir)}
                  title="点击打开游戏本体目录"
                >
                  <Icon name="folder-open" size={15} />
                  <span className="mono">{game.rootDir}</span>
                </button>
                <div className="config-foot">
                  <span className="muted small">{game.name}</span>
                  <button
                    type="button"
                    className="btn subtle sm"
                    onClick={() => onNavigate("settings")}
                  >
                    修改
                  </button>
                </div>
              </>
            ) : (
              <p className="empty-hint">尚未添加游戏本体，请到设置页添加。</p>
            )}
          </section>

          <section className="panel">
            <div className="panel-head">
              <h3>快捷操作</h3>
            </div>
            <div className="config-list">
              <div className={`config-row${game ? "" : " disabled"}`}>
                <div className="config-main">
                  <strong>启动方式</strong>
                  <span>顶部「启动 VaM」按此模式启动</span>
                </div>
                <div className="launch-mode" role="group" aria-label="启动方式">
                  <button
                    type="button"
                    className={launchMode === "desktop" ? "active" : ""}
                    onClick={() => changeLaunchMode("desktop")}
                    disabled={!game || busy === "launch-mode"}
                  >
                    桌面启动
                  </button>
                  <button
                    type="button"
                    className={launchMode === "vr" ? "active" : ""}
                    onClick={() => changeLaunchMode("vr")}
                    disabled={!game || busy === "launch-mode"}
                  >
                    VR 启动
                  </button>
                </div>
              </div>

              <div className={`config-row${primaryLibrary ? "" : " disabled"}`}>
                <div className="config-main">
                  <strong>资源库</strong>
                  {primaryLibrary ? (
                    <button
                      type="button"
                      className="config-path inline"
                      onClick={() => void openPath(primaryLibrary.path)}
                      title="点击打开资源库目录"
                    >
                      <span className="mono">{primaryLibrary.path}</span>
                    </button>
                  ) : (
                    <span>未配置，请到设置页添加资源库目录</span>
                  )}
                </div>
                <div className="config-actions">
                  {primaryLibrary && (
                    <button
                      type="button"
                      className="btn subtle sm"
                      disabled={busy === "library"}
                      onClick={() =>
                        void runAction(
                          "library",
                          () =>
                            api.setLibraryEnabled(primaryLibrary.id, !primaryLibrary.enabled),
                          primaryLibrary.enabled ? "资源库已停用" : "资源库已启用",
                        )
                      }
                    >
                      {primaryLibrary.enabled ? "禁用" : "启用"}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => onNavigate("settings")}
                  >
                    修改
                  </button>
                </div>
              </div>

              <div className="config-row">
                <div className="config-main">
                  <strong>数据位置</strong>
                  <button
                    type="button"
                    className="config-path inline"
                    onClick={() => void openPath(boot.dataDir)}
                    title="点击打开数据目录"
                  >
                    <span className="mono">{boot.dataDir}</span>
                  </button>
                </div>
                <div className="config-actions">
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => onNavigate("settings")}
                  >
                    修改
                  </button>
                </div>
              </div>

              <div className={`config-row${aiConfigured ? "" : " disabled"}`}>
                <div className="config-main">
                  <strong>AI 能力</strong>
                  <span>
                    {aiConfigured
                      ? aiEnabled
                        ? "已启用 · 大模型打标签可用"
                        : "已禁用 · 启动打标签任务会被拦截"
                      : "未配置，请先设置接口地址与模型名称"}
                  </span>
                </div>
                <div className="config-actions">
                  {aiConfigured && (
                    <button
                      type="button"
                      className="btn subtle sm"
                      disabled={busy === "ai"}
                      onClick={() =>
                        void runAction(
                          "ai",
                          () => api.setSetting("ai_enabled", aiEnabled ? "0" : "1"),
                          aiEnabled ? "AI 能力已禁用" : "AI 能力已启用",
                        )
                      }
                    >
                      {aiEnabled ? "禁用" : "启用"}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => onNavigate("settings")}
                  >
                    {aiConfigured ? "修改" : "配置"}
                  </button>
                </div>
              </div>

              <div className={`config-row${detectConfigured ? "" : " disabled"}`}>
                <div className="config-main">
                  <strong>人物检测</strong>
                  <span>
                    {detectConfigured
                      ? detectEnabled
                        ? "已启用 · YOLO + MiVOLO v2 可用"
                        : "已禁用 · 启动检测任务会被拦截"
                      : "未配置，请先安装 Python 环境与模型"}
                  </span>
                </div>
                <div className="config-actions">
                  {detectConfigured && (
                    <button
                      type="button"
                      className="btn subtle sm"
                      disabled={busy === "detect"}
                      onClick={() =>
                        void runAction(
                          "detect",
                          () => api.setSetting("person_detect_enabled", detectEnabled ? "0" : "1"),
                          detectEnabled ? "人物检测已禁用" : "人物检测已启用",
                        )
                      }
                    >
                      {detectEnabled ? "禁用" : "启用"}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => onNavigate("settings")}
                  >
                    {detectConfigured ? "修改" : "配置"}
                  </button>
                </div>
              </div>

              <div className="config-row">
                <div className="config-main">
                  <strong>网络代理</strong>
                  <span className="mono">
                    {proxyAddress}
                    {proxyEnabled ? "" : " · 已禁用"}
                  </span>
                </div>
                <div className="config-actions">
                  <button
                    type="button"
                    className="btn subtle sm"
                    disabled={busy === "proxy"}
                    onClick={() =>
                      void runAction(
                        "proxy",
                        () => api.setSetting("proxy_enabled", proxyEnabled ? "0" : "1"),
                        proxyEnabled ? "代理已禁用" : "代理已启用",
                      )
                    }
                  >
                    {proxyEnabled ? "禁用" : "启用"}
                  </button>
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => onNavigate("settings")}
                  >
                    配置
                  </button>
                </div>
              </div>
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}
