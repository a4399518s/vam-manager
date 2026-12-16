import { useEffect, useRef, useState } from "react";

import { api, pickDirectory, pickExe, pickFile } from "../api";
import { Icon } from "../components/Icon";
import { Modal } from "../components/Modal";
import { clearThumbnailCache } from "../thumbnails";
import type { Bootstrap, PersonDetectStatus } from "../types";

type Confirm =
  | { kind: "clear" }
  | { kind: "game"; id: string; name: string }
  | { kind: "library"; id: string; path: string }
  | { kind: "data"; path: string }
  | null;

interface SettingsViewProps {
  boot: Bootstrap;
  onRefreshBootstrap: () => void;
  onSettingChange: (key: string, value: string) => Promise<void>;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

/** 拼接 Windows 风格路径，避免缓存目录末尾已有反斜杠时出现重复分隔符。 */
function joinWin(...parts: string[]) {
  return parts
    .map((part, index) =>
      index === 0 ? part.replace(/[\\/]+$/, "") : part.replace(/^[\\/]+/, ""),
    )
    .join("\\");
}

/** 旧版本模型默认放在数据目录 models 下，自动改为虚拟环境内的新默认路径。 */
function normalizeModelPath(raw: string, fallback: string, legacy: string) {
  return !raw || raw.toLowerCase() === legacy.toLowerCase() ? fallback : raw;
}

export function SettingsView({
  boot,
  onRefreshBootstrap,
  onSettingChange,
  onToast,
}: SettingsViewProps) {
  const [confirm, setConfirm] = useState<Confirm>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [proxyEnabled, setProxyEnabled] = useState(boot.settings.proxy_enabled !== "0");
  const [proxyHost, setProxyHost] = useState(boot.settings.proxy_host || "127.0.0.1");
  const [proxyPort, setProxyPort] = useState(boot.settings.proxy_port || "10088");
  const [proxyTestResult, setProxyTestResult] = useState<string | null>(null);
  const [llmBaseUrl, setLlmBaseUrl] = useState(boot.settings.llm_base_url || "https://api.openai.com/v1");
  const [llmApiKey, setLlmApiKey] = useState(boot.settings.llm_api_key || "");
  const [llmModel, setLlmModel] = useState(boot.settings.llm_model || "gpt-4o-mini");
  const [llmVision, setLlmVision] = useState(boot.settings.llm_vision === "1");
  const [llmVisionModel, setLlmVisionModel] = useState(boot.settings.llm_vision_model || "");
  const [llmSystemPrompt, setLlmSystemPrompt] = useState(boot.settings.llm_system_prompt || "");
  const [llmTestResult, setLlmTestResult] = useState<{ ok: boolean; message: string } | null>(null);
  const [personPython, setPersonPython] = useState(boot.settings.person_detect_python || "python");
  const [personVenvDir, setPersonVenvDir] = useState(boot.settings.person_detect_venv_dir || "");
  const defaultVenvDir = personVenvDir.trim() || joinWin(boot.cacheDir, "python-env");
  const defaultYoloPath = joinWin(defaultVenvDir, "models", "yolov8x_person_face.pt");
  const defaultMivoloPath = joinWin(defaultVenvDir, "models", "mivolo_v2");
  const [personYolo, setPersonYolo] = useState(
    normalizeModelPath(
      boot.settings.person_detect_yolo || "",
      defaultYoloPath,
      joinWin(boot.dataDir, "models", "yolov8x_person_face.pt"),
    ),
  );
  const [personMivolo, setPersonMivolo] = useState(
    normalizeModelPath(
      boot.settings.person_detect_mivolo || "",
      defaultMivoloPath,
      joinWin(boot.dataDir, "models", "mivolo_v2"),
    ),
  );
  const previousModelDefaults = useRef({ yolo: defaultYoloPath, mivolo: defaultMivoloPath });
  const [personDevice, setPersonDevice] = useState(boot.settings.person_detect_device || "auto");
  const [personConfidence, setPersonConfidence] = useState(boot.settings.person_detect_confidence || "0.35");
  const [personStatus, setPersonStatus] = useState<PersonDetectStatus | null>(null);
  const [personEnvMode, setPersonEnvMode] = useState(boot.settings.person_detect_env_mode || "python");
  const [personUv, setPersonUv] = useState(boot.settings.person_detect_uv || "uv");
  const [personPipIndex, setPersonPipIndex] = useState(boot.settings.person_detect_pip_index || "https://pypi.tuna.tsinghua.edu.cn/simple");
  const [personTorchIndex, setPersonTorchIndex] = useState(boot.settings.person_detect_torch_index || "");
  const [personModelEndpoint, setPersonModelEndpoint] = useState(boot.settings.person_detect_model_endpoint || "https://hf-mirror.com");
  const [personSetupResult, setPersonSetupResult] = useState<string | null>(null);
  const [dataPath, setDataPath] = useState(boot.dataDir);

  useEffect(() => {
    setDataPath(boot.dataDir);
  }, [boot.dataDir]);

  const privacyBlur = boot.settings.privacy_blur === "1";

  const currentGame =
    boot.games.find((game) => game.id === boot.currentGameId) ?? boot.games[0];
  const currentLaunchMode = currentGame?.launchMode === "vr" ? "vr" : "desktop";

  async function saveProxy() {
    await run(
      "save-proxy",
      async () => {
        await onSettingChange("proxy_enabled", proxyEnabled ? "1" : "0");
        await onSettingChange("proxy_host", proxyHost.trim());
        await onSettingChange("proxy_port", proxyPort.trim());
      },
      "代理设置已保存",
    );
  }

  useEffect(() => {
    if (!boot.settings.llm_system_prompt) {
      api.llmDefaultSystemPrompt().then(setLlmSystemPrompt).catch(() => {});
    }
  }, [boot.settings.llm_system_prompt]);

  // 虚拟环境位置变化时，只让「仍是默认值」的模型路径跟着走，用户自定义路径保持不变。
  useEffect(() => {
    const previous = previousModelDefaults.current;
    setPersonYolo((current) => (current === previous.yolo ? defaultYoloPath : current));
    setPersonMivolo((current) => (current === previous.mivolo ? defaultMivoloPath : current));
    previousModelDefaults.current = { yolo: defaultYoloPath, mivolo: defaultMivoloPath };
  }, [defaultYoloPath, defaultMivoloPath]);

  async function testProxy() {
    setBusy("test-proxy");
    setProxyTestResult(null);
    try {
      const result = await api.hubTestProxy();
      setProxyTestResult(result.message);
      onToast(result.ok ? "代理可用" : `代理不可用：${result.message}`, result.ok ? "success" : "error");
    } catch (error) {
      setProxyTestResult(String(error));
      onToast(String(error), "error");
    } finally {
      setBusy(null);
    }
  }

  async function persistLlm() {
    await onSettingChange("llm_base_url", llmBaseUrl.trim());
    await onSettingChange("llm_api_key", llmApiKey.trim());
    await onSettingChange("llm_model", llmModel.trim());
    await onSettingChange("llm_vision", llmVision ? "1" : "0");
    await onSettingChange("llm_vision_model", llmVisionModel.trim());
    await onSettingChange("llm_system_prompt", llmSystemPrompt);
  }

  async function saveLlm() {
    await run("save-llm", persistLlm, "大模型配置已保存");
  }

  async function persistPersonDetect() {
    await onSettingChange("person_detect_python", personPython.trim());
    await onSettingChange("person_detect_env_mode", personEnvMode);
    await onSettingChange("person_detect_venv_dir", personVenvDir.trim());
    await onSettingChange("person_detect_uv", personUv.trim());
    await onSettingChange("person_detect_pip_index", personPipIndex.trim());
    await onSettingChange("person_detect_torch_index", personTorchIndex.trim());
    await onSettingChange("person_detect_model_endpoint", personModelEndpoint.trim());
    await onSettingChange("person_detect_yolo", personYolo.trim());
    await onSettingChange("person_detect_mivolo", personMivolo.trim());
    await onSettingChange("person_detect_device", personDevice);
    await onSettingChange("person_detect_confidence", personConfidence.trim());
  }

  async function savePersonDetect() {
    await run("save-person-detect", persistPersonDetect, "人物检测配置已保存");
  }

  async function testPersonDetect() {
    setBusy("test-person-detect");
    setPersonStatus(null);
    try {
      await persistPersonDetect();
      const result = await api.personDetectStatus();
      setPersonStatus(result);
      onToast(result.message, result.ready ? "success" : "error");
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setBusy(null);
    }
  }

  async function setupPersonDetect() {
    setBusy("setup-person-detect");
    setPersonSetupResult(null);
    try {
      await persistPersonDetect();
      const result = await api.personDetectSetup();
      setPersonStatus(result);
      setPersonSetupResult(result.message);
      // 后端已把解释器切换到独立虚拟环境；同步输入框与设置缓存，避免下次保存又写回系统 Python。
      if (result.python && result.python !== personPython) {
        setPersonPython(result.python);
        await onSettingChange("person_detect_python", result.python);
      }
      onToast(result.ready ? "Python 环境安装完成" : "安装已执行，请检查环境状态", result.ready ? "success" : "error");
    } catch (error) {
      setPersonSetupResult(String(error));
      onToast(String(error), "error");
    } finally {
      setBusy(null);
    }
  }

  async function downloadPersonModels() {
    setBusy("download-person-models");
    setPersonSetupResult(null);
    try {
      await persistPersonDetect();
      const result = await api.personDetectDownloadModels();
      setPersonSetupResult(result);
      onToast("模型下载完成", "success");
      const status = await api.personDetectStatus();
      setPersonStatus(status);
    } catch (error) {
      setPersonSetupResult(String(error));
      onToast(String(error), "error");
    } finally {
      setBusy(null);
    }
  }

  async function testLlm() {
    setBusy("test-llm");
    setLlmTestResult(null);
    try {
      await persistLlm();
      const result = await api.llmTest();
      setLlmTestResult(result);
      onToast(
        result.ok ? "大模型连接正常" : `连接失败：${result.message}`,
        result.ok ? "success" : "error",
      );
    } catch (error) {
      setLlmTestResult({ ok: false, message: String(error) });
      onToast(String(error), "error");
    } finally {
      setBusy(null);
    }
  }

  async function restoreSystemPrompt() {
    try {
      setLlmSystemPrompt(await api.llmDefaultSystemPrompt());
      onToast("已恢复默认系统提示词，点击「保存大模型配置」生效", "success");
    } catch (error) {
      onToast(String(error), "error");
    }
  }

  async function run(key: string, action: () => Promise<unknown>, success: string) {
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

  async function addGame() {
    const exePath = await pickExe();
    if (!exePath) return;
    await run("add-game", () => api.addGame(exePath), "游戏已添加并切换");
  }

  async function changeLaunchMode(mode: "desktop" | "vr") {
    if (!currentGame || currentLaunchMode === mode) return;
    await run(
      "launch-mode",
      () => api.updateGame(currentGame.id, currentGame.name, mode),
      mode === "vr" ? "启动方式已切换为 VR 模式" : "启动方式已切换为桌面模式",
    );
  }

  async function addLibrary() {
    if (!boot.currentGameId) return;
    const path = await pickDirectory();
    if (!path) return;
    await run(
      "add-library",
      () => api.addLibrary(boot.currentGameId!, path),
      "资源库已添加",
    );
  }

  async function openPath(path: string) {
    try {
      await api.openFolder(path);
    } catch (error) {
      onToast(String(error), "error");
    }
  }

  async function handleConfirm() {
    if (!confirm) return;
    if (confirm.kind === "clear") {
      await run("clear", () => api.clearPackages(), "数据库索引已清空，可重新扫描");
    } else if (confirm.kind === "game") {
      await run("game", () => api.deleteGame(confirm.id), "游戏已移除（文件未删除）");
    } else if (confirm.kind === "library") {
      await run("library", () => api.removeLibrary(confirm.id), "资源库已移除（文件未删除）");
    } else {
      // 保存后后端会自动重启应用，并从新数据目录加载。
      await run("data", () => api.saveDataRoot(confirm.path), "数据目录已保存，应用正在重启…");
      clearThumbnailCache();
    }
    setConfirm(null);
  }

  return (
    <div className="settings-view">
      <div className="page-head">
        <div>
          <h1>应用与数据</h1>
          <p>所有数据保存在本机，可随时迁移或清理。</p>
        </div>
      </div>

      <section className="settings-section">
        <div className="section-head">
          <h3>游戏本体</h3>
          {boot.games.length === 0 && (
            <button
              type="button"
              className="btn ghost sm"
              onClick={addGame}
              disabled={busy === "add-game"}
            >
              <Icon name="plus" size={14} />
              添加游戏
            </button>
          )}
        </div>
        <p className="section-note">
          只允许绑定一个游戏本体。如需更换，请先移除现有游戏本体再添加新的。
        </p>
        <div className="setting-list">
          {boot.games.map((game) => (
            <div key={game.id} className="setting-row">
              <div className="setting-main">
                <strong>
                  {game.name}
                  {game.id === boot.currentGameId && <span className="pill">当前</span>}
                </strong>
                <span className="mono">{game.exePath}</span>
              </div>
              <div className="setting-actions">
                {game.id !== boot.currentGameId && (
                  <button
                    type="button"
                    className="btn subtle sm"
                    onClick={() =>
                      run("switch", () => api.setCurrentGame(game.id), `已切换到 ${game.name}`)
                    }
                  >
                    切换
                  </button>
                )}
                <button
                  type="button"
                  className="btn danger ghost sm"
                  onClick={() => setConfirm({ kind: "game", id: game.id, name: game.name })}
                >
                  移除
                </button>
              </div>
            </div>
          ))}
          {boot.games.length === 0 && <p className="empty-hint">尚未添加游戏本体。</p>}
          {currentGame && (
            <div className="setting-row">
              <div className="setting-main">
                <strong>启动方式</strong>
                <span>决定顶部「启动 VaM」使用桌面模式还是 VR 模式的启动脚本。</span>
              </div>
              <div className="setting-actions">
                <div className="launch-mode" role="group" aria-label="启动方式">
                  <button
                    type="button"
                    className={currentLaunchMode === "desktop" ? "active" : ""}
                    onClick={() => void changeLaunchMode("desktop")}
                    disabled={busy === "launch-mode"}
                    title="使用根目录的 VaM (Desktop Mode).bat 启动"
                  >
                    桌面模式
                  </button>
                  <button
                    type="button"
                    className={currentLaunchMode === "vr" ? "active" : ""}
                    onClick={() => void changeLaunchMode("vr")}
                    disabled={busy === "launch-mode"}
                    title="使用根目录的 VaM (OpenVR).bat 启动"
                  >
                    VR 模式
                  </button>
                </div>
              </div>
            </div>
          )}
        </div>
      </section>

      <section className="settings-section">
        <div className="section-head">
          <h3>资源库位置</h3>
          {boot.libraries.length === 0 && (
            <button
              type="button"
              className="btn ghost sm"
              onClick={addLibrary}
              disabled={!boot.currentGameId || busy === "add-library"}
            >
              <Icon name="plus" size={14} />
              添加资源库目录
            </button>
          )}
        </div>
        <p className="section-note">
          每个游戏只能有一个资源库目录。如需更换位置，请先移除现有资源库再添加。
        </p>
        <div className="setting-list">
          {boot.libraries.map((library) => (
            <div key={library.id} className="setting-row">
              <div className="setting-main">
                <strong>
                  资源库
                  {!library.enabled && <span className="pill muted">已停用</span>}
                </strong>
                <span className="mono">{library.path}</span>
              </div>
              <div className="setting-actions">
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={library.enabled}
                    onChange={(event) =>
                      run(
                        `toggle-${library.id}`,
                        () => api.setLibraryEnabled(library.id, event.target.checked),
                        event.target.checked ? "资源库已启用" : "资源库已停用",
                      )
                    }
                  />
                  <span className="switch-track" />
                </label>
                <button
                  type="button"
                  className="btn subtle sm"
                  onClick={() => openPath(library.path)}
                >
                  <Icon name="folder-open" size={14} />
                  打开
                </button>
                <button
                  type="button"
                  className="btn danger ghost sm"
                  onClick={() =>
                    setConfirm({ kind: "library", id: library.id, path: library.path })
                  }
                >
                  移除
                </button>
              </div>
            </div>
          ))}
        </div>
      </section>

      <section className="settings-section">
        <div className="section-head">
          <h3>浏览与隐私</h3>
        </div>
        <div className="setting-list">
          <div className="setting-row">
            <div className="setting-main">
              <strong>缩略图隐私模糊</strong>
              <span>开启后所有预览图默认模糊，悬停可看清。</span>
            </div>
            <label className="switch">
              <input
                type="checkbox"
                checked={privacyBlur}
                onChange={(event) =>
                  onSettingChange("privacy_blur", event.target.checked ? "1" : "0").catch(
                    (error) => onToast(String(error), "error"),
                  )
                }
              />
              <span className="switch-track" />
            </label>
          </div>
        </div>
      </section>

      <section className="settings-section">
        <div className="section-head">
          <h3>网络代理</h3>
          <button
            type="button"
            className="btn ghost sm"
            onClick={testProxy}
            disabled={busy === "test-proxy" || !proxyEnabled}
          >
            {busy === "test-proxy" ? "测试中…" : "测试连接"}
          </button>
        </div>
        <p className="section-note">
          Hub 商店的搜索、详情与 .var 下载都通过此代理访问。默认使用本地代理
          <span className="mono"> 127.0.0.1:10088</span>（Clash / mihomo 混合端口）。
        </p>
        <div className="setting-list">
          <div className="setting-row">
            <div className="setting-main">
              <strong>启用代理</strong>
              <span>关闭后直连 Hub（需要本机可直接访问外网）。</span>
            </div>
            <label className="switch">
              <input
                type="checkbox"
                checked={proxyEnabled}
                onChange={(event) => setProxyEnabled(event.target.checked)}
              />
              <span className="switch-track" />
            </label>
          </div>
          <div className="setting-row proxy-row">
            <div className="field">
              <label>代理地址</label>
              <input
                value={proxyHost}
                placeholder="127.0.0.1"
                disabled={!proxyEnabled}
                onChange={(event) => setProxyHost(event.target.value)}
              />
            </div>
            <div className="field proxy-port">
              <label>端口</label>
              <input
                value={proxyPort}
                placeholder="10088"
                disabled={!proxyEnabled}
                onChange={(event) => setProxyPort(event.target.value.replace(/[^0-9]/g, ""))}
              />
            </div>
            <button type="button" className="btn primary sm" onClick={saveProxy} disabled={busy === "save-proxy" || !proxyEnabled}>
              {busy === "save-proxy" ? "保存中…" : "保存代理"}
            </button>
          </div>
        </div>
        {proxyTestResult && (
          <p className={`section-note mono small ${proxyTestResult.startsWith("Hub 连接正常") ? "text-ok" : "text-warn"}`}>
            {proxyTestResult}
          </p>
        )}
      </section>

      <section className="settings-section">
        <div className="section-head">
          <h3>大模型（AI 打标签）</h3>
          <button
            type="button"
            className="btn ghost sm"
            onClick={testLlm}
            disabled={busy === "test-llm"}
          >
            {busy === "test-llm" ? "测试中…" : "测试连接"}
          </button>
        </div>
        <p className="section-note">
          为场景 / 人物包自动生成「分类:值」标签（例如 人物:美女、身材:纤细、身材:丰润）。
          支持任意 <strong>OpenAI 兼容</strong>端点（OpenAI、DeepSeek、通义、Ollama、one-api 等），
          API Key 只保存在本机数据库；请求走上方设置的网络代理。
        </p>
        <div className="llm-grid">
          <div className="field wide">
            <label>接口地址（Base URL）</label>
            <input
              value={llmBaseUrl}
              onChange={(event) => setLlmBaseUrl(event.target.value)}
              placeholder="https://api.openai.com/v1"
              spellCheck={false}
              className="mono"
            />
          </div>
          <div className="field">
            <label>API Key（本地模型可留空）</label>
            <input
              type="password"
              value={llmApiKey}
              onChange={(event) => setLlmApiKey(event.target.value)}
              placeholder="sk-…（localhost / Ollama 可留空）"
              autoComplete="off"
              className="mono"
            />
          </div>
          <div className="field">
            <label>模型名称</label>
            <input
              value={llmModel}
              onChange={(event) => setLlmModel(event.target.value)}
              placeholder="gpt-4o-mini / deepseek-chat / qwen-plus"
              spellCheck={false}
              className="mono"
            />
          </div>
          <div className="llm-switch-row">
            <div className="setting-main">
              <strong>发送预览图（视觉输入）</strong>
              <span>开启后预览图会作为图片消息随请求发送，用于判断人物外貌、身材与场景氛围。请确认所填模型支持图片输入。</span>
            </div>
            <label className="switch">
              <input
                type="checkbox"
                checked={llmVision}
                onChange={(event) => setLlmVision(event.target.checked)}
              />
              <span className="switch-track" />
            </label>
          </div>
          <div className="field wide">
            <label>视觉模型名称（可选，留空即用上面的模型接收预览图）</label>
            <input
              value={llmVisionModel}
              disabled={!llmVision}
              onChange={(event) => setLlmVisionModel(event.target.value)}
              placeholder="留空即用主模型，如 gpt-4o / qwen-vl-max / llava"
              spellCheck={false}
              className="mono"
            />
            {llmVision && (
              <p className="ai-vision-hint">
                {llmVisionModel.trim()
                  ? `预览图将发送给「${llmVisionModel.trim()}」，纯文本请求仍使用主模型。`
                  : "留空即由上面的主模型直接接收预览图（该模型需支持图片输入）。"}
                请求不设置 max_tokens，推理型模型也能完整输出标签结果。
              </p>
            )}
          </div>
          <div className="field wide">
            <div className="llm-label-row">
              <label>系统提示词（AI 按此自由生成标签，不限词表、维度与数量）</label>
              <button type="button" className="btn ghost sm" onClick={() => void restoreSystemPrompt()}>
                恢复默认
              </button>
            </div>
            <textarea
              value={llmSystemPrompt}
              onChange={(event) => setLlmSystemPrompt(event.target.value)}
              rows={16}
              spellCheck={false}
              className="mono"
              placeholder="每行一条「标签：值」的输出规范…"
            />
            <p className="ai-vision-hint">
              留空会自动使用内置默认提示词。AI 生成的标签名与内容完全由提示词决定，不再受固定词表或数量上限约束。
            </p>
          </div>
        </div>
        <div className="llm-actions">
          <button type="button" className="btn primary" onClick={() => void saveLlm()} disabled={busy === "save-llm"}>
            {busy === "save-llm" ? "保存中…" : "保存大模型配置"}
          </button>
          <span className="hint">
            配置保存后，到「标签」页点「AI 批量打标签」即可使用；localhost / 局域网端点会自动直连，不走上方代理。
          </span>
        </div>
        {llmTestResult && (
          <p className={`section-note mono small ${llmTestResult.ok ? "text-ok" : "text-warn"}`}>
            {llmTestResult.ok ? "✓ " : "✗ "}
            {llmTestResult.ok ? `连接正常（${llmTestResult.message}）` : llmTestResult.message}
          </p>
        )}
      </section>

      <section className="settings-section">
        <div className="section-head">
          <h3>人物检测（YOLO + MiVOLO v2）</h3>
          <button
            type="button"
            className="btn ghost sm"
            onClick={() => void testPersonDetect()}
            disabled={busy === "test-person-detect"}
          >
            {busy === "test-person-detect" ? "检查中…" : "检查环境"}
          </button>
        </div>
        <p className="section-note">
          先用 YOLO 检测画面中的人体与人脸，再用 MiVOLO v2 判断每个人物的性别，把
          <strong> 人数、男、女</strong> 记录为独立的人物属性（不再写入标签），可在资源库按人物属性筛选；
          未检测到人物时记录为 0 人。人物检测与 AI 打标签相互独立，可在 AI 弹窗中点击「仅人物检测」运行。
          这是可选的本机推理组件。先选择 Python 或 uv 方式，再指定虚拟环境位置（默认在缓存目录），依赖与模型都会放在该环境内。
        </p>
        <div className="llm-grid">
          <div className="field">
            <label>Python 环境方式</label>
            <select value={personEnvMode} onChange={(event) => setPersonEnvMode(event.target.value)}>
              <option value="python">使用指定 Python</option>
              <option value="uv">uv 独立虚拟环境（推荐）</option>
            </select>
          </div>
          {personEnvMode === "uv" ? (
            <div className="field">
              <label>uv 命令或路径</label>
              <input value={personUv} onChange={(event) => setPersonUv(event.target.value)} placeholder="uv 或 C:\Path\to\uv.exe" className="mono" />
            </div>
          ) : (
            <div className="field">
              <label>Python 解释器</label>
              <div className="person-path-row">
                <input
                  value={personPython}
                  onChange={(event) => setPersonPython(event.target.value)}
                  placeholder="python 或 C:\Path\to\python.exe"
                  spellCheck={false}
                  className="mono"
                />
                <button
                  type="button"
                  className="btn ghost sm"
                  onClick={() => void pickFile("Python 解释器", ["exe"]).then((path) => path && setPersonPython(path))}
                >
                  选择
                </button>
              </div>
            </div>
          )}
          <div className="field wide">
            <label>虚拟环境位置</label>
            <div className="person-path-row">
              <input
                value={personVenvDir}
                onChange={(event) => setPersonVenvDir(event.target.value)}
                placeholder={`${joinWin(boot.cacheDir, "python-env")}（留空即默认）`}
                spellCheck={false}
                className="mono"
              />
              <button
                type="button"
                className="btn ghost sm"
                onClick={() => void pickDirectory().then((path) => path && setPersonVenvDir(path))}
              >
                选择
              </button>
              <button type="button" className="btn ghost sm" onClick={() => setPersonVenvDir("")}>
                恢复默认
              </button>
            </div>
            <span className="hint">默认位于缓存目录下的 python-env；依赖与模型都放在该环境内，迁移缓存时一并搬迁。</span>
          </div>
          <div className="field">
            <label>Python 包国内镜像</label>
            <input value={personPipIndex} onChange={(event) => setPersonPipIndex(event.target.value)} placeholder="https://pypi.tuna.tsinghua.edu.cn/simple" className="mono" />
          </div>
          <div className="field">
            <label>PyTorch 镜像（可选）</label>
            <input value={personTorchIndex} onChange={(event) => setPersonTorchIndex(event.target.value)} placeholder="留空使用上方 PyPI 镜像" className="mono" />
          </div>
          <div className="field wide">
            <label>模型下载镜像</label>
            <input value={personModelEndpoint} onChange={(event) => setPersonModelEndpoint(event.target.value)} placeholder="https://hf-mirror.com" className="mono" />
          </div>
          <div className="field wide">
            <label>YOLO 人体 + 人脸模型（默认在虚拟环境内）</label>
            <div className="person-path-row">
              <input
                value={personYolo}
                onChange={(event) => setPersonYolo(event.target.value)}
                placeholder={defaultYoloPath}
                spellCheck={false}
                className="mono"
              />
              <button
                type="button"
                className="btn ghost sm"
                onClick={() => void pickFile("YOLO 模型", ["pt"]).then((path) => path && setPersonYolo(path))}
              >
                选择
              </button>
            </div>
          </div>
          <div className="field wide">
            <label>MiVOLO v2 模型目录（默认在虚拟环境内）</label>
            <div className="person-path-row">
              <input
                value={personMivolo}
                onChange={(event) => setPersonMivolo(event.target.value)}
                placeholder={defaultMivoloPath}
                spellCheck={false}
                className="mono"
              />
              <button
                type="button"
                className="btn ghost sm"
                onClick={() => void pickDirectory().then((path) => path && setPersonMivolo(path))}
              >
                选择
              </button>
            </div>
          </div>
          <div className="field">
            <label>推理设备</label>
            <select value={personDevice} onChange={(event) => setPersonDevice(event.target.value)}>
              <option value="auto">自动（有 GPU 用 GPU）</option>
              <option value="cpu">CPU</option>
              <option value="cuda">CUDA GPU</option>
            </select>
          </div>
          <div className="field">
            <label>检测置信度</label>
            <input
              value={personConfidence}
              onChange={(event) => setPersonConfidence(event.target.value)}
              inputMode="decimal"
              placeholder="0.35"
              className="mono"
            />
          </div>
        </div>
        <div className="llm-actions">
          <button type="button" className="btn primary" onClick={() => void savePersonDetect()} disabled={busy === "save-person-detect"}>
            {busy === "save-person-detect" ? "保存中…" : "保存人物检测配置"}
          </button>
          <button type="button" className="btn ghost" onClick={() => void setupPersonDetect()} disabled={busy !== null}>
            {busy === "setup-person-detect" ? "安装依赖中…" : "创建环境并安装依赖"}
          </button>
          <button type="button" className="btn ghost" onClick={() => void downloadPersonModels()} disabled={busy !== null}>
            {busy === "download-person-models" ? "下载模型中…" : "下载 YOLO / MiVOLO 模型"}
          </button>
          <span className="hint">「创建环境」会在虚拟环境位置建立独立 venv 并自动切换解释器，不会修改系统 Python；模型下载不依赖推理环境，可先下载。安装可能需要数分钟，请等待按钮恢复。</span>
        </div>
        <p className="ai-vision-hint">
          推荐 uv 模式（自动使用 Python 3.11，兼容性最好）。两种方式都会安装到独立虚拟环境，避免系统或 uv 管理的 Python 触发 externally-managed-environment 限制；
          国内 PyPI 镜像若缺少 torch 等大包，会自动回退官方 PyPI 重试。模型通过 hf-mirror.com 直连下载，来自 iitolstykh/YOLO-Face-Person-Detector 与 iitolstykh/mivolo_v2。
        </p>
        {personSetupResult && (
          <pre
            className="section-note mono small"
            style={{ whiteSpace: "pre-wrap", wordBreak: "break-word", maxHeight: 260, overflow: "auto" }}
          >
            {personSetupResult}
          </pre>
        )}
        {personStatus && (
          <p className={`section-note mono small ${personStatus.ready ? "text-ok" : "text-warn"}`}>
            {personStatus.ready ? "✓ " : "✗ "}
            {personStatus.message}
          </p>
        )}
      </section>

      <section className="settings-section">
        <div className="section-head">
          <h3>数据位置</h3>
          <button type="button" className="btn ghost sm" onClick={() => api.revealDataDir()}>
            <Icon name="folder-open" size={14} />
            打开数据目录
          </button>
        </div>
        <div className="person-path-row cache-path-row">
          <input value={dataPath} onChange={(event) => setDataPath(event.target.value)} className="mono" placeholder="选择新的数据目录" />
          <button type="button" className="btn ghost sm" onClick={() => void pickDirectory().then((path) => path && setDataPath(path))}>选择目录</button>
          <button type="button" className="btn primary sm" disabled={busy !== null || !dataPath.trim() || dataPath === boot.dataDir} onClick={() => setConfirm({ kind: "data", path: dataPath.trim() })}>保存数据目录</button>
        </div>
        <p className="section-note">保存后会立即重启，并从新数据目录加载数据，同时更新程序目录下 vam-manager.yaml 中的数据位置。目标目录已有 data.db 时直接使用；没有时会把当前数据库、日志、垃圾箱和缓存迁移过去。目录会自动放开权限（所有 Windows 用户可读写）。</p>
        <div className="path-grid">
          <button type="button" onClick={() => openPath(boot.configFile)}>
            <span>配置文件（数据位置与全部设置）</span>
            <em className="mono">{boot.configFile}</em>
          </button>
          <button type="button" onClick={() => openPath(boot.dataDir)}>
            <span>数据目录（数据库、缓存、日志、垃圾箱）</span>
            <em className="mono">{boot.dataDir}</em>
          </button>
          <button type="button" onClick={() => openPath(boot.cacheDir)}>
            <span>缓存</span>
            <em className="mono">{boot.cacheDir}</em>
          </button>
          <button type="button" onClick={() => openPath(boot.trashDir)}>
            <span>应用内垃圾箱</span>
            <em className="mono">{boot.trashDir}</em>
          </button>
          <button type="button" onClick={() => openPath(boot.logsDir)}>
            <span>日志</span>
            <em className="mono">{boot.logsDir}</em>
          </button>
        </div>
      </section>

      <section className="settings-section danger-zone">
        <div className="section-head">
          <h3>维护</h3>
        </div>
        <div className="setting-row">
          <div className="setting-main">
            <strong>清空索引数据库</strong>
            <span>不会删除任何 .var 文件，仅移除索引、依赖与内容记录。</span>
          </div>
          <button type="button" className="btn danger ghost" onClick={() => setConfirm({ kind: "clear" })}>
            <Icon name="trash" size={15} />
            清空索引
          </button>
        </div>
      </section>

      <footer className="settings-about">
        <div className="brand-mark small">
          <span>V</span>
        </div>
        <div>
          <strong>VaM Manager v{boot.version}</strong>
          <span>面向 Windows 10/11 的离线资源管理器 · 一期 MVP</span>
        </div>
      </footer>

      {confirm && (
        <Modal
          title={
            confirm.kind === "clear"
              ? "清空索引数据库？"
              : confirm.kind === "game"
                ? "移除游戏本体？"
                : confirm.kind === "data"
                  ? "保存数据目录并重启？"
                  : "移除资源库？"
          }
          subtitle={confirm.kind === "data" ? "保存后应用会自动重启并使用新目录" : "此操作不会删除磁盘上的 .var 文件"}
          onClose={() => setConfirm(null)}
          footer={
            <>
              <button type="button" className="btn ghost" onClick={() => setConfirm(null)}>
                取消
              </button>
              <button
                type="button"
                className="btn danger"
                onClick={handleConfirm}
                disabled={busy !== null}
              >
                {busy ? "处理中…" : "确认"}
              </button>
            </>
          }
        >
          {confirm.kind === "clear" && (
            <p>
              将移除所有游戏、资源库与包索引。资源库目录可以重新添加并扫描恢复。应用内垃圾箱中的文件不受影响。
            </p>
          )}
          {confirm.kind === "game" && (
            <p>
              将移除 <strong>{confirm.name}</strong> 的索引与资源库配置，磁盘上的游戏和包保持原样。
            </p>
          )}
          {confirm.kind === "library" && (
            <p className="mono">{confirm.path}</p>
          )}
          {confirm.kind === "data" && (
            <>
              <p>将数据目录保存为：</p>
              <p className="mono">{confirm.path}</p>
              <p>保存后应用会立即重启并从该目录加载数据，vam-manager.yaml 中的数据位置会同步更新。目录已有 data.db 时直接使用该数据；没有时会把当前数据库、日志、垃圾箱和缓存复制过去。资源库中的 .var 文件不受影响。保存期间不能执行扫描、下载或打标签。</p>
            </>
          )}
        </Modal>
      )}
    </div>
  );
}
