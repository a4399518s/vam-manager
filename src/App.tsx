import { useCallback, useEffect, useRef, useState } from "react";

import {
  api,
  onHubInstallComplete,
  onHubInstallError,
  onAiTagComplete,
  onAiTagProgress,
  onCharacterIndexComplete,
  onCharacterIndexProgress,
  onClothingIndexComplete,
  onClothingIndexProgress,
  onJointIndexComplete,
  onJointIndexProgress,
  onHubInstallProgress,
  onScanComplete,
  onScanError,
  onScanProgress,
} from "./api";
import { Icon } from "./components/Icon";
import { BackgroundTasksDialog, type BackgroundTaskPlan } from "./components/BackgroundTasksDialog";
import { Onboarding } from "./components/Onboarding";
import { ResourceSyncDialog } from "./components/ResourceSyncDialog";
import { Sidebar } from "./components/Sidebar";
import { TopBar } from "./components/TopBar";
import type {
  AiTagProgress,
  Bootstrap,
  CharacterIndexProgress,
  ClothingIndexProgress,
  HubInstallProgress,
  JointIndexProgress,
  Page,
  QueueTask,
  ScanProgress,
  TaskKind,
} from "./types";
import { formatBytes } from "./utils";
import { CharactersView } from "./views/CharactersView";
import { ClothingView } from "./views/ClothingView";
import { HomeView } from "./views/HomeView";
import { GroupsView } from "./views/GroupsView";
import { HubView } from "./views/HubView";
import { LibraryView } from "./views/LibraryView";
import { OnDemandView } from "./views/OnDemandView";
import { SettingsView } from "./views/SettingsView";
import { TagsView } from "./views/TagsView";
import { TasksView } from "./views/TasksView";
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

/** 单个任务的执行结果，用于推进全局任务队列。 */
interface TaskOutcome {
  ok: boolean;
  cancelled?: boolean;
  detail?: string;
}

