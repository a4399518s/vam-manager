# 人物预设一键导出到 VaM（设计文档）

> 状态：已交付（2026-12-12）。实际实现为**自包含导出**（原 P2 模式）；原 P1 轻量模式未实现。
> 目标版本：人物库导出功能

## 1. 背景与目标

人物库已能从资源包中解析出人物（.vap 外观预设、场景内嵌 Person、旧版 Saves/Person 存档），记录归属包、引用与预览图。本功能让用户在人物库中**一键把人物导出为 VaM 用户外观预设**，进游戏即可在 Person → Presets → Appearance 中加载。

核心约束（延续原有红线）：

- **全流程只读用户的 .var**，导出只写游戏根目录下的 `Custom\...`；
- 人物分组语义不变（分组跟随归属包），导出是人物级操作；
- 导出产物不依赖本工具，VaM 独立可用。

## 2. 使用流程

### 2.1 单选导出

- 人物卡片右键菜单新增「导出到 VaM 预设」；
- CharacterDrawer（人物详情抽屉）操作区新增「导出预设」按钮；
- 打开导出确认弹窗（见 2.3），导出该人物。

### 2.2 多选导出

- 多选模式下，多选条新增「导出预设」按钮（位于「加入分组」旁）；
- 选择集合是**归属包**（与现有分组语义一致），因此批量导出 = 导出所选包内的**全部人物**；
- 确认弹窗列出将导出的具体人物清单（名称 + 归属包 + 数量）；
- 批量执行时逐个人物处理，结束后 toast 汇总：`导出成功 N 个，失败 K 个`，失败项与警告可在报告中查看。

### 2.3 导出确认弹窗

内容分区：

