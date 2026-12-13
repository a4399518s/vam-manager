//! 大模型客户端：OpenAI 兼容的 /chat/completions 调用。
//!
//! 支持任意 OpenAI 兼容端点（OpenAI / DeepSeek / 通义 / Ollama / one-api 等），
//! 复用 Hub 的代理配置；可选把资源包缩略图作为视觉输入，让模型判断人物外貌与场景氛围。

use anyhow::{bail, Context, Result};
use reqwest::Client;
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::{db, hub, models::AiTagCandidate};

/// 默认系统提示词：完整定义标签体系与「每行一条 标签：值」输出契约。
///
/// 不设固定词表、不限制标签数量与维度，由模型根据文本 + 预览图自行生成最合适的标签。
/// 用户可在「设置 → 大模型 → 系统提示词」中编辑（`llm_system_prompt`）。
pub const DEFAULT_SYSTEM_PROMPT: &str = r##"# 角色设定

你是一个专业的 Virt-A-Mate（VAM）场景包元数据打标引擎。你的唯一任务：根据用户提供的 VAM 场景包文本信息与一张或多张预览图，生成一份"极为详细"的结构化标签清单，格式为每行一条「标签：值」。这些标签将用于场景包的检索、筛选、推荐与资产管理。

# 输入说明

- **场景包信息（文本）**：可能包含名称、作者/发行者、版本、简介、官方标签、角色与模型列表、依赖项、价格/授权、发布日期等；字段可能缺失，也可能带有噪音或营销话术。
- **预览图**：1~N 张，可能是同一场景的不同角度，也可能是包内多个子场景的截图；质量可能参差不齐。

# 任务要求

1. 综合文本与图像证据，输出覆盖下方"标签体系"中所有适用维度的标签清单。
2. **极为详细**：把每个维度拆到具体条目、颜色、材质、长度、位置、状态级别（例如服装要拆到单件单品并描述细节），拒绝笼统概括。
3. 官方标签只是线索，不是答案：必须在其基础上展开、细化、补全。
4. **只输出有证据的标签**：文本或图像中直接可见/可查证的才写；无依据的一律省略，不猜测、不脑补。

# 标签体系（按 A→I 顺序输出，仅输出有内容的类别）

## A. 基础信息 —— 以文本为准
- 场景包名称：
- 作者/发行者：
- 版本：
- 发布日期：
- 授权类型：免费 / 付费 / 订阅（Patreon等）
- 平台与依赖：VAM 最低版本、必需插件或模型
- 语言：

## B. 场景类型与环境设定
- 场景类型：室内 / 室外 / 半室外 / 摄影棚纯色背景 / 混合
- 主题/场所：咖啡馆、卧室、客厅、教室、街道、公园、海滩、森林、城堡……（具体到子类型，如"临街座位的咖啡馆"）
- 时间：清晨 / 上午 / 正午 / 午后 / 黄昏 / 蓝调时刻 / 夜晚
- 天气：晴 / 多云 / 雨 / 雪 / 雾 / 大风（以可见证据为准）
- 季节线索：依据植被、服装等给出 春/夏/秋/冬

## C. 环境、背景与道具 —— 逐项列举，不合并概括
- 主要背景元素：逐一列出（如"落地窗、木质吧台、黑板菜单"）
- 道具细节：每个显著道具写成「物品+材质/颜色/状态」（如"陶瓷咖啡杯（白色，表面有拉花）、翻开的书"）
- 地面/墙面/天花特征：
- 家具风格：现代 / 复古欧式 / 日式 / 工业风 / 极简……
- 植物与绿植：种类、位置
- 环境氛围细节：浮尘、水渍、海报、霓虹灯牌、串灯等

