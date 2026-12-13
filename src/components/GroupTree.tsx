import { useMemo, useState, type ReactNode } from "react";

import { Icon } from "./Icon";
import type { PackageGroup } from "../types";

interface GroupTreeProps {
  groups: PackageGroup[];
  /** 单选时当前选中的分组 */
  selectedId?: string | null;
  /** 需要高亮为已选择状态的分组集合 */
  activeIds?: Set<string>;
  /** 行右侧自定义内容，默认显示包数量 */
  renderRight?: (group: PackageGroup) => ReactNode;
  onSelect?: (group: PackageGroup) => void;
  className?: string;
}

export function GroupTree({
  groups,
  selectedId,
  activeIds,
  renderRight,
  onSelect,
  className,
}: GroupTreeProps) {
  const childrenByParent = useMemo(() => {
    const map = new Map<string | null, PackageGroup[]>();
    for (const group of groups) {
      const key = group.parentId ?? null;
      const list = map.get(key);
      if (list) list.push(group);
      else map.set(key, [group]);
    }
    return map;
  }, [groups]);

  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());

  function toggle(groupId: string) {
    setCollapsed((previous) => {
      const next = new Set(previous);
      if (next.has(groupId)) next.delete(groupId);
      else next.add(groupId);
      return next;
    });
  }

  function renderNode(group: PackageGroup): ReactNode {
    const children = childrenByParent.get(group.id) ?? [];
    const isCollapsed = collapsed.has(group.id);
    const active = selectedId === group.id || Boolean(activeIds?.has(group.id));
    return (
      <div key={group.id} className="group-tree-node">
        <div
          className={`group-tree-row ${active ? "active" : ""} ${onSelect ? "clickable" : ""}`}
          style={{ paddingLeft: 4 + group.depth * 16 }}
          role={onSelect ? "button" : undefined}
          tabIndex={onSelect ? 0 : undefined}
          onClick={onSelect ? () => onSelect(group) : undefined}
          onKeyDown={
            onSelect
              ? (event) => {
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault();
                    onSelect(group);
                  }
                }
              : undefined
          }
        >
          {children.length > 0 ? (
            <button
              type="button"
              className="group-tree-toggle"
              onClick={(event) => {
                event.stopPropagation();
                toggle(group.id);
              }}
              aria-label={isCollapsed ? "展开子分组" : "收起子分组"}
            >
              <Icon name={isCollapsed ? "chevron-right" : "chevron-down"} size={14} />
            </button>
          ) : (
            <span className="group-tree-toggle" />
          )}
          <Icon name="folder" size={15} className="group-tree-icon" />
          <span className="group-tree-name" title={group.name}>
            {group.name}
          </span>
          {renderRight ? (
            renderRight(group)
          ) : (
            <span className="group-tree-count" title="本分组的包数量（不含子分组）">
              {group.directCount}
            </span>
          )}
        </div>
        {!isCollapsed && children.map(renderNode)}
      </div>
    );
  }

  return (
    <div className={`group-tree-box ${className ?? ""}`}>
      {(childrenByParent.get(null) ?? []).map(renderNode)}
    </div>
  );
}
