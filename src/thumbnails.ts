import { api, thumbnailUrl } from "./api";

const cache = new Map<number, string | null>();
const inflight = new Map<number, Promise<string | null>>();

/** 缩略图规格版本；进入路径查询串，避免 WebView 复用旧尺寸的缓存图。 */
const THUMB_CACHE_VERSION = "v270";

export function cachedThumbnail(packageId: number): string | null {
  return cache.get(packageId) ?? null;
}

export function loadThumbnail(packageId: number): Promise<string | null> {
  const cached = cache.get(packageId);
  if (cached !== undefined) return Promise.resolve(cached);
  const pending = inflight.get(packageId);
  if (pending) return pending;
  const promise = api
    .ensureThumbnail(packageId)
    .then((path) => {
      const base = thumbnailUrl(path);
      const url = base
        ? `${base}${base.includes("?") ? "&" : "?"}${THUMB_CACHE_VERSION}`
        : null;
      cache.set(packageId, url);
      inflight.delete(packageId);
      return url;
    })
    .catch(() => {
      cache.set(packageId, null);
      inflight.delete(packageId);
      return null;
    });
  inflight.set(packageId, promise);
  return promise;
}

export function invalidateThumbnail(packageId: number) {
  cache.delete(packageId);
}

const characterCache = new Map<number, string | null>();
const characterInflight = new Map<number, Promise<string | null>>();

export function cachedCharacterThumbnail(characterId: number): string | null {
  return characterCache.get(characterId) ?? null;
}

export function loadCharacterThumbnail(characterId: number): Promise<string | null> {
  const cached = characterCache.get(characterId);
  if (cached !== undefined) return Promise.resolve(cached);
  const pending = characterInflight.get(characterId);
  if (pending) return pending;
  const promise = api
    .ensureCharacterThumbnail(characterId)
    .then((path) => {
      const base = thumbnailUrl(path);
      const url = base
        ? `${base}${base.includes("?") ? "&" : "?"}${THUMB_CACHE_VERSION}`
        : null;
      characterCache.set(characterId, url);
      characterInflight.delete(characterId);
      return url;
    })
    .catch(() => {
      characterCache.set(characterId, null);
      characterInflight.delete(characterId);
      return null;
    });
  characterInflight.set(characterId, promise);
  return promise;
}

/** 缓存目录切换后清空已记录的缩略图地址，避免继续指向旧目录。 */
export function clearThumbnailCache() {
  cache.clear();
  inflight.clear();
  characterCache.clear();
  characterInflight.clear();
}