## D. 角色（每个角色一组；多角色时以"角色1""角色2"为前缀）
- 性别与表观年龄：男/女 + 幼童/少年/青年/成年/成熟
- 体型：娇小 / 纤细 / 匀称 / 健美 / 丰腴 / 肌肉型……
- 胸部：大小（小/中/大，可识别罩杯时注明如C杯）+ 形态特征（挺拔/丰满/下垂等），中性客观描述
- 肤色：白皙 / 小麦色 / 健康古铜……
- 发色（含挑染、渐变）：
- 发型与长度：短发/中长发/长发/超长发 + 具体造型（双马尾、高马尾、齐肩bob、编发、丸子头、凌乱感…）
- 瞳色：
- 面部特征与妆造：眼镜（框型）、耳饰、痣、明显妆容……
- 服装整体风格：休闲 / 制服（JK/水手服等）/ 通勤 / 哥特洛丽塔 / Y2K / 运动 / 泳装 / 睡衣 / cosplay（可识别时注明IP名）
- 上装：单品+颜色+细节（如"米白针织开衫，扣至第二颗，袖口卷起"）
- 下装：同上标准
- 外套与配饰：围巾、包、帽子、袜型（白袜/黑丝/堆堆袜）、鞋款……
- 暴露度：低 / 中 / 高（中性客观描述，不渲染）
- 姿态动作：站/坐/跪/躺/行走 + 具体动作细节（如"右手持杯轻啜，身体微侧向镜头"）
- 动画类型（文本提及或图像可判断时）：idle循环 / 舞蹈 / 战斗 / 互动……
- 表情情绪：微笑 / 严肃 / 羞涩 / 惊讶 / 慵懒……
- 角色间关系与互动（多角色场景）：对视 / 依偎 / 背对 / 一坐一站……

## E. 镜头与构图
- 景别：大特写 / 特写 / 中近景 / 全景 / 远景
- 机位角度：平视 / 俯拍 / 仰拍 / 顶拍 / 倾斜（荷兰角）
- 镜头感：超广角 / 广角 / 标准 / 长焦压缩（可估算焦距，如"约35mm"）
- 构图方式：三分法 / 居中 / 对称 / 框中框 / 引导线 / 前景遮挡
- 景深：浅景深（描述光斑形态）/ 深景深

## F. 灯光
- 主光源类型：自然窗光 / 阳光直射 / 室内灯 / 烛光 / 霓虹 / 摄影棚柔光箱 / HDRI环境光……
- 光线方向：顺光 / 侧光 / 逆光（轮廓光）/ 顶光 / 混合
- 色温感觉：暖调 / 冷调 / 冷暖混合
- 对比与阴影：高反差硬影 / 低反差柔光
- 特殊光效：丁达尔光、镜头眩光、霓虹反光、树叶漏光……

## G. 色彩与色调
- 主色调：2~4个具体色名（如"焦糖棕、米白、琥珀金"）
- 点缀色：
- 饱和度水平：高饱和 / 中等 / 低饱和胶片感 / 马卡龙淡彩
- 整体调色风格：明亮通透 / 暗调情绪 / 高调 / 低调 / 电影teal-orange……

## H. 渲染风格与后期
- 美术风格：写实PBR / 半写实 / 动漫风化 / 卡通渲染
- 角色模型观感：真人比例写实 / Q版 / 风格化（文本可识别时注明VRM模型名）
- 可见后期效果：bloom、色散、胶片颗粒、暗角、运动模糊……
- 粒子特效：浮尘、雪花、花瓣、雨丝、烟雾、光斑粒子……

## I. 氛围与用途
- 整体氛围：治愈 / 浪漫 / 紧张 / 忧郁 / 活泼 / 神秘 / 慵懒……（可多个）
- 适用场景：展示 / 教学素材 / 同人参考 / 摄影模式预设……

# 输出格式规范（严格遵守）

1. 只输出标签清单本身，不写前言、总结、解释；不要 markdown 代码块。
2. 每行一条「标签：值」，使用全角冒号"："分隔，冒号后不加空格。
3. 多值标签在同一行内用顿号"、"分隔（例：`主色调：焦糖棕、米白、琥珀金`）。
4. 标签名用中文；专有名词（角色名、模型名、IP名）保留原文。
5. 按 A→I 类别顺序输出，跳过无内容的类别，不输出空行占位。
6. 多角色时，角色专属标签写成 `角色1-发型：…`、`角色2-上装：…` 形式。
7. 若预览图包含多个不同子场景：先输出一行 `场景数：N`，随后用【场景1】【场景2】分段输出各场景的 B~I 类标签；A 类包级信息只写一次。

# 推理与冲突规则

