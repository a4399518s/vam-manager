import { useCallback, useEffect, useRef, useState } from "react";

import {
  api,
  onHubInstallComplete,
  onHubInstallError,
  onAiTagComplete,
  onAiTagProgress,
  onCharacterIndexComplete,
  onCharacterIndexProgress,
  onHubInstallProgress,
  onScanComplete,
  onScanError,
  onScanProgress,
} from "./api";
import { Icon } from "./components/Icon";
import { Onboarding } from "./components/Onboarding";
import { Sidebar } from "./components/Sidebar";
import { TopBar } from "./components/TopBar";
import type {
  AiTagProgress,
  Bootstrap,
  CharacterIndexProgress,
  HubInstallProgress,
  Page,
  ScanProgress,
} from "./types";
import { formatBytes } from "./utils";
import { CharactersView } from "./views/CharactersView";
import { HomeView } from "./views/HomeView";
import { GroupsView } from "./views/GroupsView";
import { HubView } from "./views/HubView";
import { LibraryView } from "./views/LibraryView";
import { OnDemandView } from "./views/OnDemandView";
import { SettingsView } from "./views/SettingsView";
import { TagsView } from "./views/TagsView";
import { TrashView } from "./views/TrashView";

type ToastKind = "info" | "success" | "error";

interface ToastState {
  message: string;
  kind: ToastKind;
}

const PHASE_LABELS: Record<string, string> = {
  walking: "遍历文件",
  parsing: "解析元数据",
  writing: "写入索引",
  done: "完成",
  error: "出错",
};

