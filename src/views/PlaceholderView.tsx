import { Icon } from "../components/Icon";

interface PlaceholderViewProps {
  onNavigate: (page: "library" | "settings") => void;
}

const DATA = {
  title: "按需启动",
  eyebrow: "二期功能",
  lead: "在启动游戏前只链接当前场景需要的包，减少加载时间；退出后恢复原状。",
  features: [
    "为每个场景生成最小包集合",
    "使用符号链接或硬链接按需启用包",
    "启动前预览将启用/停用的文件",
    "退出后自动恢复，异常退出可手动还原",
  ],
  action: "查看资源库",
  page: "library" as const,
};

export function PlaceholderView({ onNavigate }: PlaceholderViewProps) {
  const data = DATA;
  return (
    <div className="placeholder-view">
      <div className="page-head">
        <div>
          <span className="eyebrow">{data.eyebrow}</span>
          <h1>{data.title}</h1>
          <p>{data.lead}</p>
        </div>
      </div>
      <div className="placeholder-card">
        <div className="placeholder-art">
          <Icon name="bolt" size={42} />
        </div>
        <div className="placeholder-body">
          <h3>规划中的能力</h3>
          <ul>
            {data.features.map((feature) => (
              <li key={feature}>
                <Icon name="check" size={14} />
                {feature}
              </li>
            ))}
          </ul>
          <div className="placeholder-actions">
            <button type="button" className="btn primary" onClick={() => onNavigate(data.page)}>
              {data.action}
            </button>
            <button type="button" className="btn ghost" onClick={() => onNavigate("settings")}>
              返回设置
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
