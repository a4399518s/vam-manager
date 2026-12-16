import type { Page } from "../types";
import { Icon } from "./Icon";

interface SidebarProps {
  page: Page;
  onNavigate: (page: Page) => void;
  version: string;
}

const navItems: Array<{ page: Page; label: string; icon: string; later?: boolean }> = [
  { page: "home", label: "开始", icon: "home" },
  { page: "library", label: "资源库", icon: "library" },
  { page: "characters", label: "人物", icon: "user" },
  { page: "clothing", label: "服装", icon: "shirt" },
  { page: "groups", label: "分组", icon: "package" },
  { page: "tags", label: "标签", icon: "tag" },
  { page: "hub", label: "Hub 商店", icon: "download" },
  { page: "ondemand", label: "按需启动", icon: "bolt" },
  { page: "tasks", label: "任务", icon: "list" },
  { page: "trash", label: "垃圾箱", icon: "trash" },
  { page: "settings", label: "设置", icon: "settings" },
];

export function Sidebar({ page, onNavigate, version }: SidebarProps) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="brand-mark">
          <span>V</span>
        </div>
        <div className="brand-text">
          <strong>VaM Manager</strong>
          <span>本地资源管理器</span>
        </div>
      </div>

      <nav className="nav">
        {navItems.map((item) => (
          <button
            key={item.page}
            type="button"
            className={`nav-item ${page === item.page ? "active" : ""}`}
            onClick={() => onNavigate(item.page)}
          >
            <Icon name={item.icon} size={19} />
            <span>{item.label}</span>
            {item.later && <em className="nav-tag">二期</em>}
          </button>
        ))}
      </nav>

      <div className="sidebar-footer">
        <div className="offline-pill">
          <span className="pulse-dot live" />
          本地优先 · Hub 在线
        </div>
        <span className="version">v{version}</span>
      </div>
    </aside>
  );
}
