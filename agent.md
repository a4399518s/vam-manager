# agent.md — VaM Manager 项目指引

> 面向 AI 编码助手的项目约定。修改代码前先读本文件；与 `docs/requirements.md` 冲突时，以需求文档为业务准绳，以本文件为工程准绳。

## 1. 项目是什么

**VaM Manager**：Windows 桌面应用，离线管理 Virt-A-Mate（VaM）的 `.var` 资源包。对标产品 VaM Box，一期完成「扫描索引 → 浏览检索 → 依赖分析 → 安全清理/导出 → 按需启动 → 还原」的本地闭环。

- 产品名 `VaM Manager`，包名 `vam-manager`，版本 `0.1.0`，identifier `com.vammanager.app`
- **仅 Windows 10 22H2 x64+ / NTFS / WebView2**；不做 macOS、Linux、云同步、账号体系
- **本地管理优先**：扫描、索引、清理与按需启动离线完成；Hub、LLM 与模型下载仅在用户主动配置后联网。不内置/分发 `.var`、不修改 VaM 游戏本体、不执行包内脚本
- 界面、错误提示、日志面向简体中文用户；默认浅色主题

需求基线见 `docs/requirements.md`（P0/P1 优先级、业务规则 BRULE-01~14、验收场景 S1~S8）。根目录 `doc-*.md`、`guide.md` 是**对标产品 VaM Box 的语雀文档资料**，不是本项目规格，参考交互即可，不要当成实现约束。

## 2. 技术栈

| 层 | 技术 |
| --- | --- |
| 桌面壳 | Tauri 2（`src-tauri/`） |
| 后端 | Rust 2021，`rusqlite`（bundled SQLite）、`zip`、`walkdir`、`rayon`、`anyhow`、`chrono`、`uuid`、`natord` |
| 前端 | React 19 + TypeScript 5.9（strict）+ Vite 7，无路由库、无 UI 组件库、无状态管理库 |
| 样式 | 单文件 `src/styles.css`，`:root` CSS 变量，`color-scheme: light` |
| 图标 | `src/components/Icon.tsx` 内联 SVG，不要引入图标库 |
| 通信 | `invoke` / `emit`，仅 `@tauri-apps/plugin-dialog` 一个插件 |

**这是 Rust 桌面项目，不是 Web 项目：不要起本地服务器、不要为看截图去启动/安装浏览器。** 用户明确禁止未经允许安装软件。

## 3. 目录与职责

```
src/                     前端
  App.tsx                根组件：bootstrap 状态、页面路由(Page)、扫描事件、Toast、游戏运行检测(6s 轮询)
  api.ts                 所有 invoke 封装 + 事件监听 + 文件选择对话框 + thumbnailUrl
  types.ts               与 Rust models.rs 一一对应的手写类型镜像
  utils.ts               格式化、TYPE_LABELS / TYPE_OPTIONS / DEP_OPTIONS / statusLabel
  thumbnails.ts          缩略图 URL 处理
  components/            UI 组件（TopBar / Sidebar / PackageCard / DetailsDrawer / Modal / Select / ...）
  views/                 HomeView / LibraryView / OnDemandView / TrashView / SettingsView / PlaceholderView
  styles.css             全部样式
src-tauri/
  src/lib.rs             组装 AppState、创建数据目录、注册 invoke_handler（**新增命令必须在此注册**）
  src/state.rs           AppState { db: Arc<Mutex<Connection>>, dirs: AppDirs, scan: ScanControl }
  src/models.rs          所有前后端 DTO（serde camelCase）
  src/db.rs              SQLite 连接、migrate(SCHEMA_V1/V2, user_version)、全部 SQL 查询
  src/commands.rs        大部分 Tauri 命令 + 文件操作（增删改/导出/垃圾箱/启动游戏）
  src/scanner.rs         遍历、ZIP 中央目录解析、meta.json、内容清单、缩略图、进度事件
  src/on_demand.rs       按需启动：选中集、链接探测/建立/校验/还原
  tauri.conf.json        窗口 1440x900(min 1080x680)、assetProtocol scope、打包图标
  Cargo.toml / Cargo.lock
scripts/*.bat            带 MSVC 环境的构建封装（见第 4 节）
docs/requirements.md    一期需求文档
dist/                   前端构建产物（gitignore）
```

## 4. 构建与验证（重要）