1. **导出目标**：显示游戏根目录、预设目标路径 `Custom\Atom\Person\Appearance\` 与资源镜像根（游戏根）；
2. **人物清单**：单选时文件名可编辑（自动加 `Preset_` 前缀）；多选时显示自动命名规则与冲突处理结果预览；
3. **依赖检查**：列出人物在资源库索引中**缺失来源包**的引用（character_refs 的 missing 状态），黄色警告；导出时这些引用保留原 UID，需要在游戏 AddonPackages 中安装对应包才能完整加载。不阻断导出；
4. **选项**：是否同时导出缩略图（默认开）、重名处理（覆盖 / 自动重命名，默认后者）；
5. 底部「开始导出」。

### 2.4 游戏内加载

- 导出的是标准用户预设：`<VaM 根目录>\Custom\Atom\Person\Appearance\Preset_<名字>.vap`（同名 `.jpg` 为预设头像，270×270）；
- 引用资源按包内原始相对路径镜像到游戏根标准目录（见第 4 节）；
- VaM **只在启动时**扫描 `Custom` 目录注册散装条目与会话内可见的预设列表，**导出后必须重启 VaM**（或至少重开预设面板前重启）才能看到新内容；
- 游戏内：Person atom → Presets → Appearance → 选择导出名 → Load；或使用 PresetLoader 插件面板（先在分类列点「外观预设」，再点「选择现有…」）。

## 3. 来源处理

| 来源 | 提取方式 |
|---|---|
| `.vap`（vap） | 读出包内 `Custom/Atom/Person/Appearance/*.vap` 原始 JSON，改写引用后直接写出 |
| 场景（scene） | 解析 `Saves/scene/*.json`，按 `atom_id` 定位 Person atom（找不到时回退第一个 Person），取其 `storables` 数组；包装为 `{"storables":[...]}` 的 .vap |
| 旧版存档（legacy） | 与 vap 基本一致（顶层 `storables`），提取改写后写出 |

- 场景状态 storable（`id == "control"`）、`pluginmanager` 与全部 `plugin#*` 插件配置**剔除**，避免加载预设时尝试拉取插件包，也避免把场景动画等无关数据带入外观预设；
- 场景人物导出的产物与游戏内"手动保存外观预设"等价。

## 4. 自包含导出：资源镜像与引用改写

### 4.1 关键结论（反编译 Assembly-CSharp.dll 证实）

> 完整反编译成果（加载链路、查找字典、注册机制、日志行解读、复现方法）见 [vam-preset-internals.md](vam-preset-internals.md)。

VaM 加载预设时对 `SELF:/路径` 的处理并不检查文件是否存在，而是走**注册表字典查找**（hair/clothing 按 uid 查 `_hairItemById` / `_clothingItemById`，morph 按 uid 或 displayName 查 morph bank）。而散装条目只在**启动时**从标准目录注册：

- 头发/服饰：`DAZCharacterSelector.RefreshDynamicHair/Clothes` → `SyncCustomItems` 只递归扫描 `Custom/Hair/{Female,Male}/` 与 `Custom/Clothing/{Female,Male}/` 下的 `*.vam`；
- 变形：`DAZMorphBank.RefreshPackageMorphs` 经 `autoImportFolder` 自动导入 `Custom/Atom/Person/Morphs/...` 下的 `.vmi` 等；
- 皮肤/妆容等贴图经 `Custom/Atom/Person/Textures/...` 引用；
- `.vaj`/`.vam` 内的相对引用（同目录贴图）依赖文件保持在原相对位置。

放在自定义子目录（如旧版 `Custom/_VamBoxExports`）里的文件永远不会注册，预设里的条目会全部报 `Hair/Clothing item ... is missing` / `Could not find morph by uid ...`。

### 4.2 实现规则

- **镜像**：对导出 JSON 做通用递归扫描（不枚举字段名），识别两类引用字符串：
  - 包内资源（`SELF:/路径`）；
  - 外部包资源（`作者.包.版本:/路径`，版本段命中优先、`latest` 取最高版本兜底）；
- **复制位置**：按包内原始相对路径**镜像到游戏根**（`Custom/Hair/...`、`Custom/Clothing/...`、`Custom/Atom/Person/Morphs/...`、`Custom/Atom/Person/Textures/...` 等标准目录）；
- **非标准路径重定位**：部分历史包把贴图打包在 `AddonPackages/<目录>/` 或 VaM 临时导入目录（如 `1728735982/`）下。图片（png/jpg/jpeg/tga/bmp/gif/webp）若目标路径不在 `Custom/` 下，一律改投到 `Custom/Atom/Person/Textures/Imported/<原相对路径>`（`AddonPackages/` 前缀会被去掉），引用同步改写；其余类型保持原路径，避免在 VaM 根目录、包扫描目录生成散装文件夹；
- **增量写入**：预设 `.vap` 与同名 `.jpg` 写入前先与现有文件逐字节比较，内容一致则跳过，不刷新时间戳；
- **引用改写**：能定位来源包的引用一律改写为 `SELF:/<同一相对路径>`（分隔符必须是 `:/`；裸路径会被 VaM 当作"相对当前文件目录"解析）；无法定位来源包的引用保留原 UID 并在报告中列为 missing；
- **不覆盖**：目标已存在同名文件时**跳过**（用户自己的散装文件、此前导出留下的资源都不覆盖），跨人物共享同一资源天然去重；重导同一个人物时既有资源直接复用；
- **附属文件**：`.vam` 物品会自动带上同目录同名的 `.vaj`/`.vab`/预览图；`.vaj`/`.vam` 中以相对文件名引用的同目录贴图（jpg/png 等）一并复制；
- **变形数据**：`.vmi` 只是变形描述，真正的形变数据在同目录同名 `.vmb`（morph deltas）。两者必须成对镜像，否则 VaM 启动导入时打印 `Missing morph deltas file ... Cannot import` 并整体跳过该变形（人物体型/脸型回落到默认值）；补队列在“目标已存在则跳过”之前执行，因此重导旧人物也能补齐此前缺失的 `.vmb`；
- **递归处理**：被引用的 `.vam`（服装/发型物品定义文件）内部引用同样递归改写；Unity AssetBundle（`Custom/Assets/*.assetbundle`）按文件原样复制（bundle 内部自包含）；
- **收集范围**：clothing/hair 的 .vam 及其纹理、morph（.vmi）、皮肤/面部纹理、贴花等图像；**不收集**插件程序集与动画控制数据（随 storable 剔除）；
- **缺失引用处理**：包内找不到的引用文件，若游戏目录已有同路径文件则补一份到目标位置；确实缺失的只累计数量，导出报告合并为一条提示，不再逐文件刷警告；
- **旧目录清理**：导出成功后自动删除旧版 `Custom/_VamBoxExports` 目录并提示；旧预设需重新导出后才能生效；
- **限制**：递归完整性依赖通用扫描，个别特殊字段如未覆盖会缺件（报告中列 missing 引用）；磁盘占用显著增加，导出弹窗显示镜像根。

### 4.3 固定预设同步与清理

- **固定预设**：`characters.pinned_preset`（DB v14），按 `atom_id + internal_path` 在重新解析资源包时保留，避免索引重建丢失；`synced_preset` 记录最近一次同步出的文件名。
- **同步预设** `characters_sync_presets`：取出全部固定人物，按 `overwrite=true` 批量导出到 Appearance，文件名稳定为 `Preset_<显示名>`（重名追加「 · 包名」），逐个人物广播 `character-preset-sync-progress` 进度事件；同步完成后写回 `synced_preset`。
- **清除预设** `characters_clear_presets`：删除「已同步但未固定」人物对应的 `Preset_*.vap`（含历史命名 `名字 (2)`、`名字 · 包名` 及数据库记录的同步文件），已固定人物一律保留，只处理 Appearance 目录下的 `Preset_` 前缀文件。
- **同步人物索引** `characters_sync_index`：只处理尚无索引记录且包含人物内容的资源包，复用索引进度事件。

## 5. 命名与冲突

- 基础文件名 = 人物 `displayName`（场景多人物形如 `场景名 · atomId`），自动加 `Preset_` 前缀（已带不重复加）；
- 清理非法字符 `\ / : * ? " < > |` 与控制字符，去首尾空格与末尾点；
- 目标目录已存在同名 `.vap`（`overwrite=false` 默认）：自动重命名 `名字 (2).vap`、`名字 (3).vap`…；用户可选择「覆盖」；
- 批量导出内出现同名人物（如不同包都叫 Barbie）时，自动追加归属包名：`Barbie · RenVR.Barbie`，仍冲突再加序号；
- 单选导出可手工指定文件名（规则同上，冲突自动加序号，除非覆盖）。

## 6. 后端设计

### 6.1 数据来源

- characters / character_refs（人物与引用缺失状态）；
- packages / library_roots（归属包路径）；
- games 表 `root_dir`（导出目标：`<root_dir>\Custom\Atom\Person\Appearance`，资源镜像根：`<root_dir>`）；
- 自包含模式不再要求归属包在游戏 `AddonPackages` 可见——资源直接从资源库的 .var 读取镜像。

### 6.2 命令

```
character_export_plan(characterIds: i64[]) -> CharacterExportPlan
  gameRoot, targetDir, resourceRoot(= 游戏根),
  items: [{ characterId, displayName, sourceType,
            packageId, packageFileName, packageAuthor, packageName, packageVersion,
            suggestedFileName, refsMissing: [{ uid, assetPath }] }],
  warnings: string[]

character_export(characterIds: i64[], options: {
  overwrite: bool = false,      // 同名 .vap/.jpg 覆盖还是自动重命名
  withThumbnail: bool = true,   // 导出 270 缩略图
  fileName: string | null,      // 仅单选时生效
}) -> CharacterExportReport
  exported, failed,
  targetDir,
  items: [{ characterId, fileName, path, error?, copiedFiles, copiedBytes }],
  missingRefs: [{ uid, assetPath }],
  warnings: string[],
  durationMs
```

### 6.3 执行流程（单人物）

1. 查人物行与归属包位置（DB 锁内，短；批量时一次载入 UID 索引）；
2. **锁外**打开归属包 zip（只读），读源 JSON，按来源提取 storables；
3. 递归改写引用（统一为 `SELF:/<相对路径>`）并把被引用资源排入复制队列；
4. 复用人物库缩略图链路（`characters::ensure_character_thumbnail_impl`）生成/读取 270 缩略图，作为同名 `.jpg`；
5. 逐个处理队列：JSON 资源改写后写出，二进制原样复制，**目标已存在一律跳过**；
6. 写入预设文件（创建目录、处理重名）；
7. 汇总报告返回；批量时串行执行，无 DB 长锁；导出成功（≥1 个人物）后清理旧 `_VamBoxExports`。

约束：不修改、不重压缩任何 .var；写入失败仅影响该次导出，不回滚原包（原包未被触碰）。

## 7. 前端改动点

- `CharactersView`：右键菜单「导出到 VaM 预设」；多选条「导出预设」；导出确认弹窗（目标、清单、依赖检查、选项）与结果 toast；
- `CharacterDrawer`：操作区「导出预设」按钮；
- `api.ts` / `types.ts`：`characterExportPlan` / `characterExport` 及类型；
- 文案遵循现有风格：中文、说明性 hint、不做危险默认（重名默认不覆盖，资源文件一律不覆盖）。

## 8. 边界与已知限制

- VaM 只在**启动时**扫描 Custom 目录：导出后必须完整重启 VaM 才能注册新散装条目/列出新预设；
- 无法定位来源包的引用保留原 UID：对应包需在游戏 AddonPackages 可见时才能完整加载（报告中列出）；
- 场景人物导出剔除 `control` 与插件 storable，属预期；
- VaM 预设列表条目过多会变慢，建议按需导出，不提供"导出全库"；
- 目标目录若被用户改为只读/无权限，导出报错提示，不重试；
- 目标已有同名资源文件时跳过（不覆盖），若用户曾放置冲突内容需自行处理后重新导出。

## 9. 验证记录

1. 单元测试：SELF 改写与资源镜像路径、`.vmi` 对应 `.vmb` 变形数据补齐、命名清理与冲突逻辑（67 项 Rust 单元测试全绿）；
2. CDP 实测（2026-12-12）：
   - 场景人物样本：203 个资源文件 / 约 542MB 镜像到标准目录，预设内 102 个唯一 SELF 引用 **0 缺失**（Atom 76 / Clothing 11 / Hair 15），旧 `_VamBoxExports` 自动清理；
   - 外观预设样本：44 个文件 / 约 78MB，17 个引用 0 缺失；
   - 此前游戏内报 missing 的发型、服饰和变形样本均已落在标准目录；资源库中找不到来源包的外部引用按设计保留并在报告中列出；
3. 游戏内验收：重启 VaM 后加载导出的场景人物预设，检查外观、服装、发型与变形数据；
4. 固定预设同步/清理与路径重定位（2026-12-13）：新增用例覆盖 `write_if_changed` 内容一致跳过写入、`relocate_imported_dest`（`AddonPackages/` 与时间戳临时目录 → `Textures/Imported/`）；当前 Rust 单元测试 76 项全绿。

## 10. 分期结论

- **P1（轻量导出）**：未实现——用户明确选择直接做自包含导出；
- **P2（自包含导出）**：已交付（2026-12-12），本文件描述即最终实现；
- **不做**：整包资源"灌入" Custom、场景副本去依赖改写（正确性风险高，另行评估）。