const TASK_LABELS: Record<TaskKind, string> = {
  scan: "更新数据库",
  background: "后台任务",
  sync: "资源同步",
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
  const [clothingProgress, setClothingProgress] =
    useState<ClothingIndexProgress | null>(null);
  const [clothingVersion, setClothingVersion] = useState(0);
  const [jointProgress, setJointProgress] = useState<JointIndexProgress | null>(null);
  const [tasksOpen, setTasksOpen] = useState(false);
  const [syncOpen, setSyncOpen] = useState(false);
  const [syncingLinks, setSyncingLinks] = useState(false);
  const [odVersion, setOdVersion] = useState(0);
  // 全局任务队列：同一时间仅执行一个任务，同类型任务不重复排队。
  const [taskList, setTaskList] = useState<QueueTask[]>([]);
  const [activeStage, setActiveStage] = useState<string | null>(null);
  const tasksRef = useRef<QueueTask[]>([]);
  const runnerActiveRef = useRef(false);
  const taskSeqRef = useRef(0);
  const gameIdRef = useRef<string | null>(null);
  const pendingRef = useRef(new Map<string, (outcome: TaskOutcome) => void>());
  const llmReadyRef = useRef(false);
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
    llmReadyRef.current = Boolean(
      boot?.settings.llm_base_url?.trim() && boot?.settings.llm_model?.trim(),
    );
  }, [boot?.settings.llm_base_url, boot?.settings.llm_model]);

  useEffect(() => {
    gameIdRef.current = boot?.currentGameId ?? null;
  }, [boot?.currentGameId]);

  // 任务队列的可见状态：每次变更都以新的数组下标更新，保证列表页刷新。
  const publishTasks = useCallback(() => {
    setTaskList([...tasksRef.current]);
  }, []);

  /** 等待某个后端任务的完成事件；完成时由对应事件处理器 resolve。 */
  const waitForTask = useCallback(
    (key: string) =>
      new Promise<TaskOutcome>((resolve) => {
        pendingRef.current.set(key, resolve);
      }),
    [],
  );

  const settleTask = useCallback((key: string, outcome: TaskOutcome) => {
    const resolve = pendingRef.current.get(key);
    if (resolve) {
      pendingRef.current.delete(key);
      resolve(outcome);
    }
  }, []);

  /** 执行单个任务，返回结果；任务内容与顺序在此集中维护。 */
  const executeTask = useCallback(
    async (task: QueueTask): Promise<TaskOutcome> => {
      const gameId = gameIdRef.current;
      if (!gameId) return { ok: false, detail: "请先添加游戏本体" };

      if (task.kind === "scan") {
        setScanning(true);
        await api.startScan(gameId);
        return waitForTask("scan");
      }

      if (task.kind === "sync" && task.sync) {
        const { action, characters, clothing } = task.sync;
        const parts: string[] = [];
        if (action === "sync") {
          if (characters) {
            const report = await api.characterSyncPresets();
            parts.push(`人物预设 ${report.synced} 个`);
            if (report.failed > 0) parts.push(`${report.failed} 个失败`);
          }
          if (clothing) {
            const report = await api.clothingSyncPinned(gameId);
            parts.push(`服装 ${report.exported} 件`);
            if (report.failed > 0) parts.push(`${report.failed} 件失败`);
          }
        } else {
          if (characters) {
            const report = await api.characterClearPresets();
            parts.push(`人物预设 ${report.removed} 个`);
            if (report.failed > 0) parts.push(`${report.failed} 个失败`);
          }
          if (clothing) {
            const report = await api.clothingCleanupSynced(gameId);
            parts.push(`服装 ${report.removed} 件`);
            if (report.failed > 0) parts.push(`${report.failed} 件失败`);
          }
        }
        return { ok: true, detail: parts.join("，") || "没有需要处理的资源" };
      }

      // 后台任务：索引 → AI 打标签 → 人物检测，按勾选项依次执行。
      const plan = task.background ?? { characters: false, clothing: false, tag: false, detect: false };
      const rebuild = Boolean(task.rebuild);
      if (plan.characters || plan.clothing) {
        setActiveStage("index");
        await api.jointIndexStart(gameId, rebuild, plan.characters, plan.clothing);
        const outcome = await waitForTask("joint");
        if (!outcome.ok || outcome.cancelled) return outcome;
      }
      if (plan.tag) {
        if (!llmReadyRef.current) {
          pushToast("未配置大模型，已跳过 AI 打标签", "error");
        } else {
          setActiveStage("tag");
          await api.aiTagStart(gameId, "both", !rebuild, rebuild, null, 100_000);
          const outcome = await waitForTask("aiTag");
          if (!outcome.ok || outcome.cancelled) return outcome;
        }
      }
      if (plan.detect) {
        setActiveStage("detect");
        // 与资源库「未检测」筛选保持一致：不过滤包类型，只跳过已有检测记录的包。
        // 旧版使用 appearance 范围，会把插件 / 资产 / 变形等未检测包全部排除在任务之外。
        const preview = await api.personDetectStart(gameId, "all", null, 100_000, rebuild);
        if (preview.total > 0) {
          const outcome = await waitForTask("aiTag");
          if (!outcome.ok || outcome.cancelled) return outcome;
        }
      }
      return { ok: true, detail: "已完成" };
    },
    [pushToast, waitForTask],
  );

  /** 顺序消费队列；同一时间只会有一个任务处于 running。 */
  const runQueue = useCallback(async () => {
    if (runnerActiveRef.current) return;
    runnerActiveRef.current = true;
    try {
      for (;;) {
        const task = tasksRef.current.find((item) => item.status === "queued");
        if (!task) break;
        task.status = "running";
        task.detail = "执行中…";
        publishTasks();
        let outcome: TaskOutcome;
        try {
          outcome = await executeTask(task);
        } catch (error) {
          outcome = { ok: false, detail: String(error) };
        }
        task.status = outcome.ok ? "done" : outcome.cancelled ? "cancelled" : "failed";
        if (outcome.detail) task.detail = outcome.detail;
        task.finishedAt = Date.now();
        setActiveStage(null);
        publishTasks();
      }
    } finally {
      runnerActiveRef.current = false;
      // 只保留最近 20 条历史，避免队列列表无限增长。
      if (tasksRef.current.length > 20) {
        tasksRef.current = tasksRef.current.filter((item) => item.status !== "done").slice(0, 20);
        publishTasks();
      }
    }
  }, [executeTask, publishTasks]);

  /** 入队：同类型任务已在排队或执行时不重复入队。 */
  const enqueueTask = useCallback(
    (task: Omit<QueueTask, "id" | "status" | "createdAt" | "detail">) => {
      if (!gameIdRef.current) {
        pushToast("请先添加游戏本体", "error");
        return;
      }
      const duplicate = tasksRef.current.some(
        (item) => item.kind === task.kind && (item.status === "queued" || item.status === "running"),
      );
      if (duplicate) {
        pushToast(
          `「${TASK_LABELS[task.kind]}」已在${tasksRef.current.some((item) => item.kind === task.kind && item.status === "running") ? "执行" : "排队"}中，请勿重复添加`,
          "error",
        );
        return;
      }
      taskSeqRef.current += 1;
      tasksRef.current = [
        ...tasksRef.current,
        {
          ...task,
          id: taskSeqRef.current,
          status: "queued",
          detail: "等待执行",
          createdAt: Date.now(),
        },
      ];
      publishTasks();
      void runQueue();
    },
    [pushToast, publishTasks, runQueue],
  );

  /** 后台任务弹窗提交：整条任务链作为一次排队。 */
  const handleTasksStart = useCallback(
    (plan: BackgroundTaskPlan, rebuild: boolean) => {
      enqueueTask({
        kind: "background",
        label: TASK_LABELS.background,
        background: {
          characters: plan.characters,
          clothing: plan.clothing,
          tag: plan.tag,
          detect: plan.detect,
        },
        rebuild,
      });
    },
    [enqueueTask],
  );

  /** 资源同步弹窗提交：同步 / 清理也进入同一队列，避免与索引、扫描并发。 */
  const handleSyncQueue = useCallback(
    (action: "sync" | "cleanup", characters: boolean, clothing: boolean) => {
      enqueueTask({
        kind: "sync",
        label: action === "sync" ? "资源同步" : "资源清理",
        sync: { action, characters, clothing },
      });
    },
    [enqueueTask],
  );

  /** 取消正在执行的任务；排队中的任务直接移出队列。 */
  const handleCancelTask = useCallback(
    async (task: QueueTask) => {
      try {
        if (task.kind === "scan") {
          await api.cancelScan();
          pushToast("正在取消扫描…");
        } else if (task.kind === "background") {
          if (activeStage === "index") {
            await api.jointIndexCancel();
            pushToast("正在取消索引…");
          } else if (activeStage === "tag" || activeStage === "detect") {
            await api.aiTagCancel();
            pushToast("正在取消任务…");
          } else {
            pushToast("任务尚未开始执行，请稍后再试", "info");
          }
        } else {
          pushToast("资源同步无法中途取消", "info");
        }
      } catch (cause) {
        pushToast(String(cause), "error");
      }
    },
    [activeStage, pushToast],
  );

  const handleRemoveTask = useCallback(
    (task: QueueTask) => {
      tasksRef.current = tasksRef.current.filter((item) => item.id !== task.id);
      publishTasks();
    },
    [publishTasks],
  );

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
        settleTask("scan", { ok: true, detail: parts.join("，") });
      }),
      onScanError((message) => {
        pushToast(message, "error");
        setScanning(false);
        setProgress(null);
        settleTask("scan", { ok: false, detail: message });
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
  }, [pushToast, refresh, settleTask]);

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
          ? [
              `${report.tagged} 个包已检测`,
              ...(report.skipped > 0 ? [`${report.skipped} 个跳过（无预览图）`] : []),
            ]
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
        // 打标签 / 人物检测结束后推进全局任务队列。
        settleTask("aiTag", {
          ok: true,
          cancelled: report.cancelled,
          detail: parts.join("，"),
        });
      }),
    ]).then((list) => {
      if (disposed) list.forEach((unlisten) => unlisten());
      else unlisteners = list;
    });
    return () => {
      disposed = true;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [pushToast, settleTask]);

  // 人物 + 服装联合索引任务：全局进度 / 完成。
  useEffect(() => {
    let disposed = false;
    let unlisteners: Array<() => void> = [];
    Promise.all([
      onJointIndexProgress((payload) => {
        if (!disposed) setJointProgress(payload.running ? payload : null);
      }),
      onJointIndexComplete((report) => {
        if (disposed) return;
        setJointProgress(null);
        const parts = [
          `${report.characters} 个人物`,
          `${report.clothing} 件服装`,
          `解析 ${report.processed} 个包`,
        ];
        if (report.failed > 0) parts.push(`${report.failed} 个环节失败`);
        pushToast(
          report.cancelled
            ? `索引已取消（${parts.join("，")}）`
            : `索引完成：${parts.join("，")}`,
          report.failed > 0 ? "error" : "success",
        );
        setCharacterVersion((value) => value + 1);
        setClothingVersion((value) => value + 1);
        settleTask("joint", {
          ok: true,
          cancelled: report.cancelled,
          detail: parts.join("，"),
        });
      }),
    ]).then((list) => {
      if (disposed) list.forEach((unlisten) => unlisten());
      else unlisteners = list;
    });
    return () => {
      disposed = true;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [pushToast, settleTask]);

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

  // 服装索引任务：全局进度 / 完成，切页也能看到并取消。
  useEffect(() => {
    let disposed = false;
    let unlisteners: Array<() => void> = [];
    Promise.all([
      onClothingIndexProgress((payload) => {
        if (!disposed) setClothingProgress(payload.running ? payload : null);
      }),
      onClothingIndexComplete((report) => {
        if (disposed) return;
        setClothingProgress(null);
        const parts = [`${report.items} 件服装`, `解析 ${report.processed} 个包`];
        if (report.failed > 0) parts.push(`${report.failed} 个包失败`);
        pushToast(
          report.cancelled
            ? `服装索引已取消（${parts.join("，")}）`
            : `服装索引完成：${parts.join("，")}`,
          report.failed > 0 ? "error" : "success",
        );
        setClothingVersion((value) => value + 1);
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

  const handleScan = useCallback(() => {
    if (!boot?.currentGameId) {
      pushToast("请先添加游戏本体", "error");
      return;
    }
    // 扫描进入全局队列：已有任务在执行时排队，避免并发改写索引。
    enqueueTask({ kind: "scan", label: TASK_LABELS.scan });
  }, [boot?.currentGameId, pushToast, enqueueTask]);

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

  const handleCancelClothing = useCallback(async () => {
    try {
      await api.clothingIndexCancel();
      pushToast("正在取消服装索引…");
    } catch (cause) {
      pushToast(String(cause), "error");
    }
  }, [pushToast]);

  const handleCancelJoint = useCallback(async () => {
    try {
      await api.jointIndexCancel();
      pushToast("正在取消索引…");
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

  /** 顶栏「同步链接」：按「按需启动」页已勾选并保存的分组同步链接与收藏。 */
  const handleSyncLinks = useCallback(async () => {
    const gameId = boot?.currentGameId;
    if (!gameId) {
      pushToast("请先添加游戏本体", "error");
      return;
    }
    if (syncingLinks) return;
    setSyncingLinks(true);
    try {
      const status = await api.odStatus(gameId);
      if (status.gameRunning) {
        pushToast("VaM 正在运行，请先退出后再同步链接", "error");
        return;
      }
      if (status.blockedReason) {
        pushToast(status.blockedReason, "error");
        return;
      }
      const groupIds = status.checkedGroupIds;
      const report = await api.odSyncGroups(gameId, groupIds);
      if (groupIds.length === 0) {
        pushToast(
          `未勾选分组，已清理全部按需启动链接（移除 ${report.applied.removed} 个链接、${report.applied.favoritesRemoved} 个收藏）`,
          "success",
        );
      } else {
        const parts = [`新建 ${report.applied.created} 个链接`];
        if (report.applied.symlinks) parts.push(`符号链接 ${report.applied.symlinks}`);
        if (report.applied.hardlinks) parts.push(`硬链接 ${report.applied.hardlinks}`);
        if (report.applied.kept) parts.push(`保持 ${report.applied.kept}`);
        if (report.applied.removed) parts.push(`清理 ${report.applied.removed}`);
        if (report.applied.favoritesAdded)
          parts.push(`收藏 +${report.applied.favoritesAdded}`);
        if (report.applied.favoritesRemoved)
          parts.push(`收藏 -${report.applied.favoritesRemoved}`);
        pushToast(`同步链接完成：${parts.join("，")}`, "success");
      }
      if (report.missing.length > 0) {
        pushToast(`${report.missing.length} 个关联依赖本地缺失，未生成对应链接`, "error");
      }
      // 让「按需启动」页重新拉取状态，反映新的链接与收藏。
      setOdVersion((value) => value + 1);
    } catch (cause) {
      pushToast(String(cause), "error");
    } finally {
      setSyncingLinks(false);
    }
  }, [boot?.currentGameId, syncingLinks, pushToast]);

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
          onScan={handleScan}
          onLaunch={handleLaunch}
          onOpenTrash={() => setPage("trash")}
          onOpenTasks={() => setTasksOpen(true)}
          onOpenSync={() => setSyncOpen(true)}
          onSyncLinks={() => void handleSyncLinks()}
          syncingLinks={syncingLinks}
          onToast={pushToast}
        />
        <main className="content">
          {page === "home" && (
            <HomeView
              boot={boot}
              odVersion={odVersion}
              onNavigate={setPage}
              onRefreshBootstrap={() => void refresh()}
              onToast={pushToast}
            />
          )}
          {page === "groups" && (
            <GroupsView
              boot={boot}
              onToast={pushToast}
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
          {page === "clothing" &&
            (boot.currentGameId ? (
              <ClothingView
                key={boot.currentGameId}
                boot={boot}
                version={clothingVersion}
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
              key={`od-${odVersion}`}
              boot={boot}
              gameRunning={gameRunning}
              onToast={pushToast}
              onNavigateLibrary={() => setPage("library")}
            />
          )}
          {page === "tasks" && (
            <TasksView
              tasks={taskList}
              activeStage={activeStage}
              onCancel={(task) => void handleCancelTask(task)}
              onRemove={handleRemoveTask}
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
      characterProgress !== null ||
      clothingProgress !== null ||
      jointProgress !== null ? (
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
                    transform: `scaleX(${
                      progress && progress.total > 0
                        ? Math.min(1, progress.scanned / progress.total)
                        : 0.12
                    })`,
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
                    transform: `scaleX(${
                      hubProgress.totalFiles > 0
                        ? Math.min(
                            1,
                            (hubProgress.doneFiles + hubProgress.failedFiles) /
                              hubProgress.totalFiles,
                          )
                        : 0.08
                    })`,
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
                    transform: `scaleX(${
                      aiProgress.total > 0
                        ? Math.min(1, aiProgress.done / aiProgress.total)
                        : 0.08
                    })`,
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
                    transform: `scaleX(${
                      characterProgress.total > 0
                        ? Math.min(1, characterProgress.processed / characterProgress.total)
                        : 0.08
                    })`,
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

          {clothingProgress !== null && (
            <div className="scan-dock clothing-index-dock">
              <div className="scan-dock-head">
                <span className="pulse-dot live" />
                <strong>正在重建服装索引</strong>
                <span className="scan-count">
                  {`${Math.min(clothingProgress.processed, clothingProgress.total)} / ${clothingProgress.total} 个包 · 已发现 ${clothingProgress.items} 件服装`}
                </span>
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => void handleCancelClothing()}
                  title="取消索引"
                >
                  <Icon name="close" size={15} />
                </button>
              </div>
              <div className="scan-bar">
                <span
                  style={{
                    transform: `scaleX(${
                      clothingProgress.total > 0
                        ? Math.min(1, clothingProgress.processed / clothingProgress.total)
                        : 0.08
                    })`,
                  }}
                />
              </div>
              {clothingProgress.current && (
                <div className="scan-current mono" title={clothingProgress.current}>
                  {clothingProgress.current}
                </div>
              )}
            </div>
          )}

          {jointProgress !== null && (
            <div className="scan-dock joint-index-dock">
              <div className="scan-dock-head">
                <span className="pulse-dot live" />
                <strong>正在建立人物 / 服装索引</strong>
                <span className="scan-count">
                  {`${Math.min(jointProgress.processed, jointProgress.total)} / ${jointProgress.total} 个包 · 人物 ${jointProgress.characters} · 服装 ${jointProgress.clothing}`}
                </span>
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => void handleCancelJoint()}
                  title="取消索引"
                >
                  <Icon name="close" size={15} />
                </button>
              </div>
              <div className="scan-bar">
                <span
                  style={{
                    transform: `scaleX(${
                      jointProgress.total > 0
                        ? Math.min(1, jointProgress.processed / jointProgress.total)
                        : 0.08
                    })`,
                  }}
                />
              </div>
              {jointProgress.current && (
                <div className="scan-current mono" title={jointProgress.current}>
                  {jointProgress.current}
                </div>
              )}
            </div>
          )}
        </div>
      ) : null}

      {tasksOpen && (
        <BackgroundTasksDialog
          boot={boot}
          onClose={() => setTasksOpen(false)}
          onStart={(plan, rebuild) => void handleTasksStart(plan, rebuild)}
        />
      )}

      {syncOpen && (
        <ResourceSyncDialog
          onClose={() => setSyncOpen(false)}
          onQueue={(action, characters, clothing) => {
            handleSyncQueue(action, characters, clothing);
            setSyncOpen(false);
          }}
        />
      )}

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