项目自带 `scripts/*.bat`，内部通过 `vswhere` 定位 Visual Studio Build Tools 并调用 `VC\Auxiliary\Build\vcvars64.bat`，同时把 `%USERPROFILE%\.cargo\bin` 加入 PATH。**cargo 默认不在 PATH**。

| 目的 | 命令 |
| --- | --- |
| 前端类型检查 + 打包 | `npm run build`（= `tsc --noEmit && vite build`）→ `dist/` |
| Rust 静态检查 | `scripts\cargo-check.bat`，或 `export PATH="$HOME/.cargo/bin:$PATH"` 后 `cd src-tauri && cargo check` |
| 开发运行 | `npm run tauri dev` / `scripts\tauri-dev.bat` |
| **打包并部署（唯一入口）** | **`build.bat`**（根目录）：选择发布版 / 调试版 → 安装依赖 → 编译 → 复制 exe 到部署目录 → 询问是否运行；也可用 `build.bat release` / `build.bat debug` 跳过选择。部署目录由 `DST_DIR` 指定，默认 `%LOCALAPPDATA%\VaM Manager\`，运行前可用同名环境变量覆盖 |

**打包必须调用根目录 `build.bat`，不要直接执行 `npm run tauri build` 再手工复制拷贝**。`build.bat` 负责：
1. 先选择打包版本（`scripts/build-dialog.ps1` 的 `-Mode build`）：
   - **发布版**（默认）：`tauri build`，`windows_subsystem = "windows"` 隐藏控制台黑窗口，不启用任何诊断日志 / WebView2 日志 / 系统点击看门狗，`[profile.release]` 启用体积与内存精简配置；产物在 `target/release/vam-manager.exe`。
   - **调试版**：`tauri build --debug --no-bundle`，显示控制台黑窗口并保留调试信息（dev profile `debug = true`），启用 `ui-diag.log` / `os-input.log` / `wv2.log` 与点击看门狗；产物在 `target/debug/vam-manager.exe`，不生成安装包。
2. 打包前检测 `vam-manager.exe` 是否在运行；在运行则弹出对话框，带默认勾选的「关闭当前进程」复选框，按钮为「继续运行 / 停止运行」；用户取消则中止打包。
3. 构建并复制完成后，再弹框询问「运行 / 取消」，选择运行则直接启动新版本。

诊断与看门狗只在 debug 构建启用（后端 `cfg(debug_assertions)`、前端 `TAURI_ENV_DEBUG=true`）；release 不要加任何监控或常驻轮询线程。

手工 `tauri build` 只更新 `src-tauri/target/release`，不会部署到游戏目录，也绕过了上述交互，因此不作为交付方式。

**最常见的坑**：`npm run build` 只更新 `dist/`，**运行中的 exe 不会变**。改了 Rust 或要让已安装程序生效，必须走 `build.bat` 重新编译。反馈"界面没变化"时先排查这一点，不要反复改前端代码。

标准验证 = `npm run build` 通过 + `cargo check` 通过 + `cargo test` 通过。项目已有 Rust 单元测试，覆盖标签解析、重复包、依赖闭包、缓存路径与人物统计；新增核心逻辑时同步补回归测试。

## 5. 前后端契约

- Rust 命令签名统一 `#[tauri::command(async)] fn xxx(...) -> Result<T, String>`，用 `.map_err(err)`（`err = |e| e.to_string()`）把 `anyhow::Error` 转成中文可读错误。错误文案遵循「原因 + 下一步」。
- 所有 DTO 用 `#[serde(rename_all = "camelCase")]`；入参结构体额外加 `default`。前端 `invoke` 参数因此是 camelCase（Rust `exe_path` ↔ 前端 `exePath`），**不要写成 snake_case**。
- 新增/修改字段必须**同时**改 `models.rs`、`types.ts`、`api.ts`（必要时 `views/`）。
- 命令清单以 `src-tauri/src/lib.rs` 的 `generate_handler!` 为准；忘记注册或名字不一致会导致前端 `invoke` 报 "command not found"（编译期发现不了）。`lib.rs` 的 `ipc_contract` 单元测试会直接解析 `src/api.ts` 与 handler 列表并断言前端命令全部已注册，**命令名改动必须同时改这三处**；数据目录迁移命令固定为 `migrate_data_root` / `save_data_root`。
- 扫描事件固定三个：`scan-progress`（进度）、`scan-complete`（结果汇总）、`scan-complete-error`（错误字符串），前端在 `App.tsx` 里监听并 `unlisten`。
- 缩略图路径经 `convertFileSrc` 转换（`api.ts` 的 `thumbnailUrl`），默认受 `tauri.conf.json` 的 `assetProtocol.scope` 限制；启动与缓存迁移时会调用 `Scopes::allow_directory` 动态授权当前缓存目录，迁到其他盘符后仍可显示。