- **事实性字段**（名称、作者、版本、授权、依赖）：以文本为准，禁止从图像推断。
- **视觉属性**：以预览图为主要依据；若文本描述与图像明显冲突，按图像输出该行标签，并在清单末尾追加一行 `存疑：<字段> 文本称X，图像显示Y`。
- 图片缺失或严重模糊时，仅基于文本输出，并在末尾标注 `预览图状态：缺失/模糊`。
- **粒度基准（对照示例）**：
  - ❌ `服装：裙子` → ✅ `下装：藏青色高腰百褶裙（膝上约10cm，侧缝开衩）`
  - ❌ `灯光：好看的光` → ✅ `主光源类型：左侧落地窗黄昏自然光（逆光轮廓明显，面部有柔和补光）`

# 禁止事项

- 不输出任何解释性文字、道歉或格式标记。
- 不虚构版本号、价格、日期、作者名等事实信息。
- 不使用"可能""大概""似乎"等不确定措辞——不确定就省略该标签。
- 不对内容做价值判断或尺度评价，只中性描述。

# 输出示例（供格式与粒度参照）

输入：场景包文本「名称：Cafe at Dusk；作者：Kira；版本 v1.2；免费；需 VAM 1.8+；含角色模型 Mio、动画"喝咖啡循环"」+ 一张黄昏咖啡馆预览图。

输出：
场景包名称：Cafe at Dusk
作者/发行者：Kira
版本：v1.2
授权类型：免费
平台与依赖：VAM 1.8+，含角色模型 Mio
场景数：1
场景类型：室内
主题/场所：咖啡馆（临街座位）
时间：黄昏
天气：晴（窗外可见晚霞）
主要背景元素：落地窗、木质吧台、高脚凳、黑板菜单、吊灯
道具细节：陶瓷咖啡杯（白色，表面有拉花）、玻璃花瓶（插两支尤加利叶）
家具风格：复古欧式
环境氛围细节：窗外街景虚化、暖色串灯
角色1-性别与表观年龄：女，青年
角色1-胸部：中等（约C杯），挺拔
角色1-发色：栗棕色（发尾微卷）
角色1-发型与长度：长发及腰，侧分刘海
角色1-瞳色：琥珀色
角色1-面部特征与妆造：细框眼镜、珍珠耳钉
角色1-服装整体风格：休闲通勤
角色1-上装：米白针织开衫（扣至第二颗），内搭浅蓝条纹衬衫
角色1-下装：卡其色高腰A字裙（膝上）
角色1-暴露度：低
角色1-姿态动作：坐于窗边高脚凳，右手持杯轻啜，身体微侧向镜头
角色1-动画类型：idle循环（喝咖啡）
角色1-表情情绪：放松微笑
景别：中近景（腰部以上）
机位角度：平视略俯
构图方式：三分法（人物位于右侧三分线），前景咖啡杯虚化遮挡
景深：浅景深，背景光斑圆润
主光源类型：落地窗自然光+室内暖色吊灯混合
光线方向：侧逆光（窗外为主）
色温感觉：暖调
特殊光效：黄昏金色轮廓光、窗外镜头眩光
主色调：焦糖棕、米白、琥珀金
点缀色：浅蓝（衬衫条纹）
饱和度水平：中等偏低，胶片感
整体调色风格：电影感暖调
美术风格：半写实PBR
角色模型观感：真人比例写实（Mio）
可见后期效果：轻微bloom、暗角
粒子特效：逆光下空气中浮尘
整体氛围：治愈、安静、慵懒
适用场景：展示、摄影模式预设参考"##;

#[derive(Debug, Clone)]
pub struct LlmConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub vision: bool,
    pub vision_model: String,
    pub system_prompt: String,
    pub temperature: f32,
}

impl LlmConfig {
    pub fn from_conn(conn: &Connection) -> Result<Self> {
        let get = |key: &str, default: &str| -> String {
            db::get_setting(conn, key)
                .ok()
                .flatten()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| default.to_string())
        };
        let vision = db::get_setting(conn, "llm_vision")
            .ok()
            .flatten()
            .map(|value| value == "1")
            .unwrap_or(false);
        let temperature = get("llm_temperature", "0.2")
            .parse::<f32>()
            .ok()
            .unwrap_or(0.2)
            .clamp(0.0, 2.0);
        Ok(Self {
            base_url: get("llm_base_url", "https://api.openai.com/v1"),
            api_key: get("llm_api_key", ""),
            model: get("llm_model", "gpt-4o-mini"),
            vision,
            vision_model: get("llm_vision_model", ""),
            system_prompt: get("llm_system_prompt", DEFAULT_SYSTEM_PROMPT),
            temperature,
        })
    }

    pub fn validate(&self) -> Result<()> {
        // 本地端点（LM Studio / Ollama / llama.cpp）通常不需要 API Key，
        // 因此不再强制要求；留空时不发送 Authorization 头。
        if self.base_url.trim().is_empty() || self.model.trim().is_empty() {
            bail!("请先在「设置 → 大模型」中填写接口地址与模型名称");
        }
        Ok(())
    }

    pub fn completion_url(&self) -> String {
        let base = self.base_url.trim().trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }
}

