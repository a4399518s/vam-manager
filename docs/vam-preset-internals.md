# VaM 人物预设与物品注册机制（反编译笔记）

> 2026-12-12 对 VaM 1.22.0.3 的 `Assembly-CSharp.dll` 反编译分析成果记录，供后续维护人物导出/预设加载相关功能查阅，避免重复逆向。
> 目标 DLL：`<VaM 根目录>\VaM_Data\Managed\Assembly-CSharp.dll`
> 工具与方法：Python `dnfile` 0.18.0 + `dncil` 1.0.2 解析 .NET 元数据与 IL，自写反汇编脚本（方法表定位、token 解析、#US 字符串堆遍历）。关键方法与字符串：`DAZCharacterSelector.RestoreFromJSON`、`RefreshDynamicHair/Clothes`、`SyncCustomItems`、`DAZMorphBank.RefreshPackageMorphs`、`MVR.FileManagement.FileManager.NormalizeID`。

## 1. 预设加载链路（DAZCharacterSelector.RestoreFromJSON）

外观预设（.vap）里的每个物品/变形条目都按字符串 id 查注册表，**不是按文件是否存在**：

- **id 标准化**：`FileManager.NormalizeID(id)`
  - `SELF:/路径`：若 `CurrentPackageUid` 非空（从包内加载场景时），改写成 `包UID:/路径`；为空时（加载用户预设）剥掉 `SELF:` 五个字符，剩下 **带前导斜杠** 的 `/Custom/...`；
  - 之后 NormalizeCommon 处理 `.latest`、`.minNN` 等版本写法。
- **头发/服饰查找**：`GetHairItem(normalizedId)` / `GetClothingItem(...)`，在字典 `_hairItemById` / `_clothingItemById` 中依次按 uid、`fileEntry.Uid`、internalUid 匹配；另有 `_hairItemByBackupId` 按 backupId 匹配；
  - 都查不到时回退 `GetHairItem(internalId)`（即预设条目里的 `作者:名` 内部 ID）；
  - 仍失败则 `SetActiveHairItem` 打印 **`Hair item {id} is missing`**（clothing 同理）。该日志 = **注册表字典查找失败**，与磁盘文件有无无关。
- **变形查找**：`GetMorphByUid`（uid 形如 `作者.包.版本:/Custom/Atom/Person/Morphs/...` 或包内路径）→ 失败回退 `GetMorphByDisplayName`（条目里的 name）→ 仍失败打印 `Could not find morph by uid {uid} or name {name} referenced in save file`。

推论（与实测日志吻合）：只要物品被 VaM 注册（见第 2 节），即使预设引用路径形态与注册 uid 不完全一致，也能经 internalId/显示名回退命中；反之物品从未注册时，两条回退都会失败——这正是旧版导出（资源放在 `Custom/_VamBoxExports`）全部报 missing、而恰好在已链接包内的物品却能加载的原因。

## 2. 散装物品注册（仅在启动时扫描）

VaM 不会扫描整个 `Custom` 目录，散装条目只在**启动时**从固定标准目录注册：

- **头发/服饰**：`DAZCharacterSelector.RefreshDynamicHair` / `RefreshDynamicClothes` → `SyncCustomItems`，扫描根为
  - `Custom/Hair/Female/`、`Custom/Hair/Male/`
  - `Custom/Clothing/Female/`、`Custom/Clothing/Male/`
  
  递归 `FindAllFiles "*.vam"` 并解析注册。放在其他目录（如自定义子目录）的 .vam 永远不会注册。
- **变形**：`DAZMorphBank.RefreshPackageMorphs`：
  - 用 `autoImportFolder`（= `Custom/Atom/Person/Morphs/...` 体系）+ `FileManager.FindVarDirectories(autoImportFolder, 1)` 找散装变形目录；
  - 每个 var 组可设自定义选项 `preloadMorphs` 决定是否预载；
  - 用 `currentLoadedMorphPackageUids` / `currentPreloadMorphPackageUids` 集合与上次快照比对，**集合相等直接跳过**（无变化不重导入）；`currentLoadedMorphPackageUids` 是实例字段、新建 morph bank 时为 null，所以每次启动首次调用都会真正执行导入；
  - 每个 `.vmi` 变形在导入时加载同目录同名 `.vmb`（morph deltas，存放 numDeltas 个顶点的位移数据）；`.vmb` 缺失时打印 **`Missing morph deltas file {path}.vmb. Cannot import`** 并跳过该变形，人物体型/脸型回落默认值——这是“预设导出后完全不像”的典型原因；
  - 集合变化时：先收集所有 `isInPackage` 且 `morphValue != startValue` 的变形（记 uid→值、uid→显示名、显示名→值），对 subbank 执行 `ClearPackageMorphs` 并 `RebuildAllLookups`，再对每个变形目录 `RuntimeImportFromDir` → `CompletePackageMorphAdd` → 再次 `RebuildAllLookups`；
  - 最后按 uid 回填原值，uid 找不到时用显示名回退（`GetMorphByDisplayName`），并 `CleanDemandActivatedMorphs` 清理按需激活的形态。
