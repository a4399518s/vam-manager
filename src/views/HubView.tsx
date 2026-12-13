import { useCallback, useEffect, useRef, useState } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";

import { api } from "../api";
import { Icon } from "../components/Icon";
import type {
  Bootstrap,
  HubDetail,
  HubInstallProgress,
  HubMeta,
  HubResource,
  HubSearchResult,
} from "../types";

interface HubViewProps {
  boot: Bootstrap;
  hubProgress: HubInstallProgress | null;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

type Mode = "browse" | "wishlist";

const imageCache = new Map<string, string>();

function HubImage({
  url,
  className,
  onFail,
}: {
  url: string;
  className?: string;
  onFail?: () => void;
}) {
  const [src, setSrc] = useState<string | null>(() => imageCache.get(url) ?? null);

  useEffect(() => {
    let alive = true;
    setSrc(imageCache.get(url) ?? null);
    api
      .hubImage(url)
      .then((path) => {
        const local = convertFileSrc(path);
        imageCache.set(url, local);
        if (alive) setSrc(local);
      })
      .catch(() => {
        // 缓存失败时回退到 Hub 直链。
        if (alive) setSrc(url);
      });
    return () => {
      alive = false;
    };
  }, [url]);

  if (!src) return null;
  return (
    <img
      src={src}
      alt=""
      loading="lazy"
      className={className}
      onError={() => {
        setSrc(null);
        onFail?.();
      }}
    />
  );
}

function formatBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return "";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value >= 100 || unit === 0 ? 0 : 1)} ${units[unit]}`;
}

function HubCard({
  resource,
  onOpen,
  trailing,
}: {
  resource: HubResource;
  onOpen: () => void;
  trailing?: React.ReactNode;
}) {
  const [imgFailed, setImgFailed] = useState(false);
  return (
    <div className="package-card hub-card" onClick={onOpen} role="button">
      <div className="card-thumb">
        {resource.imageUrl && !imgFailed ? (
          <HubImage url={resource.imageUrl} onFail={() => setImgFailed(true)} />
        ) : (
          <div className="thumb-fallback">
            <Icon name="image" size={26} />
          </div>
        )}
        {resource.type && (
          <span className={`type-badge type-${hubTypeClass(resource.type)}`}>{resource.type}</span>
        )}
      </div>
      <div className="card-body">
        <strong title={resource.title}>{resource.title || "（无标题）"}</strong>
        <span className="muted small">{resource.username ?? "未知作者"}</span>
        <div className="hub-card-meta">
          {resource.category && (
            <em className={`pill ${resource.category === "Free" ? "" : "paid-pill"}`}>
              {resource.category}
            </em>
          )}
          {(resource.downloadCount ?? "0") !== "0" && (
            <span className="muted small">↓ {Number(resource.downloadCount).toLocaleString("zh-CN")}</span>
          )}
          {typeof resource.dependencyCount === "number" && resource.dependencyCount > 0 && (
            <span className="muted small">{resource.dependencyCount} 依赖</span>
          )}
        </div>
      </div>
      {trailing}
    </div>
  );
}

function hubTypeClass(type: string): string {
  const key = type.toLowerCase();
  if (key.includes("scene")) return "scene";
  if (key.includes("cloth") || key.includes("outfit")) return "clothing";
  if (key.includes("hair")) return "hair";
  if (key.includes("pose")) return "pose";
  if (key.includes("morph") || key.includes("skin")) return "morph";
  if (key.includes("plugin") || key.includes("script")) return "plugin";
  if (key.includes("look") || key.includes("person")) return "preset";
  return "other";
}

export function HubView({ boot, hubProgress, onToast }: HubViewProps) {
  const [mode, setMode] = useState<Mode>("browse");
  const [meta, setMeta] = useState<HubMeta | null>(null);
  const [searchInput, setSearchInput] = useState("");
  const [query, setQuery] = useState({ search: "", type: "", sort: "" });
  const [page, setPage] = useState(1);
  const [result, setResult] = useState<HubSearchResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [wishlist, setWishlist] = useState<HubResource[]>([]);
  const [wishlistLoading, setWishlistLoading] = useState(false);
  const [wishlistedIds, setWishlistedIds] = useState<Set<string>>(new Set());

  const [detail, setDetail] = useState<HubDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [installing, setInstalling] = useState(false);
  const requestSeq = useRef(0);

  // 元数据（类型 / 排序选项）。失败不阻塞浏览。
  useEffect(() => {
    api
      .hubMeta()
      .then(setMeta)
      .catch((error) => onToast(`Hub 分类加载失败：${String(error)}（可在设置中检查代理）`, "error"));
  }, [onToast]);

  // 收藏夹列表。
  const refreshWishlist = useCallback(() => {
    setWishlistLoading(true);
    api
      .hubWishlistList()
      .then((list) => {
        setWishlist(list);
        setWishlistedIds(new Set(list.map((r) => r.resourceId)));
      })
      .catch((error) => onToast(String(error), "error"))
      .finally(() => setWishlistLoading(false));
  }, [onToast]);

  useEffect(() => {
    refreshWishlist();
  }, [refreshWishlist]);

  // 搜索（防抖）。
  useEffect(() => {
    if (mode !== "browse") return;
    const timer = window.setTimeout(() => setQuery((prev) => ({ ...prev, search: searchInput.trim() })), 350);
    return () => window.clearTimeout(timer);
  }, [searchInput, mode]);

  useEffect(() => {
    if (mode !== "browse") return;
    const seq = ++requestSeq.current;
    setLoading(true);
    setLoadError(null);
    api
      .hubSearch({ search: query.search || undefined, type: query.type || undefined, sort: query.sort || undefined, page })
      .then((data) => {
        if (seq !== requestSeq.current) return;
        setResult(data);
      })
      .catch((error) => {
        if (seq !== requestSeq.current) return;
        setLoadError(String(error));
      })
      .finally(() => {
        if (seq === requestSeq.current) setLoading(false);
      });
  }, [mode, query, page]);

  const openDetail = useCallback(
    async (resource: HubResource) => {
      setDetailLoading(true);
      setDetail(null);
      try {
        const data = await api.hubDetail(resource.resourceId);
        setDetail(data);
      } catch (error) {
        onToast(`获取详情失败：${String(error)}`, "error");
      } finally {
        setDetailLoading(false);
      }
    },
    [onToast],
  );

  const toggleWishlist = useCallback(
    async (resource: HubResource) => {
      try {
        if (wishlistedIds.has(resource.resourceId)) {
          await api.hubWishlistRemove(resource.resourceId);
          onToast("已从收藏夹移除", "info");
        } else {
          await api.hubWishlistAdd(resource);
          onToast("已加入收藏夹（离线可查）", "success");
        }
        refreshWishlist();
      } catch (error) {
        onToast(String(error), "error");
      }
    },
    [onToast, refreshWishlist, wishlistedIds],
  );

  const handleInstall = useCallback(
    async (resource: HubResource) => {
      if (!boot.currentGameId) {
        onToast("请先添加并选择游戏本体", "error");
        return;
      }
      setInstalling(true);
      try {
        const plan = await api.hubInstall(boot.currentGameId, resource.resourceId);
        if (plan.totalFiles === 0 && !hubProgress) {
          onToast("没有需要下载的包：本地已包含该资源及其依赖", "info");
        } else if (plan.unresolved.length > 0) {
          onToast(`${plan.unresolved.length} 个依赖无法解析，其余照常下载`, "error");
        }
      } catch (error) {
        setInstalling(false);
        onToast(String(error), "error");
      }
    },
    [boot.currentGameId, hubProgress, onToast],
  );

  const handleCancelInstall = useCallback(async () => {
    try {
      await api.hubCancelInstall();
      onToast("正在取消安装…", "info");
    } catch (error) {
      onToast(String(error), "error");
    }
  }, [onToast]);

  const totalPages = result?.totalPages ?? 0;
  const busy = hubProgress !== null || installing;

  return (
    <div className="hub-view">
      <div className="page-head">
        <div>
          <span className="eyebrow">VaM Hub</span>
          <h1>Hub 商店</h1>
          <p>搜索并安装 VaM Hub 资源，自动解析依赖；下载走当前代理设置。</p>
        </div>
      </div>

      {hubProgress && (
        <div className="scan-dock hub-install-dock">
          <div className="scan-dock-head">
            <span className="pulse-dot live" />
            <strong>{hubProgress.title}</strong>
            <span className="scan-count">
              文件 {Math.min(hubProgress.doneFiles + hubProgress.failedFiles, hubProgress.totalFiles)} /{" "}
              {hubProgress.totalFiles}
              {hubProgress.bytesTotal > 0 && ` · ${formatBytes(hubProgress.bytesDone)} / ${formatBytes(hubProgress.bytesTotal)}`}
            </span>
            <button type="button" className="icon-btn" onClick={handleCancelInstall} title="取消安装">
              <Icon name="close" size={15} />
            </button>
          </div>
          <div className="scan-bar">
            <span
              style={{
                width: `${hubProgress.totalFiles > 0 ? Math.min(100, ((hubProgress.doneFiles + hubProgress.failedFiles) / hubProgress.totalFiles) * 100) : 8}%`,
              }}
            />
          </div>
          {hubProgress.currentFile && (
            <div className="scan-current mono" title={hubProgress.currentFile}>
              {hubProgress.currentFile}
            </div>
          )}
        </div>
      )}

      <div className="filter-bar hub-toolbar">
        <div className="search-field">
          <Icon name="search" size={15} />
          <input
            value={searchInput}
            placeholder="搜索标题 / 作者 / 标签…"
            onChange={(event) => {
              setSearchInput(event.target.value);
              setPage(1);
            }}
            disabled={mode === "wishlist"}
          />
        </div>
        {mode === "browse" && (
          <>
            <select value={query.type} onChange={(e) => setQuery((p) => ({ ...p, type: e.target.value }))}>
              <option value="">全部类型</option>
              {(meta?.types ?? []).map((t) => (
                <option key={t} value={t}>
                  {t}
                </option>
              ))}
            </select>
            <select value={query.sort} onChange={(e) => setQuery((p) => ({ ...p, sort: e.target.value }))}>
              <option value="">默认排序</option>
              {(meta?.sorts ?? []).map((s) => (
                <option key={s} value={s}>
                  {s}
                </option>
              ))}
            </select>
          </>
        )}
        <div className="segmented hub-mode">
          <button type="button" className={mode === "browse" ? "active" : ""} onClick={() => setMode("browse")}>
            浏览
          </button>
          <button type="button" className={mode === "wishlist" ? "active" : ""} onClick={() => setMode("wishlist")}>
            收藏夹{wishlistedIds.size > 0 && ` ${wishlistedIds.size}`}
          </button>
        </div>
      </div>

      {mode === "browse" && result && (
        <div className="hub-pager">
          <span className="muted small">
            共 {result.totalFound.toLocaleString("zh-CN")} 个结果{totalPages > 0 && ` · ${page} / ${totalPages}`}
          </span>
          <div className="setting-actions">
            <button type="button" className="btn subtle sm" disabled={page <= 1 || loading} onClick={() => setPage((p) => Math.max(1, p - 1))}>
              上一页
            </button>
            <button type="button" className="btn subtle sm" disabled={page >= totalPages || loading} onClick={() => setPage((p) => p + 1)}>
              下一页
            </button>
          </div>
        </div>
      )}

      {mode === "browse" ? (
        <>
          {loading && !result && <div className="dir-loading">正在连接 Hub…</div>}
          {loadError && result === null && (
            <div className="empty-state">
              <Icon name="alert" size={30} />
              <h3>无法访问 Hub</h3>
              <p>{loadError}</p>
              <p className="muted small">请确认网络可用，或在「设置 → 网络代理」中检查代理配置。</p>
            </div>
          )}
          {result && result.resources.length === 0 && !loading && (
            <div className="empty-state compact">
              <h3>没有匹配的资源</h3>
              <p>试试更换关键词或清除类型筛选。</p>
            </div>
          )}
          {result && result.resources.length > 0 && (
            <div className="package-grid">
              {result.resources.map((resource) => (
                <HubCard key={resource.resourceId || resource.packageId} resource={resource} onOpen={() => openDetail(resource)} />
              ))}
            </div>
          )}
        </>
      ) : (
        <>
          {wishlistLoading && wishlist.length === 0 && <div className="dir-loading">正在读取收藏夹…</div>}
          {!wishlistLoading && wishlist.length === 0 && (
            <div className="empty-state compact">
              <h3>收藏夹是空的</h3>
              <p>在资源详情里点「收藏」，即可离线保存 Hub 快照。</p>
            </div>
          )}
          {wishlist.length > 0 && (
            <>
              <div className="hub-pager">
                <span className="muted small">{wishlist.length} 个已收藏资源</span>
                <button type="button" className="btn danger ghost sm" onClick={async () => { await api.hubWishlistClear(); refreshWishlist(); onToast("收藏夹已清空", "info"); }}>
                  清空收藏夹
                </button>
              </div>
              <div className="package-grid">
                {wishlist.map((resource) => (
                  <HubCard
                    key={resource.resourceId}
                    resource={resource}
                    onOpen={() => openDetail(resource)}
                    trailing={
                      <button
                        type="button"
                        className="icon-btn hub-remove"
                        title="从收藏夹移除"
                        onClick={(event) => {
                          event.stopPropagation();
                          void toggleWishlist(resource);
                        }}
                      >
                        <Icon name="close" size={14} />
                      </button>
                    }
                  />
                ))}
              </div>
            </>
          )}
        </>
      )}

      {(detail || detailLoading) && (
        <>
          <div className="drawer-backdrop" onClick={() => setDetail(null)} />
          <aside className="drawer hub-drawer">
            {detailLoading ? (
              <div className="drawer-loading">正在获取资源详情…</div>
            ) : detail ? (
              <>
                <div className="drawer-head">
                  <h3>资源详情</h3>
                  <button type="button" className="icon-btn" onClick={() => setDetail(null)}>
                    <Icon name="close" size={16} />
                  </button>
                </div>
                <div className="drawer-body">
                  <div className="drawer-hero">
                    {detail.imageUrl ? (
                      <HubImage url={detail.imageUrl} className="hub-detail-img" />
                    ) : null}
                    <div className="drawer-title">
                      <h2>{detail.title}</h2>
                      <span className="muted">{detail.username ?? "未知作者"}</span>
                      {detail.tagLine && <p className="small muted">{detail.tagLine}</p>}
                    </div>
                  </div>

                  <div className="drawer-section">
                    <div className="info-grid">
                      <div>
                        <dt>类型</dt>
                        <dd>{detail.type ?? "—"}</dd>
                      </div>
                      <div>
                        <dt>许可</dt>
                        <dd>{detail.category ?? "—"}</dd>
                      </div>
                      <div>
                        <dt>下载量</dt>
                        <dd>{Number(detail.downloadCount ?? 0).toLocaleString("zh-CN")}</dd>
                      </div>
                      <div>
                        <dt>版本</dt>
                        <dd>{detail.versionString ?? "—"}</dd>
                      </div>
                    </div>
                    {detail.tags && (
                      <div className="chip-row">
                        {detail.tags.split(",").map((tag) => tag.trim()).filter(Boolean).slice(0, 12).map((tag) => (
                          <span key={tag} className="chip">{tag}</span>
                        ))}
                      </div>
                    )}
                  </div>

                  {detail.dependencies.length > 0 && (
                    <div className="drawer-section">
                      <h4>依赖（{detail.dependencies.length}）</h4>
                      <ul className="hub-dep-list">
                        {detail.dependencies.map((dep) => (
                          <li key={dep.depRef}>
                            <span className="mono small" title={dep.depRef}>{dep.packageName}</span>
                            {dep.latestVersion && <em className="muted small">v{dep.latestVersion}</em>}
                            {dep.locallyInstalled ? (
                              <span className="status-badge status-ok inline"><Icon name="check" size={11} /> 已安装</span>
                            ) : dep.downloadUrl || dep.latestVersion ? (
                              <span className="status-badge hub-dep-missing inline">将下载{dep.fileSize ? ` ${formatBytes(dep.fileSize)}` : ""}</span>
                            ) : (
                              <span className="status-badge status-corrupt inline">无法解析</span>
                            )}
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}

                  {(detail.promotionalLink || detail.externalUrl) && (
                    <div className="drawer-section drawer-actions">
                      {detail.promotionalLink && (
                        <a className="btn ghost sm" href={detail.promotionalLink} target="_blank" rel="noreferrer">
                          <Icon name="external" size={14} /> 作者主页
                        </a>
                      )}
                    </div>
                  )}

                  <div className="drawer-section drawer-actions hub-detail-actions">
                    <button
                      type="button"
                      className={`btn ${wishlistedIds.has(detail.resourceId) ? "subtle" : "ghost"}`}
                      onClick={() => void toggleWishlist(detail)}
                    >
                      {wishlistedIds.has(detail.resourceId) ? "已收藏 ✓" : "加入收藏"}
                    </button>
                    <button
                      type="button"
                      className="btn primary"
                      disabled={busy}
                      onClick={() => void handleInstall(detail)}
                    >
                      <Icon name="download" size={15} />
                      {installing || hubProgress ? "安装中…" : "安装（含依赖）"}
                    </button>
                  </div>
                </div>
              </>
            ) : null}
          </aside>
        </>
      )}
    </div>
  );
}