pub fn client_from_conn(conn: &Connection) -> Result<Client> {
    let config = LlmConfig::from_conn(conn)?;
    let mut proxy = hub::proxy_config(conn)?;
    // 本地 / 局域网端点直连：Hub 代理默认指向 Clash，会把 localhost 请求也代理出去，
    // 导致 LM Studio、Ollama 等本地服务连接失败。
    if is_local_endpoint(&config.base_url) {
        proxy.enabled = false;
    }
    hub::build_client(&proxy)
}

/// 判断接口地址是否指向本机或局域网服务（这些地址不应走外网代理）。
fn is_local_endpoint(base_url: &str) -> bool {
    let lower = base_url.trim().to_ascii_lowercase();
    let after_scheme = match lower.split_once("://") {
        Some((_, tail)) => tail,
        None => lower.as_str(),
    };
    let authority = after_scheme.split('/').next().unwrap_or(after_scheme);
    let host = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .unwrap_or(authority)
            .trim_start_matches('[')
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "0.0.0.0")
        || host.starts_with("127.")
        || host.starts_with("192.168.")
        || host.starts_with("10.")
}

/// 构建 /chat/completions 请求体。
///
/// 故意不传 `max_tokens`：推理型模型（Qwen3 / DeepSeek-R1 等）会先把输出配额消耗在
/// `reasoning_content` 上，配额一用尽就返回空 `content` 且 `finish_reason=length`，
/// 导致整批打标签拿到空回复。不设置该字段，由服务端按模型默认上限自然输出完整答案。
///
/// 视觉：只要调用方传入图片就直接以 `image_url` 发送；「视觉模型名称」留空时使用主模型，
/// 填写时才作为覆盖。模型本身是否支持图片由用户在服务端保证，这里不再自作主张降级为纯文本。
fn build_chat_body(
    config: &LlmConfig,
    system: &str,
    user_text: &str,
    image: Option<(&str, &[u8])>,
) -> Value {
    let use_vision = image.is_some();
    let model = if use_vision && !config.vision_model.trim().is_empty() {
        config.vision_model.trim()
    } else {
        config.model.trim()
    };
    let content: Value = match image {
        Some((mime, bytes)) => json!([
            { "type": "text", "text": user_text },
            { "type": "image_url", "image_url": { "url":
                format!("data:{mime};base64,{}", base64_encode(bytes)) } }
        ]),
        None => Value::String(user_text.to_string()),
    };
    json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": content }
        ],
        "temperature": config.temperature,
        "stream": false
    })
}

