export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  const digits = value >= 100 || index === 0 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toFixed(digits)} ${units[index]}`;
}

export function formatDate(value: string | null | undefined): string {
  if (!value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return new Intl.DateTimeFormat("zh-CN", {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  }).format(date);
}

export function formatTimestamp(seconds: number): string {
  if (!seconds) return "—";
  return formatDate(new Date(seconds * 1000).toISOString());
}

export const TYPE_LABELS: Record<string, string> = {
  scene: "场景",
  clothing: "服装",
  hair: "头发",
  pose: "姿势",
  morph: "变形",
  skin: "皮肤",
  plugin: "插件",
  asset: "资产",
  preset: "预设",
  audio: "音频",
  texture: "贴图",
  person: "人物",
  custom: "自定义",
  atom: "Atom",
  other: "其他",
};

export function typeLabel(type: string): string {
  return TYPE_LABELS[type] ?? type;
}

export const TYPE_OPTIONS = [
  { value: "", label: "类型" },
  { value: "scene", label: "场景" },
  { value: "person", label: "人物" },
  { value: "clothing", label: "服装" },
  { value: "hair", label: "头发" },
  { value: "pose", label: "姿势" },
  { value: "morph", label: "变形" },
  { value: "skin", label: "皮肤" },
  { value: "plugin", label: "插件" },
  { value: "asset", label: "资产" },
  { value: "preset", label: "预设" },
  { value: "audio", label: "音频" },
  { value: "texture", label: "贴图" },
  { value: "other", label: "其他" },
];

export const DEP_OPTIONS = [
  { value: "", label: "全部依赖" },
  { value: "missing", label: "缺失依赖" },
  { value: "complete", label: "依赖完整" },
  { value: "reverse", label: "被其他包依赖" },
];

export function statusLabel(status: string): string {
  switch (status) {
    case "ok":
      return "正常";
    case "disabled":
      return "已禁用";
    case "corrupt":
      return "损坏";
    case "missing":
      return "已删除";
    case "trashed":
      return "垃圾箱";
    default:
      return status;
  }
}

/** 服装标签展示：其它组保留英文并附中文注释，内置局部/种类标签直接显示中文。 */
export function clothingTagText(
  tag: { name: string; label: string; group: string },
  withEnglish: boolean,
): string {
  if (tag.group === "body" || tag.group === "type") return tag.label;
  const isEnglish = /^[\x20-\x7e]+$/.test(tag.name);
  if (withEnglish && isEnglish && tag.label !== tag.name) {
    return `${tag.name}（${tag.label}）`;
  }
  return tag.label || tag.name;
}
