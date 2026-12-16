// 界面诊断日志：把页面收到的输入事件、IPC 调用、长任务与心跳批量写入
// <data_dir>/logs/ui-diag.log，供系统级点击看门狗（src-tauri/src/diag.rs）比对，
// 客观区分“系统点击没送达页面”与“页面脚本卡住”。

import { invoke } from "@tauri-apps/api/core";

const MAX_PENDING_LINES = 1500;
const FLUSH_INTERVAL_MS = 500;

const SKIP_COMMANDS = new Set(["diag_log"]);
const QUIET_COMMAND_PREFIXES = ["ensure_"];

const INPUT_EVENTS = [
  "pointerdown",
  "pointerup",
  "mousedown",
  "mouseup",
  "click",
  "dblclick",
  "contextmenu",
  "keydown",
  "dragstart",
  "dragend",
  "touchstart",
  "touchend",
] as const;

let started = false;
let lastInputMs = 0;
let inputEvents = 0;
let pendingLines: string[] = [];
let flushInFlight = false;
let flushFailures = 0;
let lastWheelLogAt = 0;

function pad(value: number, size = 2): string {
  return String(value).padStart(size, "0");
}

function stamp(date: Date): string {
  return (
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ` +
    `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}.${pad(date.getMilliseconds(), 3)}`
  );
}

function push(line: string) {
  pendingLines.push(`${stamp(new Date())} ${line}`);
  if (pendingLines.length > MAX_PENDING_LINES) {
    pendingLines.splice(0, pendingLines.length - 1000);
  }
}

function describeTarget(target: EventTarget | null): string {
  if (target === window) return "window";
  if (target === document) return "document";
  if (!(target instanceof Element)) return "?";
  const el = target as HTMLElement;
  const tag = el.tagName.toLowerCase();
  const classes =
    typeof el.className === "string" && el.className.trim()
      ? "." + el.className.trim().split(/\s+/).slice(0, 2).join(".")
      : "";
  const text = (el.textContent ?? "").replace(/\s+/g, " ").trim().slice(0, 16);
  return `${tag}${classes}${text ? ` "${text}"` : ""}`.slice(0, 90);
}

function handleInputEvent(event: Event) {
  const now = Date.now();
  lastInputMs = now;
  inputEvents += 1;
  let detail = "";
  if (event instanceof MouseEvent) {
    detail += ` x=${Math.round(event.clientX)} y=${Math.round(event.clientY)}`;
  }
  if (event instanceof KeyboardEvent) {
    detail += ` code=${event.code}`;
  }
  if (!event.isTrusted) detail += " untrusted";
  push(`[UI] ${event.type}${detail} target=${describeTarget(event.target)}`);
}

function handleWheel(event: WheelEvent) {
  const now = Date.now();
  lastInputMs = now;
  inputEvents += 1;
  if (now - lastWheelLogAt > 300) {
    lastWheelLogAt = now;
    push(
      `[UI] wheel x=${Math.round(event.clientX)} y=${Math.round(event.clientY)} target=${describeTarget(event.target)}`,
    );
  }
}

function installWindowProbes() {
  window.addEventListener("focus", () => push("[WIN] window focus"));
  window.addEventListener("blur", () =>
    push(`[WIN] window blur active=${describeTarget(document.activeElement)}`),
  );
  document.addEventListener("visibilitychange", () =>
    push(`[WIN] visibility=${document.visibilityState} hidden=${document.hidden}`),
  );
  window.addEventListener("error", (event) =>
    push(`[ERR] ${event.message} @${event.filename}:${event.lineno}`),
  );
  window.addEventListener("unhandledrejection", (event) =>
    push(`[ERR] unhandledrejection ${String(event.reason).slice(0, 160)}`),
  );
}

function installLongTaskProbe() {
  try {
    const observer = new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) {
        if (entry.duration >= 120) {
          push(`[LONG] main-thread task ${Math.round(entry.duration)}ms`);
        }
      }
    });
    observer.observe({ entryTypes: ["longtask"] });
  } catch {
    // 运行环境不支持 longtask 时忽略。
  }
}

function installFetchProbe() {
  const originalFetch = window.fetch.bind(window);
  window.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url =
      input instanceof URL ? input.href : typeof input === "string" ? input : input.url;
    const marker = "ipc.localhost";
    const at = url.indexOf(marker);
    if (at < 0) return originalFetch(input, init);
    const command = decodeURIComponent(
      url.slice(at + marker.length).replace(/^\/+/, "").split("?")[0] || "ipc",
    );
    const startedAt = performance.now();
    try {
      const response = await originalFetch(input, init);
      const cost = Math.round(performance.now() - startedAt);
      const slow = cost >= 300;
      const quiet = QUIET_COMMAND_PREFIXES.some((prefix) => command.startsWith(prefix));
      if (!SKIP_COMMANDS.has(command) && (slow || !response.ok || !quiet)) {
        push(`[IPC] ${command} status=${response.status} ${cost}ms${slow ? " SLOW" : ""}`);
      }
      return response;
    } catch (error) {
      const cost = Math.round(performance.now() - startedAt);
      push(`[IPC] ${command} FAILED ${cost}ms ${String(error).slice(0, 140)}`);
      throw error;
    }
  };
}

async function flush() {
  if (flushInFlight || flushFailures >= 3) return;
  flushInFlight = true;
  const lines = pendingLines;
  pendingLines = [];
  try {
    await invoke("diag_log", {
      lines,
      heartbeatMs: Date.now(),
      lastInputMs,
      inputEvents,
    });
    flushFailures = 0;
  } catch {
    flushFailures += 1;
    if (flushFailures < 3 && pendingLines.length < MAX_PENDING_LINES) {
      pendingLines = lines.concat(pendingLines).slice(-MAX_PENDING_LINES);
    }
  } finally {
    flushInFlight = false;
  }
}

export function startDiagnostics() {
  if (started) return;
  started = true;
  push(
    `[SESSION] page start href=${location.href} size=${window.innerWidth}x${window.innerHeight} ` +
      `dpr=${window.devicePixelRatio} focus=${document.hasFocus()} visibility=${document.visibilityState}`,
  );
  for (const type of INPUT_EVENTS) {
    window.addEventListener(type, handleInputEvent, { capture: true, passive: true });
  }
  window.addEventListener("wheel", handleWheel, { capture: true, passive: true });
  installWindowProbes();
  installLongTaskProbe();
  installFetchProbe();

  let expectedTick = performance.now() + FLUSH_INTERVAL_MS;
  window.setInterval(() => {
    const now = performance.now();
    const late = now - expectedTick;
    if (late > 600) {
      push(`[LAG] ${FLUSH_INTERVAL_MS}ms timer fired ${Math.round(late)}ms late`);
      expectedTick = now + FLUSH_INTERVAL_MS;
    } else {
      expectedTick += FLUSH_INTERVAL_MS;
    }
    void flush();
  }, FLUSH_INTERVAL_MS);
  window.addEventListener("pagehide", () => {
    void flush();
  });
  void flush();
}