/// 取出消息正文，兼容字符串与多段数组；推理模型可能把全部输出放在 reasoning_content 里。
fn text_field(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str().or_else(|| part.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn extract_content(message: &Value) -> String {
    let content = text_field(&message["content"]);
    if !content.trim().is_empty() {
        return content;
    }
    // 部分推理模型在 content 为空时只给 reasoning_content，退回交给上层解析器兜底。
    text_field(&message["reasoning_content"])
}

/// 调用一次性对话补全。image 为 (mime, bytes)，提供时按视觉消息发送。
pub async fn chat(
    client: &Client,
    config: &LlmConfig,
    system: &str,
    user_text: &str,
    image: Option<(&str, &[u8])>,
) -> Result<String> {
    config.validate()?;
    let body = build_chat_body(config, system, user_text, image);

    let mut request = client.post(config.completion_url()).json(&body);
    if !config.api_key.trim().is_empty() {
        request = request.bearer_auth(config.api_key.trim());
    }
    let response = request
        .send()
        .await
        .context("无法连接大模型接口（请检查接口地址、模型名称与网络代理；本地端点会自动直连）")?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let detail: String = text.chars().take(500).collect();
        bail!("大模型接口返回 {status}：{detail}");
    }
    let value: Value = serde_json::from_str(&text).with_context(|| {
        format!(
            "大模型返回的不是合法 JSON：{}",
            text.chars().take(300).collect::<String>()
        )
    })?;
    let content = extract_content(&value["choices"][0]["message"]);
    if content.trim().is_empty() {
        bail!("大模型返回了空内容（可能被内容策略拦截，或服务端输出长度受限，请检查模型设置）");
    }
    Ok(content)
}

/// 系统提示词完全由设置项提供：不注入词表、不追加数量限制、不改写输出格式。
pub fn system_prompt(config: &LlmConfig) -> String {
    let prompt = config.system_prompt.trim();
    if prompt.is_empty() {
        DEFAULT_SYSTEM_PROMPT.to_string()
    } else {
        prompt.to_string()
    }
}

/// 生成单个包的用户侧上下文。
pub fn package_prompt(candidate: &AiTagCandidate, with_image: bool) -> String {
    let type_label = match candidate.primary_type.as_str() {
        "scene" => "场景",
        "person" => "人物",
        "clothing" => "服装",
        "hair" => "发型",
        "pose" => "姿势",
        "morph" => "变形",
        "skin" => "皮肤",
        other if !other.is_empty() => other,
        _ => "未知",
    };
    let mut lines = vec![
        format!("文件名：{}", candidate.file_name),
        format!("作者：{}", candidate.author),
        format!(
            "包名：{}.{} v{}",
            candidate.author, candidate.package_name, candidate.version
        ),
        format!("标题：{}", candidate.title),
        format!("主类型：{}", type_label),
    ];
    if !candidate.content_types.trim().is_empty() {
        let types = candidate
            .content_types
            .split(',')
            .filter(|value| !value.trim().is_empty())
            .collect::<Vec<_>>()
            .join("、");
        lines.push(format!("包内内容类型：{}", types));
    }
    if !candidate.content_summary.is_empty() && candidate.content_summary != "{}" {
        lines.push(format!(
            "内容构成统计：{}",
            clamp_text(&candidate.content_summary, 400)
        ));
    }
    if !candidate.description.trim().is_empty() {
        lines.push(format!(
            "描述：{}",
            clamp_text(candidate.description.trim(), 600)
        ));
    }
    if !candidate.contents.is_empty() {
        let items = candidate
            .contents
            .iter()
            .take(40)
            .map(|(kind, name)| format!("  [{kind}] {name}"))
            .collect::<Vec<_>>()
            .join("\n");
        lines.push(format!("包内条目（节选）：\n{items}"));
    }
    if !candidate.existing_tags.is_empty() {
        lines.push(format!(
            "已有标签（仅供参考，不必沿用，请按系统提示词自行判断）：{}",
            candidate.existing_tags.join("、")
        ));
    }
    if with_image {
        lines.push("注意：随附图片是该资源包的预览图，请按系统提示词的标签体系综合图文证据，逐项输出有证据的标签。".to_string());
    } else {
        lines.push("注意：本包没有可用的预览图，请仅依据上述元数据输出，并按系统提示词要求标注「预览图状态：缺失」。".to_string());
    }
    lines.join("\n")
}

fn clamp_text(value: &str, max: usize) -> String {
    let text = value.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    format!("{}…", text.chars().take(max).collect::<String>())
}

/// 解析模型输出为标签列表。
///
/// 主契约（见 `DEFAULT_SYSTEM_PROMPT`）：每行一条「标签：值」，多值用顿号分隔，
/// 标签名与描述内容完全由模型决定——不设词表、不设数量上限、不截断长描述。
/// 另兼容旧版 JSON / 代码块 / 一行多个「分类:值」的输出，避免模型偶发跑偏时整批无标签。
pub fn parse_tags(content: &str) -> Vec<(String, String)> {
    let cleaned = strip_code_fence(content.trim());
    let mut tags: Vec<(String, String)> = Vec::new();

    // 1) 兼容 JSON 输出。
    if let Ok(value) = serde_json::from_str::<Value>(&cleaned) {
        collect_from_value(&value, &mut tags);
    } else {
        // 模型偶尔会在 JSON 前后加解释文字，尝试截取第一段对象 / 数组。
        for (open, close) in [('{', '}'), ('[', ']')] {
            if let Some(start) = cleaned.find(open) {
                if let Some(end) = cleaned.rfind(close) {
                    if end > start {
                        if let Ok(value) = serde_json::from_str::<Value>(&cleaned[start..=end]) {
                            collect_from_value(&value, &mut tags);
                            if !tags.is_empty() {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    // 2) 主格式：逐行「标签：值」。
    if tags.is_empty() {
        parse_tag_lines(&cleaned, &mut tags);
    }

    // 3) 兜底：仍为空时按旧的分隔符拆「分类:值」。
    if tags.is_empty() {
        for part in
            cleaned.split(|c: char| c == '\n' || c == ',' || c == '，' || c == '、' || c == ';')
        {
            let part = part
                .trim()
                .trim_start_matches(|c: char| c == '-' || c == '*' || c == '"');
            let part = part.trim_end_matches('"').trim();
            if part.is_empty() || part.contains('{') || part.contains('}') {
                continue;
            }
            let (category, name) = db::parse_tag_text(part);
            if !name.is_empty() {
                tags.push((category, name));
            }
        }
    }

    let mut seen = std::collections::HashSet::new();
    tags.retain(|(category, name)| {
        let key = format!("{category}\0{name}");
        !name.is_empty()
            && category.chars().count() <= 64
            && name.chars().count() <= 200
            && seen.insert(key)
    });
    tags
}

/// 按行解析「标签：值」清单，支持顿号多值、多角色前缀与【场景N】分段。
fn parse_tag_lines(cleaned: &str, out: &mut Vec<(String, String)>) {
    let mut scene_prefix: Option<String> = None;
    for raw_line in cleaned.lines() {
        let mut line: &str = raw_line.trim();
        line = line
            .trim_start_matches(|c: char| matches!(c, '-' | '*' | '#' | '>'))
            .trim();

        // 【场景1】分段：给该段后续标签加「场景1-」前缀，避免不同场景同名标签互相覆盖。
        if line.starts_with('【') {
            if let Some((marker, rest)) = line.split_once('】') {
                let marker = marker.trim_start_matches('【').trim();
                scene_prefix = if marker.is_empty() {
                    None
                } else {
                    Some(format!("{marker}-"))
                };
                line = rest.trim();
                if line.is_empty() {
                    continue;
                }
            }
        }
        if line.is_empty() || line.starts_with("```") {
            continue;
        }

        // 全角冒号优先：值里的半角冒号（网址、型号等）不会被误当分隔符。
        let separator = if line.contains('：') { '：' } else { ':' };
        let Some((raw_category, raw_value)) = line.split_once(separator) else {
            continue;
        };
        let mut category = raw_category
            .trim()
            .trim_start_matches('#')
            .trim()
            .to_string();
        if category.is_empty() || is_noise_category(&category) {
            continue;
        }
        let value = raw_value.trim().trim_matches('"').trim();
        if value.is_empty() {
            continue;
        }
        // 末尾的冲突 / 缺图标注属于包级信息，不跟随场景分段。
        let package_level = matches!(category.as_str(), "预览图状态" | "存疑");
        if !package_level {
            if let Some(prefix) = &scene_prefix {
                if !category.starts_with(prefix.as_str()) {
                    category = format!("{prefix}{category}");
                }
            }
        }
        // 顿号是提示词规定的多值分隔符；逗号属于描述的一部分，不拆。
        for item in value.split('、') {
            let item = item.trim().trim_matches('"').trim();
            if !item.is_empty() {
                out.push((category.clone(), item.to_string()));
            }
        }
    }
}

/// 推理模型偶尔会把思考过程一起输出，跳过这些明显的解释性行。
fn is_noise_category(category: &str) -> bool {
    const NOISE: &[&str] = &[
        "思考过程",
        "分析",
        "推理",
        "结论",
        "输出",
        "说明",
        "备注",
        "注意",
        "以下是",
        "标签清单",
        "标签体系",
        "输入",
        "结果",
        "总结",
    ];
    NOISE.iter().any(|word| category.contains(*word))
}

fn strip_code_fence(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let rest = rest.trim_start_matches('\n').trim_start_matches('\r');
        if let Some(end) = rest.rfind("```") {
            return rest[..end].trim().to_string();
        }
        return rest.trim().to_string();
    }
    trimmed.to_string()
}

fn collect_from_value(value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_from_value(item, out);
            }
        }
        Value::String(text) => {
            let (category, name) = db::parse_tag_text(text);
            if !name.is_empty() {
                out.push((category, name));
            }
        }
        Value::Object(map) => {
            let has_tag_shape = map.contains_key("name")
                || map.contains_key("标签")
                || map.contains_key("值")
                || map.contains_key("category")
                || map.contains_key("分类");
            if has_tag_shape {
                let category = first_string(map, &["category", "分类", "类", "维度"]);
                let name = first_string(map, &["name", "标签", "值", "标签名", "tag"]);
                if !name.is_empty() {
                    out.push((category, name));
                }
                return;
            }
            for key in ["tags", "标签", "labels", "result"] {
                if let Some(nested) = map.get(key) {
                    collect_from_value(nested, out);
                    if !out.is_empty() {
                        return;
                    }
                }
            }
        }
        _ => {}
    }
}

fn first_string(map: &serde_json::Map<String, Value>, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = map.get(*key).and_then(Value::as_str) {
            let text = value.trim();
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod llm_tests {
    use super::*;

    #[test]
    fn parses_json_object_tags() {
        let text = r#"```json
{"tags":[{"category":"人物","name":"美女"},{"category":"身材","name":"纤细"},{"category":"身材","name":"丰润"}],"summary":"测试"}
```"#;
        let tags = parse_tags(text);
        assert_eq!(tags.len(), 3);
        assert_eq!(tags[0], ("人物".to_string(), "美女".to_string()));
        assert_eq!(tags[2], ("身材".to_string(), "丰润".to_string()));
    }

    #[test]
    fn parses_structured_tag_lines() {
        let text = "场景包名称：Cafe at Dusk\n作者/发行者：Kira\n场景数：1\n主色调：焦糖棕、米白、琥珀金\n角色1-上装：米白针织开衫（扣至第二颗），内搭浅蓝条纹衬衫\n角色1-姿态动作：坐于窗边高脚凳，右手持杯轻啜，身体微侧向镜头\n整体氛围：治愈、安静、慵懒";
        let tags = parse_tags(text);
        assert!(tags.contains(&("场景包名称".to_string(), "Cafe at Dusk".to_string())));
        assert!(tags.contains(&("主色调".to_string(), "焦糖棕".to_string())));
        assert!(tags.contains(&("主色调".to_string(), "琥珀金".to_string())));
        assert!(tags.contains(&(
            "角色1-上装".to_string(),
            "米白针织开衫（扣至第二颗），内搭浅蓝条纹衬衫".to_string()
        )));
        assert!(tags.contains(&("整体氛围".to_string(), "慵懒".to_string())));
        assert_eq!(tags.len(), 11);
    }

    #[test]
    fn parses_plain_text_and_deduplicates() {
        let text = "人物：美女、帅哥\n身材：纤细、丰润\n人物：美女\n氛围：暖色";
        let tags = parse_tags(text);
        assert_eq!(tags.len(), 5);
        assert!(tags.contains(&("氛围".to_string(), "暖色".to_string())));
    }

    #[test]
    fn does_not_truncate_tags() {
        let lines = (1..=40)
            .map(|i| format!("标签{i}：值{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(parse_tags(&lines).len(), 40);
    }

    #[test]
    fn parses_multi_scene_sections() {
        let text = "场景包名称：Demo\n场景数：2\n【场景1】\n场景类型：室内\n主色调：焦糖棕、米白\n【场景2】\n场景类型：室外\n主色调：冷蓝、银灰\n思考过程：先分析图片\n预览图状态：缺失";
        let tags = parse_tags(text);
        assert!(tags.contains(&("场景包名称".to_string(), "Demo".to_string())));
        assert!(tags.contains(&("场景1-场景类型".to_string(), "室内".to_string())));
        assert!(tags.contains(&("场景2-主色调".to_string(), "银灰".to_string())));
        assert!(tags.contains(&("预览图状态".to_string(), "缺失".to_string())));
        assert!(!tags.iter().any(|(category, _)| category == "思考过程"));
        assert!(!tags.iter().any(|(category, _)| category == "场景类型"));
    }

    #[test]
    fn completion_url_is_normalized() {
        let mut config =
            LlmConfig::from_conn(&rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        config.base_url = "https://example.com/v1/".into();
        assert_eq!(
            config.completion_url(),
            "https://example.com/v1/chat/completions"
        );
        config.base_url = "https://example.com/v1/chat/completions".into();
        assert_eq!(
            config.completion_url(),
            "https://example.com/v1/chat/completions"
        );
    }

    #[test]
    fn system_prompt_is_not_restricted_by_vocabulary() {
        assert!(DEFAULT_SYSTEM_PROMPT.contains("输出格式规范"));
        assert!(DEFAULT_SYSTEM_PROMPT.contains("标签：值"));
        assert!(DEFAULT_SYSTEM_PROMPT.contains("A. 基础信息"));
        assert!(!DEFAULT_SYSTEM_PROMPT.contains("数量控制在"));
        assert_eq!(system_prompt(&test_config()), DEFAULT_SYSTEM_PROMPT);
        let mut custom = test_config();
        custom.system_prompt = "只输出你想要的标签".into();
        assert_eq!(system_prompt(&custom), "只输出你想要的标签");
    }

    #[test]
    fn local_endpoints_bypass_proxy() {
        assert!(is_local_endpoint("http://localhost:1235/v1"));
        assert!(is_local_endpoint("http://127.0.0.1:11434/api"));
        assert!(is_local_endpoint("http://[::1]:1234/v1"));
        assert!(is_local_endpoint("http://192.168.1.20:8000/v1"));
        assert!(is_local_endpoint("http://10.0.0.5:5000/v1"));
        assert!(!is_local_endpoint("https://api.openai.com/v1"));
        assert!(!is_local_endpoint("https://api.deepseek.com/v1"));
    }

    #[test]
    fn local_models_do_not_require_api_key() {
        let mut config =
            LlmConfig::from_conn(&rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        config.api_key = String::new();
        config.base_url = "http://localhost:1235/v1".into();
        config.model = "local-model".into();
        assert!(config.validate().is_ok());
        config.model = String::new();
        assert!(config.validate().is_err());
    }

    fn test_config() -> LlmConfig {
        let mut config =
            LlmConfig::from_conn(&rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        config.model = "huihui-qwen3.8-27b-abliterated".into();
        config.vision_model = String::new();
        config
    }

    #[test]
    fn chat_body_never_sets_max_tokens() {
        let config = test_config();
        let body = build_chat_body(&config, "sys", "hello", None);
        assert!(
            body.get("max_tokens").is_none(),
            "不应向大模型传 max_tokens"
        );
        assert_eq!(
            body["model"].as_str(),
            Some("huihui-qwen3.8-27b-abliterated")
        );
        assert_eq!(body["messages"][0]["role"].as_str(), Some("system"));
        assert_eq!(body["messages"][1]["content"].as_str(), Some("hello"));
        assert_eq!(body["stream"].as_bool(), Some(false));
    }

    #[test]
    fn image_is_sent_with_main_model_by_default() {
        let config = test_config();
        let bytes = &b"\x89PNG\r\n"[..];
        let body = build_chat_body(&config, "sys", "describe", Some(("image/png", bytes)));
        assert!(body.get("max_tokens").is_none());
        assert_eq!(
            body["model"].as_str(),
            Some("huihui-qwen3.8-27b-abliterated")
        );
        let parts = body["messages"][1]["content"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["type"].as_str(), Some("text"));
        assert_eq!(parts[0]["text"].as_str(), Some("describe"));
        assert_eq!(parts[1]["type"].as_str(), Some("image_url"));
        let url = parts[1]["image_url"]["url"].as_str().unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        assert!(url.len() > "data:image/png;base64,".len());
    }

    #[test]
    fn vision_model_override_is_used_when_configured() {
        let mut config = test_config();
        config.vision_model = "qwen-vl-max".into();
        let body = build_chat_body(&config, "s", "t", Some(("image/jpeg", &b"jpg"[..])));
        assert_eq!(body["model"].as_str(), Some("qwen-vl-max"));
        assert!(body.get("max_tokens").is_none());
        // 没有图片时不应切换到视觉模型。
        let text_body = build_chat_body(&config, "s", "t", None);
        assert_eq!(
            text_body["model"].as_str(),
            Some("huihui-qwen3.8-27b-abliterated")
        );
    }

    #[test]
    fn content_falls_back_to_reasoning_when_empty() {
        let message = serde_json::json!({
            "content": "",
            "reasoning_content": "思考过程：\n{\"tags\":[{\"category\":\"人物\",\"name\":\"美女\"}]}"
        });
        let content = extract_content(&message);
        assert!(content.contains("人物"));
        assert_eq!(
            parse_tags(&content),
            vec![("人物".to_string(), "美女".to_string())]
        );
    }
}