- **皮肤/妆容等贴图**：预设 `textures` storable 的字段（`faceDiffuseUrl` 等）直接存引用字符串，同样走第 3 节的路径解析，目标文件需在 `Custom/Atom/Person/Textures/...` 等实际路径存在。
- 结论：**导出产物必须按包内原始相对路径镜像到上述标准目录**，预设条目才能在下次启动后被注册、加载命中。

## 3. 引用解析规则（实测 + 反编译）

- `SELF:/路径` 是本地引用唯一可靠写法，**分隔符必须是 `:/`**：`SELF:Custom/...`（缺斜杠）会被按相对路径解析而失效；
- **裸路径**（无 scheme）按"相对当前文件所在目录"解析——这是给 `.vaj`/`.vam` 同目录贴图（如 `"Shirt.png"`）用的；在预设顶层用裸 `Custom/...` 会全部落空；
- 从包内加载时 `SELF:` 会被改写成当前包 uid 前缀；直接写 `作者.包.版本:/路径` 的全局 UID 引用只在 `AddonPackages`（含 link 链接）内解析，**不回退到 Custom 散装文件**；
- `.latest`、`.minNN` 会被 NormalizeID 归一化。

## 4. .vap 外观预设结构（对照真实预设整理）

- `geometry` storable：`clothing[]` / `hair[]`（每项含 `id`=路径引用、`internalId`=`作者:名`、`enabled`），`morphs[]`（`{uid, name, value}`）；
- 每个物品另有一组 `作者:名` + `Sim`/`ItemControl`/`WrapControl`/`Material*` storables 保存物品设置与材质（不含 uid）；
- `textures` storable：`faceDiffuseUrl` 等字段直接存贴图引用；
- 场景文件中人物为 `atoms[]` 里 `type=="Person"` 的元素，取其 `storables` 包装为 `{"storables":[...]}` 即等价于"游戏内手动保存外观预设"；场景动画等 `*Animation` storables 加载预设时被忽略；`control`/`pluginmanager`/`plugin#*` 属场景状态与插件配置，导出时应剔除，避免加载时拉取插件包。

## 5. 日志行解读速查

| 日志 | 含义 |
|---|---|
| `Hair item {id} is missing` / `Clothing item {id} is missing` | 物品注册表（`_hairItemById` 等）查找失败，internalId 回退也失败——物品未注册（不在标准目录 / 源包对游戏不可见） |
| `Could not find morph by uid {uid} or name {name} referenced in save file` | 变形 bank 里 uid 与显示名都查不到——.vmi 未被导入 |
| `Missing morph deltas file {path}.vmb. Cannot import` | `.vmi` 已找到但同目录同名 `.vmb` 缺失——该变形无法导入（导出时 .vmi 与 .vmb 必须成对镜像） |
| `Path {path} is not valid` | 贴图/资源 URL 字符串本身非法（格式问题而非缺文件） |

## 6. PresetLoader 插件（ky1001）

- 面板只列匹配 `Preset_*.vap` 的文件（`FileManagerSecure.GetFiles(path, "Preset_*.vap")`，递归 `GetAllFiles` 亦然），显示时剥掉 `Preset_` 前缀——即 VaM 外观预设的命名约定；
- 「使用合并加载」可保留其他参数；插件里 `ky1001/PresetLoader/...` 的「预设名称/预设值」是插件自有设置，与导出的 .vap 无关。

## 7. 对导出实现的影响（实现对照）

| 反编译结论 | 导出实现 |
|---|---|
| 散装条目只在启动时从标准目录注册 | 资源按包内原始相对路径镜像到游戏根（`Custom/Hair|Clothing/<性别>/...`、`Custom/Atom/Person/Morphs/...`、`Custom/Atom/Person/Textures/...`） |
| `SELF:` 必须带 `:/`，裸路径按相对文件目录解析 | 预设内引用统一改写为 `SELF:/<相对路径>`；.vaj/.vam 的兄弟贴图保持原相对位置 |
| `.vmi` 需要同名 `.vmb` 才能导入 | 复制 `.vmi` 时入队同目录同名 `.vmb`，且先于“目标已存在则跳过”判断，重导可补齐旧导出缺失的 deltas |
| 查找失败回退 internalId/显示名，仍依赖条目已被注册 | uid 与 internalId 双保险；只要镜像后的条目被启动扫描注册即可命中 |
| 标准目录可能已有用户散装文件 | 目标已存在同名文件一律跳过，不覆盖 |
| 启动时才扫描 | 导出后必须重启 VaM 才能生效 |
