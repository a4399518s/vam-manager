import { useCallback, useEffect, useMemo, useState } from "react";

import { api } from "../api";
import { CharacterDrawer } from "../components/CharacterDrawer";
import { DetailsDrawer } from "../components/DetailsDrawer";
import { Icon } from "../components/Icon";
import { Modal } from "../components/Modal";
import { PackageCard } from "../components/PackageCard";
import type { Bootstrap, PackageSummary, Tag, TagInput } from "../types";

const TAG_COLORS = [
  "",
  "#d9708f",
  "#7c6cf0",
  "#2f9e9a",
  "#d9903d",
  "#4b83e0",
  "#b45b5b",
  "#6b9a45",
];

interface TagsViewProps {
  boot: Bootstrap;
  onToast: (message: string, kind?: "info" | "success" | "error") => void;
}

type Editor =
  | { kind: "create" }
  | { kind: "edit"; tag: Tag }
  | null;

export function TagsView({ boot, onToast }: TagsViewProps) {
  const gameId = boot.currentGameId ?? "";
  const [overview, setOverview] = useState<{
    tags: Tag[];
    totalPackages: number;
    taggedPackages: number;
    untaggedPackages: number;
    aiTaggedPackages: number;
  } | null>(null);
  const [loading, setLoading] = useState(true);
  const [search, setSearch] = useState("");
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [packages, setPackages] = useState<PackageSummary[]>([]);
  const [packagesLoading, setPackagesLoading] = useState(false);
  const [editor, setEditor] = useState<Editor>(null);
  const [formCategory, setFormCategory] = useState("");
  const [formName, setFormName] = useState("");
  const [formColor, setFormColor] = useState("");
  const [deleting, setDeleting] = useState<Tag | null>(null);
  const [busy, setBusy] = useState(false);
  const [detailId, setDetailId] = useState<number | null>(null);
  const [characterId, setCharacterId] = useState<number | null>(null);

  const refresh = useCallback(async () => {
    if (!gameId) return;
    try {
      const data = await api.tagOverview(gameId);
      setOverview(data);
      if (selectedId !== null && !data.tags.some((tag) => tag.id === selectedId)) {
        setSelectedId(null);
      }
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setLoading(false);
    }
  }, [gameId, onToast, selectedId]);

  useEffect(() => {
    void refresh();
  }, [gameId]);

  useEffect(() => {
    if (!gameId || selectedId === null) {
      setPackages([]);
      return;
    }
    let alive = true;
    setPackagesLoading(true);
    api
      .listPackages({ gameId, tagIds: [selectedId], limit: 120, sort: "name" })
      .then((page) => {
        if (alive) setPackages(page.items);
      })
      .catch((error) => onToast(String(error), "error"))
      .finally(() => {
        if (alive) setPackagesLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [gameId, selectedId, onToast]);

  const grouped = useMemo(() => {
    const needle = search.trim().toLowerCase();
    const map = new Map<string, Tag[]>();
    for (const tag of overview?.tags ?? []) {
      const label = `${tag.category}${tag.category ? ":" : ""}${tag.name}`;
      if (needle && !label.toLowerCase().includes(needle)) continue;
      const key = tag.category || "未分类";
      map.set(key, [...(map.get(key) ?? []), tag]);
    }
    return [...map.entries()].sort((a, b) => a[0].localeCompare(b[0], "zh-CN"));
  }, [overview, search]);

  const selectedTag = overview?.tags.find((tag) => tag.id === selectedId) ?? null;

  function openCreate() {
    setFormCategory("");
    setFormName("");
    setFormColor("");
    setEditor({ kind: "create" });
  }

  function openEdit(tag: Tag) {
    setFormCategory(tag.category);
    setFormName(tag.name);
    setFormColor(tag.color);
    setEditor({ kind: "edit", tag });
  }

  async function saveEditor() {
    if (!formName.trim()) {
      onToast("标签名称不能为空", "error");
      return;
    }
    setBusy(true);
    try {
      if (editor?.kind === "edit") {
        await api.tagUpdate(editor.tag.id, formCategory.trim(), formName.trim(), formColor);
        onToast("标签已更新", "success");
      } else {
        const input: TagInput = {
          category: formCategory.trim(),
          name: formName.trim(),
          color: formColor,
        };
        await api.tagCreate(input);
        onToast("标签已创建", "success");
      }
      setEditor(null);
      await refresh();
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setBusy(false);
    }
  }

  async function confirmDelete() {
    if (!deleting) return;
    setBusy(true);
    try {
      await api.tagDelete(deleting.id);
      onToast(`已删除标签「${deleting.name}」`, "success");
      setDeleting(null);
      await refresh();
    } catch (error) {
      onToast(String(error), "error");
    } finally {
      setBusy(false);
    }
  }

  const stats = [
    { label: "资源包", value: overview?.totalPackages ?? 0, hint: "当前游戏" },
    { label: "已打标签", value: overview?.taggedPackages ?? 0, hint: "含手动与 AI" },
    { label: "未打标签", value: overview?.untaggedPackages ?? 0, hint: "可用 AI 补齐" },
    { label: "AI 打标签", value: overview?.aiTaggedPackages ?? 0, hint: "自动生成" },
  ];

  return (
    <div className="tags-view">
      <div className="page-head">
        <div>
          <span className="eyebrow">标签</span>
          <h1>场景与人物标签</h1>
          <p>用「分类:值」组织标签，例如 人物:美女、身材:纤细、身材:丰润，可按标签检索与批量管理。</p>
        </div>
        <div className="page-actions">
          <button type="button" className="btn ghost" onClick={() => void refresh()}>
            <Icon name="refresh" size={16} />
            刷新
          </button>
          <button type="button" className="btn ghost" onClick={openCreate}>
            <Icon name="plus" size={16} />
            新建标签
          </button>
        </div>
      </div>

      <div className="tag-stats">
        {stats.map((stat) => (
          <div key={stat.label} className="tag-stat">
            <span>{stat.label}</span>
            <strong>{stat.value.toLocaleString("zh-CN")}</strong>
            <em>{stat.hint}</em>
          </div>
        ))}
      </div>

      <div className="tags-layout">
        <section className="tag-cloud">
          <div className="tag-cloud-head">
            <div className="search-field">
              <Icon name="search" size={16} />
              <input
                value={search}
                onChange={(event) => setSearch(event.target.value)}
                placeholder="搜索标签或分类…"
                spellCheck={false}
              />
              {search && (
                <button type="button" className="clear-btn" onClick={() => setSearch("")}>
                  <Icon name="close" size={13} />
                </button>
              )}
            </div>
            <span className="tag-total">{overview?.tags.length ?? 0} 个标签</span>
          </div>

          {loading ? (
            <div className="tag-loading">
              <div className="skeleton" />
              <div className="skeleton short" />
            </div>
          ) : grouped.length === 0 ? (
            <div className="empty-state compact">
              <Icon name="tag" size={28} />
              <h3>{search ? "没有匹配的标签" : "还没有标签"}</h3>
              <p>可以手动新建，或在资源库多选资源包后使用「AI 打标签」自动生成。</p>
            </div>
          ) : (
            <div className="tag-groups">
              {grouped.map(([category, tags]) => (
                <div key={category} className="tag-group">
                  <div className="tag-group-title">
                    <strong>{category}</strong>
                    <em>{tags.length}</em>
                  </div>
                  <div className="tag-chips">
                    {tags.map((tag) => (
                      <button
                        key={tag.id}
                        type="button"
                        className={`tag-chip ${tag.id === selectedId ? "selected" : ""}`}
                        style={
                          tag.color
                            ? { borderColor: tag.color, color: tag.color }
                            : undefined
                        }
                        onClick={() => setSelectedId(tag.id === selectedId ? null : tag.id)}
                        title={`${tag.packageCount} 个包 · AI 生成 ${tag.aiCount}`}
                      >
                        <span>{tag.name}</span>
                        <em>{tag.packageCount}</em>
                        {tag.aiCount > 0 && <i className="ai-dot" title="含 AI 生成" />}
                      </button>
                    ))}
                  </div>
                </div>
              ))}
            </div>
          )}
        </section>

        <aside className="tag-detail">
          {!selectedTag ? (
            <div className="tag-detail-empty">
              <Icon name="tag" size={26} />
              <p>选择一个标签，查看挂了此标签的资源包。</p>
            </div>
          ) : (
            <>
              <div className="tag-detail-head">
                <div>
                  <span className="eyebrow">标签详情</span>
                  <h3>
                    {selectedTag.category && (
                      <span className="tag-category">{selectedTag.category} · </span>
                    )}
                    {selectedTag.name}
                  </h3>
                  <p>
                    {selectedTag.packageCount} 个资源包 · AI 生成 {selectedTag.aiCount} 个
                  </p>
                </div>
                <div className="tag-detail-actions">
                  <button type="button" className="icon-btn bordered" onClick={() => openEdit(selectedTag)} title="编辑标签">
                    <Icon name="settings" size={15} />
                  </button>
                  <button
                    type="button"
                    className="icon-btn bordered danger-text"
                    onClick={() => setDeleting(selectedTag)}
                    title="删除标签"
                  >
                    <Icon name="trash" size={15} />
                  </button>
                </div>
              </div>
              {packagesLoading ? (
                <div className="tag-loading">
                  <div className="skeleton" />
                  <div className="skeleton short" />
                </div>
              ) : packages.length === 0 ? (
                <p className="empty-hint">暂无资源包使用此标签。</p>
              ) : (
                <div className="tag-package-grid">
                  {packages.map((pkg) => (
                    <PackageCard key={pkg.id} pkg={pkg} onOpen={setDetailId} />
                  ))}
                </div>
              )}
              {packages.length >= 120 && (
                <p className="hint">仅显示前 120 个资源包，可在资源库页按标签筛选查看全部。</p>
              )}
            </>
          )}
        </aside>
      </div>

      {editor && (
        <Modal
          title={editor.kind === "create" ? "新建标签" : "编辑标签"}
          subtitle="支持「分类:值」形式，例如 分类填「身材」、名称填「纤细」"
          onClose={() => setEditor(null)}
          footer={
            <>
              <button type="button" className="btn ghost" onClick={() => setEditor(null)}>
                取消
              </button>
              <button type="button" className="btn primary" onClick={() => void saveEditor()} disabled={busy}>
                {busy ? "保存中…" : "保存"}
              </button>
            </>
          }
        >
          <div className="tag-form">
            <div className="field">
              <label>分类（可留空）</label>
              <input
                value={formCategory}
                onChange={(event) => setFormCategory(event.target.value)}
                placeholder="人物 / 身材 / 场景 / 氛围…"
              />
            </div>
            <div className="field">
              <label>标签名称</label>
              <input
                value={formName}
                onChange={(event) => setFormName(event.target.value)}
                placeholder="美女 / 纤细 / 丰润…"
                autoFocus
              />
            </div>
            <div className="field">
              <label>颜色（可选）</label>
              <div className="tag-colors">
                {TAG_COLORS.map((color) => (
                  <button
                    key={color || "none"}
                    type="button"
                    className={`tag-color ${formColor === color ? "active" : ""}`}
                    style={color ? { background: color } : undefined}
                    onClick={() => setFormColor(color)}
                    title={color || "默认"}
                  />
                ))}
              </div>
            </div>
            <p className="hint">
              也可以在名称里直接写「身材:纤细」，会自动拆成分类与名称。
            </p>
          </div>
        </Modal>
      )}

      {deleting && (
        <Modal
          title="删除标签？"
          subtitle="只会移除标签与包的关联，不会删除任何资源包文件"
          onClose={() => setDeleting(null)}
          footer={
            <>
              <button type="button" className="btn ghost" onClick={() => setDeleting(null)}>
                取消
              </button>
              <button type="button" className="btn danger" onClick={() => void confirmDelete()} disabled={busy}>
                {busy ? "删除中…" : "确认删除"}
              </button>
            </>
          }
        >
          <p>
            标签 <strong>{deleting.name}</strong> 当前挂在 {deleting.packageCount} 个资源包上，删除后这些关联会一并移除。
          </p>
        </Modal>
      )}


      {detailId !== null && (
        <DetailsDrawer
          packageId={detailId}
          onClose={() => setDetailId(null)}
          onOpenPackage={setDetailId}
          onDelete={() => onToast("请在资源库页执行删除操作")}
          onExport={() => onToast("请在资源库页执行导出操作")}
          gameId={gameId}
          onToast={onToast}
          onOpenCharacter={(id) => setCharacterId(id)}
        />
      )}

      {characterId !== null && (
        <CharacterDrawer
          characterId={characterId}
          gameId={gameId}
          onClose={() => setCharacterId(null)}
          onOpenPackage={(id) => {
            setCharacterId(null);
            setDetailId(id);
          }}
          onToast={onToast}
        />
      )}
    </div>
  );
}