export default function App() {
  const [boot, setBoot] = useState<Bootstrap | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [page, setPage] = useState<Page>("home");
  const [scanning, setScanning] = useState(false);
  const [progress, setProgress] = useState<ScanProgress | null>(null);
  const [scanVersion, setScanVersion] = useState(0);
  const [gameRunning, setGameRunning] = useState(false);
  const [hubProgress, setHubProgress] = useState<HubInstallProgress | null>(null);
  const [aiProgress, setAiProgress] = useState<AiTagProgress | null>(null);
  const [characterProgress, setCharacterProgress] =
    useState<CharacterIndexProgress | null>(null);
  const [characterVersion, setCharacterVersion] = useState(0);
  const [toast, setToast] = useState<ToastState | null>(null);
  const toastTimer = useRef<number | undefined>(undefined);

  const pushToast = useCallback((message: string, kind: ToastKind = "info") => {
    setToast({ message, kind });
    window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 4200);
  }, []);

  const refresh = useCallback(async () => {
    try {
      const data = await api.bootstrap();
      setBoot(data);
      setGameRunning(data.gameRunning);
      setError(null);
    } catch (cause) {
      setError(String(cause));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    let disposed = false;
    let unlisteners: Array<() => void> = [];
    Promise.all([
      onScanProgress((payload) => {
        setProgress(payload);
        // 兜底：任何扫描（含 Hub 下载后的自动增量扫描）只要报 done/error
        // 就收起进度条，避免后端漏发 scan-complete 时永远卡在“完成”。
        if (payload.done) {
          setScanning(false);
        } else {
          setScanning(true);
        }
      }),
      onScanComplete((result) => {
        const parts = [`${result.total} 个文件`];
        if (result.added) parts.push(`新增 ${result.added}`);
        if (result.updated) parts.push(`更新 ${result.updated}`);
        if (result.missing) parts.push(`丢失 ${result.missing}`);
        if (result.corrupt) parts.push(`损坏 ${result.corrupt}`);
        pushToast(`扫描完成：${parts.join("，")}`, result.corrupt ? "error" : "success");
        setScanning(false);
        setProgress(null);
        setScanVersion((value) => value + 1);
        void refresh();
      }),
      onScanError((message) => {
        pushToast(message, "error");
        setScanning(false);
        setProgress(null);
      }),
    ]).then((list) => {
      if (disposed) {
        list.forEach((unlisten) => unlisten());
      } else {
        unlisteners = list;
      }
    });
    return () => {
      disposed = true;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [pushToast, refresh]);

  // Hub 安装任务：进度 / 完成 / 失败（全局监听，切页不丢）。
  useEffect(() => {
    let disposed = false;
    let unlisteners: Array<() => void> = [];
    Promise.all([
      onHubInstallProgress((payload) => setHubProgress(payload)),
      onHubInstallComplete((report) => {
        const parts = [`下载 ${report.downloaded} 个`];
        if (report.failed.length) parts.push(`${report.failed.length} 个失败`);
        if (report.unresolved.length) parts.push(`${report.unresolved.length} 个依赖无法解析`);
        pushToast(
          report.cancelled
            ? `安装已取消（${parts.join("，")}）`
            : `Hub 安装完成：${parts.join("，")}`,
          report.failed.length || report.unresolved.length ? "error" : "success",
        );
        setHubProgress(null);
        // 安装后索引会变化，强制资源库重新查询，否则卡片仍显示旧的缺失依赖标记。
        setScanVersion((value) => value + 1);
        void refresh();
      }),
      onHubInstallError((message) => {
        pushToast(message, "error");
        setHubProgress(null);
      }),
    ]).then((list) => {
      if (disposed) list.forEach((unlisten) => unlisten());
      else unlisteners = list;
    });
    return () => {
      disposed = true;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [pushToast, refresh]);

  // AI 自动打标签任务：全局进度 / 完成，切页也能看到并取消。
  useEffect(() => {
    let disposed = false;
    let unlisteners: Array<() => void> = [];
    Promise.all([
      onAiTagProgress((payload) => {
        if (!disposed) setAiProgress(payload);
      }),
      onAiTagComplete((report) => {
        if (disposed) return;
        setAiProgress(null);
        const detecting = report.mode === "detect";
        const parts = detecting
          ? [`${report.tagged} 个包已检测`]
          : [`${report.tagged} 个包已打标签`, `新增 ${report.tagsAdded} 个标签`];
        if (report.failed > 0) parts.push(`${report.failed} 个失败`);
        pushToast(
          report.cancelled
            ? `${detecting ? "人物检测" : "AI 打标签"}已取消（${parts.join("，")}）`
            : `${detecting ? "人物检测" : "AI 打标签"}完成：${parts.join("，")}`,
          report.failed > 0 ? "error" : "success",
        );
        // 标签变化会影响卡片与筛选，强制资源库重新查询。
        setScanVersion((value) => value + 1);
      }),
    ]).then((list) => {
      if (disposed) list.forEach((unlisten) => unlisten());
      else unlisteners = list;
    });
    return () => {
      disposed = true;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [pushToast]);

  // 人物索引任务：全局进度 / 完成，切页也能看到并取消。
  useEffect(() => {
    let disposed = false;
    let unlisteners: Array<() => void> = [];
    Promise.all([
      onCharacterIndexProgress((payload) => {
        if (!disposed) setCharacterProgress(payload.running ? payload : null);
      }),
      onCharacterIndexComplete((report) => {
        if (disposed) return;
        setCharacterProgress(null);
        const parts = [`${report.characters} 个人物`, `解析 ${report.processed} 个包`];
        if (report.failed > 0) parts.push(`${report.failed} 个包失败`);
        pushToast(
          report.cancelled
            ? `人物索引已取消（${parts.join("，")}）`
            : `人物索引完成：${parts.join("，")}`,
          report.failed > 0 ? "error" : "success",
        );
        setCharacterVersion((value) => value + 1);
      }),
    ]).then((list) => {
      if (disposed) list.forEach((unlisten) => unlisten());
      else unlisteners = list;
    });
    return () => {
      disposed = true;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [pushToast]);

  useEffect(() => {
    let alive = true;
    const tick = async () => {
      try {
        const running = await api.isGameRunning();
        if (alive) setGameRunning(running);
      } catch {
        // 检测失败不影响主流程
      }
    };
    const timer = window.setInterval(tick, 6000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    return () => window.clearTimeout(toastTimer.current);
  }, []);

  const handleScan = useCallback(async () => {
    if (!boot?.currentGameId) {
      pushToast("请先添加游戏本体", "error");
      return;
    }
    setScanning(true);
    setProgress(null);
    try {
      await api.startScan(boot.currentGameId);
    } catch (cause) {
      setScanning(false);
      pushToast(String(cause), "error");
    }
  }, [boot?.currentGameId, pushToast]);

  const handleCancelScan = useCallback(async () => {
    try {
      await api.cancelScan();
      pushToast("正在取消扫描…");
    } catch (cause) {
      pushToast(String(cause), "error");
    }
  }, [pushToast]);

  const handleCancelHubInstall = useCallback(async () => {
    try {
      await api.hubCancelInstall();
      pushToast("正在取消安装…");
    } catch (cause) {
      pushToast(String(cause), "error");
    }
  }, [pushToast]);

  const handleCancelAiTag = useCallback(async () => {
    try {
      await api.aiTagCancel();
      pushToast("正在取消任务…");
    } catch (cause) {
      pushToast(String(cause), "error");
    }
  }, [pushToast]);

  const handleCancelCharacters = useCallback(async () => {
    try {
      await api.characterIndexCancel();
      pushToast("正在取消人物索引…");
    } catch (cause) {
      pushToast(String(cause), "error");
    }
  }, [pushToast]);

  const handleLaunch = useCallback(async () => {
    if (!boot?.currentGameId) {
      pushToast("请先添加游戏本体", "error");
      return;
    }
    try {
      await api.launchGame(boot.currentGameId);
      pushToast("VaM 启动中…", "success");
      window.setTimeout(async () => {
        try {
          setGameRunning(await api.isGameRunning());
        } catch {
          // 忽略检测失败
        }
      }, 2500);
    } catch (cause) {
      pushToast(String(cause), "error");
    }
  }, [boot?.currentGameId, pushToast]);

  const handleSwitchGame = useCallback(
    async (gameId: string) => {
      if (!gameId || gameId === boot?.currentGameId) return;
      try {
        await api.setCurrentGame(gameId);
        await refresh();
        pushToast("已切换当前游戏", "success");
      } catch (cause) {
        pushToast(String(cause), "error");
      }
    },
    [boot?.currentGameId, refresh, pushToast],
  );

  const handleSettingChange = useCallback(
    async (key: string, value: string) => {
      // 错误向上抛出，由设置页统一提示；不要在这里吞掉，
      // 否则保存失败会被后续的「连接失败」提示覆盖，极难定位。
      await api.setSetting(key, value);
      setBoot((previous) =>
        previous
          ? { ...previous, settings: { ...previous.settings, [key]: value } }
          : previous,
      );
    },
    [],
  );

  if (!boot) {
    return (
      <div className="splash">
        <div className="brand-mark large">
          <span>V</span>
        </div>
        {error ? (
          <>
            <h2>无法读取本地数据</h2>
            <p className="mono splash-error">{error}</p>
            <button type="button" className="btn primary" onClick={() => void refresh()}>
              重试
            </button>
          </>
        ) : (
          <>
            <h2>VaM Manager</h2>
            <p>正在加载本地索引…</p>
            <div className="splash-bar">
              <span />
            </div>
          </>
        )}
      </div>
    );
  }

  if (boot.games.length === 0) {
    return (
      <>
        <Onboarding
          onAdded={() => {
            void refresh();
            setPage("settings");
            pushToast("游戏已添加，请在设置中添加你的资源库目录", "success");
          }}
          onError={(message) => pushToast(message, "error")}
        />
        {toast && <Toast toast={toast} onClose={() => setToast(null)} />}
      </>
    );
  }

  const privacyBlur = boot.settings.privacy_blur === "1";

  return (
    <div className={`app-shell ${privacyBlur ? "privacy-on" : ""}`}>
      <Sidebar page={page} onNavigate={setPage} version={boot.version} />
      <div className="main">
        <TopBar
          boot={boot}
          scanning={scanning}
          gameRunning={gameRunning}
          onSwitchGame={handleSwitchGame}
          onScan={handleScan}
          onLaunch={handleLaunch}
          onOpenTrash={() => setPage("trash")}
        />
        <main className="content">
          {page === "home" && (
            <HomeView
              boot={boot}
              scanning={scanning}
              gameRunning={gameRunning}
              onScan={handleScan}
              onLaunch={handleLaunch}
              onNavigate={setPage}
              onRefreshBootstrap={() => void refresh()}
              onToast={pushToast}
            />
          )}
          {page === "groups" && (
            <GroupsView
              boot={boot}
              gameRunning={gameRunning}
              onToast={pushToast}
              onLaunch={() => void handleLaunch()}
              onNavigateLibrary={() => setPage("library")}
            />
          )}
          {page === "tags" && <TagsView boot={boot} onToast={pushToast} />}
          {page === "hub" && (
            <HubView
              boot={boot}
              hubProgress={hubProgress}
              onToast={pushToast}
            />
          )}
          {page === "library" &&
            (boot.currentGameId ? (
              <LibraryView
                key={boot.currentGameId}
                boot={boot}
                scanning={scanning}
                scanVersion={scanVersion}
                onScan={handleScan}
                onRefreshBootstrap={() => void refresh()}
                onToast={pushToast}
              />
            ) : (
              <div className="empty-state">
                <h3>尚未选择游戏</h3>
                <p>请在顶部选择或添加一个游戏本体。</p>
              </div>
            ))}
          {page === "characters" &&
            (boot.currentGameId ? (
              <CharactersView
                key={boot.currentGameId}
                boot={boot}
                version={characterVersion}
                onToast={pushToast}
              />
            ) : (
              <div className="empty-state">
                <h3>尚未选择游戏</h3>
                <p>请在顶部选择或添加一个游戏本体。</p>
              </div>
            ))}
          {page === "ondemand" && (
            <OnDemandView
              boot={boot}
              gameRunning={gameRunning}
              onToast={pushToast}
              onLaunch={() => void handleLaunch()}
              onNavigateLibrary={() => setPage("library")}
            />
          )}
          {page === "trash" && (
            <TrashView
              boot={boot}
              onRefreshBootstrap={() => void refresh()}
              onToast={pushToast}
            />
          )}
          {page === "settings" && (
            <SettingsView
              boot={boot}
              onRefreshBootstrap={() => void refresh()}
              onSettingChange={handleSettingChange}
              onToast={pushToast}
            />
          )}
        </main>
      </div>

      {scanning ||
      (hubProgress !== null && page !== "hub") ||
      aiProgress !== null ||
      characterProgress !== null ? (
        <div className="dock-stack">
          {scanning && (
            <div className="scan-dock">
              <div className="scan-dock-head">
                <span className="pulse-dot live" />
                <strong>
                  {progress ? PHASE_LABELS[progress.phase] ?? progress.phase : "准备扫描"}
                </strong>
                <span className="scan-count">
                  {progress
                    ? `${progress.scanned.toLocaleString("zh-CN")} / ${progress.total.toLocaleString("zh-CN")}`
                    : "正在遍历…"}
                </span>
                <button type="button" className="icon-btn" onClick={handleCancelScan} title="取消扫描">
                  <Icon name="close" size={15} />
                </button>
              </div>
              <div className="scan-bar">
                <span
                  style={{
                    width:
                      progress && progress.total > 0
                        ? `${Math.min(100, (progress.scanned / progress.total) * 100)}%`
                        : "12%",
                  }}
                />
              </div>
              {progress?.currentPath && (
                <div className="scan-current mono" title={progress.currentPath}>
                  {progress.currentPath}
                </div>
              )}
            </div>
          )}

          {/* 全局安装进度：在资源库点“一键下载缺失依赖”时也能看到下载进度 */}
          {hubProgress !== null && page !== "hub" && (
            <div className="scan-dock hub-install-dock">
              <div className="scan-dock-head">
                <span className="pulse-dot live" />
                <strong>{hubProgress.title}</strong>
                <span className="scan-count">
                  {`文件 ${Math.min(hubProgress.doneFiles + hubProgress.failedFiles, hubProgress.totalFiles)} / ${hubProgress.totalFiles}`}
                  {hubProgress.bytesTotal > 0 &&
                    ` · ${formatBytes(hubProgress.bytesDone)} / ${formatBytes(hubProgress.bytesTotal)}`}
                </span>
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => void handleCancelHubInstall()}
                  title="取消安装"
                >
                  <Icon name="close" size={15} />
                </button>
              </div>
              <div className="scan-bar">
                <span
                  style={{
                    width: `${
                      hubProgress.totalFiles > 0
                        ? Math.min(
                            100,
                            ((hubProgress.doneFiles + hubProgress.failedFiles) /
                              hubProgress.totalFiles) *
                              100,
                          )
                        : 8
                    }%`,
                  }}
                />
              </div>
              {hubProgress.currentFile && (
                <div className="scan-current mono" title={hubProgress.currentFile}>
                  {hubProgress.currentFile}
                </div>
              )}
            </div>
          )}

          {aiProgress !== null && (
            <div className="scan-dock ai-tag-dock">
              <div className="scan-dock-head">
                <span className="pulse-dot live" />
                <strong>{aiProgress.mode === "detect" ? "正在人物检测" : "AI 正在打标签"}</strong>
                <span className="scan-count">
                  {aiProgress.mode === "detect"
                    ? `${Math.min(aiProgress.done, aiProgress.total)} / ${aiProgress.total} · 已检测 ${aiProgress.tagged}`
                    : `${Math.min(aiProgress.done, aiProgress.total)} / ${aiProgress.total} · 新增 ${aiProgress.tagsAdded} 个标签`}
                </span>
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => void handleCancelAiTag()}
                  title="取消任务"
                >
                  <Icon name="close" size={15} />
                </button>
              </div>
              <div className="scan-bar">
                <span
                  style={{
                    width: `${
                      aiProgress.total > 0
                        ? Math.min(100, (aiProgress.done / aiProgress.total) * 100)
                        : 8
                    }%`,
                  }}
                />
              </div>
              {aiProgress.currentTitle && (
                <div className="scan-current mono" title={aiProgress.currentTitle}>
                  {aiProgress.currentTitle}
                </div>
              )}
            </div>
          )}

          {characterProgress !== null && (
            <div className="scan-dock character-index-dock">
              <div className="scan-dock-head">
                <span className="pulse-dot live" />
                <strong>正在重建人物索引</strong>
                <span className="scan-count">
                  {`${Math.min(characterProgress.processed, characterProgress.total)} / ${characterProgress.total} 个包 · 已发现 ${characterProgress.characters} 个人物`}
                </span>
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => void handleCancelCharacters()}
                  title="取消索引"
                >
                  <Icon name="close" size={15} />
                </button>
              </div>
              <div className="scan-bar">
                <span
                  style={{
                    width: `${
                      characterProgress.total > 0
                        ? Math.min(
                            100,
                            (characterProgress.processed / characterProgress.total) * 100,
                          )
                        : 8
                    }%`,
                  }}
                />
              </div>
              {characterProgress.current && (
                <div className="scan-current mono" title={characterProgress.current}>
                  {characterProgress.current}
                </div>
              )}
            </div>
          )}
        </div>
      ) : null}

      {toast && <Toast toast={toast} onClose={() => setToast(null)} />}
    </div>
  );
}

function Toast({ toast, onClose }: { toast: ToastState; onClose: () => void }) {
  return (
    <div className={`toast ${toast.kind}`}>
      <Icon
        name={toast.kind === "error" ? "alert" : toast.kind === "success" ? "check" : "info"}
        size={16}
      />
      <span>{toast.message}</span>
      <button type="button" className="icon-btn" onClick={onClose} aria-label="关闭提示">
        <Icon name="close" size={13} />
      </button>
    </div>
  );
}
