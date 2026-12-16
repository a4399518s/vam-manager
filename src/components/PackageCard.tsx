import { memo, useEffect, useRef, useState } from "react";

import type { PackageSummary } from "../types";
import { cachedThumbnail, loadThumbnail } from "../thumbnails";
import { formatBytes, formatDate, statusLabel, typeLabel } from "../utils";
import { Icon } from "./Icon";

interface PackageCardProps {
  pkg: PackageSummary;
  onOpen: (packageId: number) => void;
  onMenu?: (pkg: PackageSummary, x: number, y: number) => void;
  selecting?: boolean;
  selected?: boolean;
  onToggleSelect?: (pkg: PackageSummary, shiftKey: boolean) => void;
}

const TYPE_ICONS: Record<string, string> = {
  scene: "image",
  clothing: "package",
  hair: "package",
  pose: "package",
  plugin: "bolt",
  preset: "preset",
  audio: "play",
  other: "package",
};

export const PackageCard = memo(function PackageCard({
  pkg,
  onOpen,
  onMenu,
  selecting = false,
  selected = false,
  onToggleSelect,
}: PackageCardProps) {
  const cardRef = useRef<HTMLButtonElement>(null);
  const [thumb, setThumb] = useState<string | null>(() => cachedThumbnail(pkg.id));
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    setThumb(cachedThumbnail(pkg.id));
  }, [pkg.id]);

  useEffect(() => {
    const node = cardRef.current;
    if (!node || thumb) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setVisible(true);
          observer.disconnect();
        }
      },
      { rootMargin: "240px" },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [thumb, pkg.id]);

  useEffect(() => {
    if (!visible || thumb) return;
    let alive = true;
    loadThumbnail(pkg.id).then((url) => {
      if (alive) setThumb(url);
    });
    return () => {
      alive = false;
    };
  }, [visible, thumb, pkg.id]);

  const isMissing = pkg.status === "missing";
  const isDamaged = pkg.status === "corrupt";
  const name = pkg.title || pkg.packageName || pkg.fileName;
  // 只有人物包和场景包需要在缩略图右上角标注来源。
  const origin =
    pkg.primaryType === "person" ? "person" : pkg.primaryType === "scene" ? "scene" : null;

  return (
    <button
      ref={cardRef}
      type="button"
      className={`package-card ${isMissing ? "is-missing" : ""} ${selected ? "is-selected" : ""}`}
      aria-pressed={selecting ? selected : undefined}
      draggable={false}
      onDragStart={(event) => event.preventDefault()}
      onClick={(event) => {
        if (selecting && onToggleSelect) {
          onToggleSelect(pkg, event.shiftKey);
          return;
        }
        onOpen(pkg.id);
      }}
      onContextMenu={(event) => {
        if (!onMenu) return;
        event.preventDefault();
        onMenu(pkg, event.clientX, event.clientY);
      }}
      title={pkg.fileName}
    >
      <div className="card-thumb">
        {thumb ? (
          <img src={thumb} alt="" loading="lazy" className="privacy-blur" draggable={false} />
        ) : (
          <div className={`thumb-fallback type-${pkg.primaryType || "other"}`}>
            <Icon name={TYPE_ICONS[pkg.primaryType] ?? "package"} size={30} />
          </div>
        )}
        {selecting ? (
          <span className={`select-check ${selected ? "on" : ""}`}>
            {selected && <Icon name="check" size={12} />}
          </span>
        ) : (
          <span className={`type-badge type-${pkg.primaryType || "other"}`}>
            {typeLabel(pkg.primaryType || "other")}
          </span>
        )}
        {origin && (
          <span className={`origin-badge origin-${origin}`}>
            {origin === "scene" ? "场景" : "人物"}
          </span>
        )}
        {pkg.status !== "ok" && (
          <span className={`status-badge status-${pkg.status}`}>{statusLabel(pkg.status)}</span>
        )}
        {pkg.missingDependencyCount > 0 && pkg.status !== "missing" && (
          <span className="dep-badge" title={`${pkg.missingDependencyCount} 个依赖缺失`}>
            <Icon name="alert" size={12} />
            {pkg.missingDependencyCount}
          </span>
        )}
      </div>
      <div className="card-body">
        <div className="card-title">{name}</div>
        <div className="card-meta">
          <span className="card-author">{pkg.author || "未知作者"}</span>
          <span>v{pkg.version || "?"}</span>
          <span>{formatBytes(pkg.sizeBytes)}</span>
          <span className="card-added" title="入库时间">{formatDate(pkg.firstSeenAt)}</span>
        </div>
        {pkg.tags && pkg.tags.length > 0 && (
          <div className="card-tags">
            {pkg.tags.slice(0, 3).map((tag) => (
              <span
                key={tag.id}
                className={`card-tag ${tag.source === "ai" ? "from-ai" : ""}`}
                style={tag.color ? { borderColor: tag.color, color: tag.color } : undefined}
                title={tag.category ? `${tag.category}:${tag.name}` : tag.name}
              >
                {tag.category ? `${tag.category}:` : ""}{tag.name}
              </span>
            ))}
            {pkg.tags.length > 3 && <span className="card-tag more">+{pkg.tags.length - 3}</span>}
          </div>
        )}
      </div>
      {isDamaged && (
        <div className="card-flag">
          <Icon name="alert" size={13} /> 压缩包无法解析
        </div>
      )}
    </button>
  );
});
