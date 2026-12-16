import { Icon } from "../components/Icon";
import type { QueueTask, TaskStatus } from "../types";

interface TasksViewProps {
  tasks: QueueTask[];
  activeStage: string | null;
  onCancel: (task: QueueTask) => void;
  onRemove: (task: QueueTask) => void;
}

const STATUS_META: Record<TaskStatus, { label: string; tone: string }> = {
  queued: { label: "排队中", tone: "queued" },
  running: { label: "执行中", tone: "running" },
  done: { label: "已完成", tone: "done" },
  failed: { label: "失败", tone: "failed" },
  cancelled: { label: "已取消", tone: "cancelled" },
};

const STAGE_LABELS: Record<string, string> = {
  index: "建立人物 / 服装索引",
  tag: "AI 打标签",
  detect: "人物检测",
};

function formatTime(timestamp: number): string {
  return new Date(timestamp).toLocaleTimeString("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

/** 任务列表：展示执行中、排队中与最近完成的任务，同一时间只执行一个。 */
export function TasksView({ tasks, activeStage, onCancel, onRemove }: TasksViewProps) {
  const running = tasks.filter((task) => task.status === "running");
  const queued = tasks.filter((task) => task.status === "queued");
  const history = tasks
    .filter((task) => task.status !== "running" && task.status !== "queued")
    .slice()
    .reverse();
  const failedCount = history.filter((task) => task.status === "failed").length;

  function renderRow(task: QueueTask, index: number) {
    const meta = STATUS_META[task.status];
    const stageText =
      task.status === "running" && task.kind === "background" && activeStage
        ? STAGE_LABELS[activeStage] ?? activeStage
        : null;
    return (
      <div className={`task-row ${meta.tone}`} key={task.id}>
        <span className={`task-badge ${meta.tone}`}>
          {task.status === "running" && <span className="pulse-dot live" />}
          {meta.label}
        </span>
        <div className="task-name">
          <strong>
            {task.status === "queued" && <em className="task-order">#{index + 1}</em>}
            {task.label}
          </strong>
          {stageText && <span className="task-stage">{stageText}</span>}
        </div>
        <span className="task-detail" title={task.detail}>
          {task.detail}
        </span>
        <span className="task-time mono">
          {formatTime(task.finishedAt ?? task.createdAt)}
        </span>
        <span className="task-actions">
          {task.status === "running" ? (
            <button
              type="button"
              className="btn subtle sm"
              onClick={() => onCancel(task)}
              disabled={task.kind === "sync"}
              title={task.kind === "sync" ? "资源同步无法中途取消" : "取消当前任务"}
            >
              <Icon name="close" size={13} />
              取消
            </button>
          ) : task.status === "queued" ? (
            <button
              type="button"
              className="btn subtle sm"
              onClick={() => onRemove(task)}
              title="从队列中移除"
            >
              移除
            </button>
          ) : null}
        </span>
      </div>
    );
  }

  return (
    <div className="tasks-view">
      <div className="page-head">
        <div>
          <h1>任务列表</h1>
          <p>
            更新数据库、后台任务与资源同步共用同一队列，同一时间只执行一个任务；重复提交同一类任务不会重复排队。
          </p>
        </div>
        <div className="page-actions">
          <span className={`task-queue-state ${running.length ? "busy" : ""}`}>
            <span className={`pulse-dot ${running.length ? "live" : ""}`} />
            {running.length ? "有任务执行中" : "队列空闲"}
          </span>
        </div>
      </div>

      <div className="task-summary">
        <div className="task-metric">
          <span className="task-metric-label">执行中</span>
          <strong>{running.length}</strong>
        </div>
        <div className="task-metric">
          <span className="task-metric-label">排队中</span>
          <strong>{queued.length}</strong>
        </div>
        <div className="task-metric">
          <span className="task-metric-label">已完成</span>
          <strong>{history.filter((task) => task.status === "done").length}</strong>
        </div>
        <div className={`task-metric ${failedCount ? "bad" : ""}`}>
          <span className="task-metric-label">失败</span>
          <strong>{failedCount}</strong>
        </div>
      </div>

      <section className="panel task-panel">
        <div className="panel-head">
          <h3>当前队列</h3>
          <span className="muted small">同一时间只执行一个任务</span>
        </div>
        {running.length === 0 && queued.length === 0 ? (
          <div className="task-empty">
            <Icon name="bolt" size={22} />
            <p>队列空闲。点击顶部「更新数据库」「后台任务」或「资源同步」即可加入任务。</p>
          </div>
        ) : (
          <div className="task-table">
            <div className="task-thead">
              <span>状态</span>
              <span>任务</span>
              <span>进度 / 结果</span>
              <span>时间</span>
              <span>操作</span>
            </div>
            {running.map((task) => renderRow(task, 0))}
            {queued.map((task, index) => renderRow(task, index))}
          </div>
        )}
      </section>

      <section className="panel task-panel">
        <div className="panel-head">
          <h3>最近完成</h3>
          <span className="muted small">最多保留 20 条</span>
        </div>
        {history.length === 0 ? (
          <div className="task-empty">
            <Icon name="check" size={22} />
            <p>还没有完成的任务记录。</p>
          </div>
        ) : (
          <div className="task-table">
            {history.map((task, index) => renderRow(task, index))}
          </div>
        )}
      </section>
    </div>
  );
}