## 6. 数据层约定

- 配置固定为 exe 同目录的 `vam-manager.yaml`（`config.rs`，原子写入）：记录 `data_dir` 与全部设置项，程序只写 yaml、数据目录与游戏的 link/收藏。数据库位于 `<data_dir>/data.db`；子目录：`cache/thumbs`、`cache/hub_images`、`cache/python-env`、`trash`、`logs`。设置读写统一走 `db::get_setting/set_setting`（已初始化时路由到 yaml，测试未初始化时回退 settings 表）。旧版 `location.json` 只用于首次生成 yaml 的迁移探测。
- 连接开启 WAL、`synchronous=NORMAL`、`foreign_keys=ON`、`busy_timeout=10s`；`db::open` 自动 `migrate`，用 `PRAGMA user_version` 分版（V1 主表，V2 按需启动表）。**改表结构必须新增一个 version 分支 + `SCHEMA_Vn`，不要改已发布的 SCHEMA_V1/V2**。
- 包身份 = `package_key`（稳定）+ `root_id + rel_path`（磁盘位置唯一）。**库路径存相对路径，不存绝对路径**；路径比较统一规范化（小写、反斜杠、去尾分隔符、去 `\\?\` 前缀），见 `commands.rs` 的 `normalize_path` / `path_key`。
- `status='missing'` 是墓碑（界面文案「已删除」），删除走应用内垃圾箱 `trash/`，保留记录和用户数据；`trash_empty` 只清索引记录与关联表（dependencies / content_items / od_selected / od_links），不删除磁盘 .var 文件，下次扫描会重新入库。
- `od_links.status='pending'` 的记录在启动时由 `db::recover_od_links` 清理，用于崩溃恢复。
- rusqlite 坑：`query_map(...).collect()` **不能直接收集成 `anyhow::Result<Vec<_>>`**，要先 `.collect::<Vec<_>>()` 再 `.collect::<rusqlite::Result<Vec<_>>>()`（或 `collect::<rusqlite::Result<_>>()`），再 `?` 转换。
- 大批量扫描用 rayon 并行解析，但 DB 写入持 `Mutex<Connection>`；不要在持锁期间做慢 IO 或 emit 事件。

## 7. 业务硬规则（改动时不可违反）

1. **游戏运行保护**：`is_vam_running()`（tasklist 查 `VaM.exe`）为真时，禁止移动、删除、清空垃圾箱、建链、还原、写 sidecar。所有写操作入口都要先判断。
2. **破坏性操作必须有预览 + 确认**：删除 → `delete_preview` 展示反向依赖与孤儿候选；导出 → `export_preview` 展示依赖闭包与缺失依赖；清空数据库、清空垃圾箱、应用/还原按需启动都要二次确认，默认按钮是安全选项。
3. **绝不覆盖用户文件**：导出冲突策略 `skip` / `overwrite` / `rename`，默认 `skip`；不静默覆盖。
4. **只读写游戏目录的 `AddonPackages`、链接、sidecar**，不得改 `VaM.exe` / `VaM_Data`；不执行 `.var` 内任何脚本或可执行文件，只读 ZIP 中央目录与必要条目（防 Zip Slip）。
5. **按需启动**：链接名保持 `.var` 后缀；同卷优先硬链接（硬链接失败回退符号链接），跨盘只能符号链接；同卷旧符号链接在同步时替换为硬链接；只删除工具自建且目标校验通过的链接（`remove_tool_link`），用户手工链接不得动；任一步失败不留「半套链接」。
6. **扫描忽略符号链接形式的 `.var`**（`purge_symlink_packages`），避免与按需启动产物重复计数。
7. `meta.json` 优先于文件名回退；单字段缺失降级处理，不因一个坏包中断整库扫描；损坏包标记 `corrupt` 并记录原因。
8. 类型常量以 `utils.ts` 的 `TYPE_LABELS` / `TYPE_OPTIONS` 为单一来源，Rust `scanner.rs` 有对应的路径→类型映射，新增类型两边同步。
9. 一期**不联网补依赖、不接 VaM Hub**；依赖解析只做本地：精确版本优先 → 同包名最高可用版本 → 标记缺失。

## 8. 风格约定

- 前端：函数组件 + hooks，`strict` TS 开着 `noUnusedLocals` / `noUnusedParameters`，不要留未使用变量；状态由 `App.tsx` 下发，页面通过 props 拿 `boot` / `scanning` / `gameRunning` / `onToast`。
- 页面路由是 `Page` 联合类型（`home / library / groups / tags / hub / ondemand / trash / settings`），加页面要改 `types.ts`、`App.tsx`、`Sidebar.tsx` 三处。
- 标签系统：标签按 `category + name` 唯一（`tags` 表），包与标签多对多（`package_tags`，`source = manual | ai`）；用户输入支持「分类:值」简写，见 `db::parse_tag_text`。
- AI 标签输出契约：系统提示词由 `llm_system_prompt` 设置项提供（默认 `llm::DEFAULT_SYSTEM_PROMPT`，含 A→I 标签体系与输出示例），模型自由决定标签名与内容，**不设词表、不设数量上限**；输出为「每行一条 标签：值」（全角冒号、顿号多值），`llm::parse_tags` 按行解析并兼容 JSON、【场景N】分段。标签名 64 字 / 值 200 字只是安全兜底，见 `db::normalize_tag_input`。
- 大模型能力：`llm.rs` 走 OpenAI 兼容 `/chat/completions`，配置存 `settings`（`llm_base_url / llm_api_key / llm_model / llm_vision / llm_vision_model / llm_system_prompt / llm_temperature`），复用 `hub.rs` 的代理客户端；API Key 只存本机，不要写死或提交。系统提示词直接使用 `llm_system_prompt`，不再注入固定词表、补充要求或标签数量上限。
- 后台打标签：不再自动轮询，改由资源库页「后台打标」按包类型手动启动；与多选任务共用单任务锁，不覆盖已有手动标签。资源库多选「全选全部」按当前筛选条件分页拉取完整 ID，不限本页已加载数据。
- 资源库快捷分组：进入多选后，`select-bar` 底部展示所有分组 chip，目标组单选（子组按 depth 缩进）；先选目标组，再点击网格 / 目录内容即调用 `group_add_packages` 加入并保持多选，重复加入幂等，取消勾选不会移除分组关系。选中组后调用 `group_packages`（后端递归含全部子组）加载成员 ID，网格显示「已在组内」角标、目录行显示组内标记，新加入立即回显。资源库不设固定 `max-width`，窗口放大后网格自动扩展；Tauri 窗口允许最大化，最小宽度 900。
- 大模型请求约定：**不要传 `max_tokens`**——推理型模型会先把输出配额消耗在 `reasoning_content` 上，配额用尽就返回空 `content` 且 `finish_reason=length`；由服务端按模型默认上限输出。模型支持视觉时，开启 `llm_vision` 就把预览图作为 `image_url` 直接发给 `llm_model`，`llm_vision_model` 留空即用主模型、填写时才作为覆盖，不再自动降级为纯文本；`content` 为空时退回 `reasoning_content` 兜底。
- 人物检测：可选本地组件 `person_detect.rs` + `scripts/person_detect.py`，使用 YOLO 人体/人脸检测器与 MiVOLO v2（Hugging Face `iitolstykh/mivolo_v2`）统计人物；配置项为 `person_detect_enabled / python / yolo / mivolo / device / confidence / env_mode / venv_dir / uv / pip_index / torch_index / model_endpoint`。设置页先选「Python 环境方式」下拉单选（指定 Python / uv），再选「虚拟环境位置」（留空即缓存目录 `python-env`）；模型默认放在该虚拟环境的 `models` 子目录，整个环境自包含。开启后 AI 打标签前批量检测并写入 `source='detector'` 的「男人 / 女人 / 人数 / 性别未知」标签，无人时写「人物：0」；`replace_detector` 只替换检测器旧统计，保留手动与 AI 标签。AI 弹窗「仅人物检测」可不调用大模型。
- 人物检测 CLI 约定：`scripts/person_detect.py` 由 `include_str!` **编译期内嵌**，改脚本或 Rust 调用参数后必须重新编译 exe，`ensure_script` 才会把新版写到缓存目录。调用一律用具名参数：`--check`、`--download-models` 是开关，请求/响应路径必须分别跟在 `--request` / `--response` 后，不能把路径当成 `--download-models` 的位置参数（argparse 会报 unrecognized arguments）。`--response` 可省略，脚本异常分支在 response 为空时改为向 stderr 打印结构化 JSON，不能对 `None` 调用 `Path()`。
- 模型下载只用 Python 标准库 `urllib` 直连 HF 兼容端点（`/api/models/<repo>` 列文件、`/resolve/main/<file>?download=true` 流式下载、`.part` 临时文件 + 跳过已存在文件），**不依赖 `huggingface_hub`**，确保在推理环境尚未安装时也能下载。模型默认位置由数据目录 `models` 迁入虚拟环境后，旧的已下载模型会在下载命令里一次性复制到新位置（源目录保留）。依赖安装先走用户配置的国内 PyPI 镜像，失败（如清华镜像缺 torch）自动回退 `https://pypi.org/simple` 重试一次，并把两次错误完整返回；uv 模式创建 venv 需要能获取 Python 3.11。
- **安装依赖绝不直接对系统 / uv 管理的 Python 执行 pip**（会触发 PEP 668 `externally-managed-environment`）：两种方式都先创建独立 venv（uv 用 `uv venv --python 3.11`，指定 Python 用 `<python> -m venv`），再由 `uv pip --python <venv>` 或 `<venv> -m pip` 安装；成功后把 `person_detect_python` 写回 venv 解释器，使检查环境、模型下载与推理使用同一环境。
- 缓存目录：`cache_dir` 设置项在启动时读取，运行时只能通过「迁移缓存」命令修改；先复制校验、更新 `packages.thumb_cache_path` 与设置，再切换 `AppDirs` 的共享路径并清理旧目录。目标必须为空目录，迁移时禁止扫描 / Hub 下载 / AI 任务。启动与迁移时会动态扩展 Tauri asset protocol scope，保证新目录缩略图可读；路径重写按字符比较，避免 Unicode 大小写转换导致字节切片错位。默认虚拟环境位于缓存目录 `python-env`，随缓存一起迁移；迁移时同步重写 `person_detect_venv_dir / python / yolo / mivolo` 中指向旧缓存的绝对路径（留空的设置项运行时自动跟随新缓存）。
- 按需启动分组同步：分组选择框支持复选框多选，`od_sync_groups` 将选择集重建为所选分组（含子组）与递归依赖的并集，并在同一数据库事务内调用链接重建；取消勾选的分组产生的旧链接会被删除。同卷优先硬链接、跨盘只能符号链接，同卷旧符号链接同步时替换为硬链接，绝不复制实体包；无法确认是链接的无关实体 `.var` 会保留并报错。
- 样式用现有 `:root` 变量（`--accent` 粉 `#e0356d`、`--accent-2` 紫 `--good/warn/bad`），新增 class 写在 `styles.css`，不要内联大段样式、不要引入 CSS 框架。
- 命名：Rust snake_case / TS camelCase；文件名与组件名一致；中文文案简洁，避免技术黑话。
- 保持「核心逻辑不依赖 UI」的分层：扫描、ZIP、依赖、文件操作放 Rust，前端只做展示与调用。
- 提交前看 `git status`：工作区可能混有与本次改动无关的未提交修改，只提交自己改的文件。

## 9. 快速上手检查单

改一处功能时按这个顺序过一遍：

1. 需求 ID 对上 `docs/requirements.md`（GM/LB/SC/BR/SR/DP/OP/OD/PF/ST/HM）
2. Rust：DTO(`models.rs`) → SQL(`db.rs`) → 命令(`commands.rs` / `scanner.rs` / `on_demand.rs`) → **注册到 `lib.rs`**
3. 前端：类型(`types.ts`) → `api.ts` → view / component → 文案与 `utils.ts`
4. 破坏性路径：预检游戏是否运行、预览、确认、错误处理、失败不覆盖/不留半成品
5. 验证：`npm run build` + `cargo check`；涉及已安装 exe 的行为变化用根目录 `build.bat` 打包并部署（不要手工 `npm run tauri build` + 复制）
