/**
 * Pure helpers for recovering from a stale lazy-loaded chunk. No React and no
 * global access here so the decisions can be unit tested in isolation.
 */

export const CHUNK_RELOAD_KEY = 'rf:chunk-reload-at'
const RELOAD_GUARD_MS = 10_000

/** Minimal storage shape so tests can inject a plain in-memory object. */
export interface ChunkReloadStorage {
  getItem(key: string): string | null
  setItem(key: string, value: string): void
}

const CHUNK_LOAD_MESSAGES = [
  'error loading dynamically imported module',
  'failed to fetch dynamically imported module',
  'importing a module script failed',
  'is not a valid javascript mime type',
]

/**
 * Recognises the browser errors thrown when a dynamic import points at a chunk
 * that no longer exists after a redeploy, plus webpack's named error.
 */
export function isChunkLoadError(err: unknown): boolean {
  if (!err || typeof err !== 'object') return false
  const candidate = err as { name?: unknown; message?: unknown }
  if (candidate.name === 'ChunkLoadError') return true
  if (typeof candidate.message !== 'string') return false
  const message = candidate.message.toLowerCase()
  return CHUNK_LOAD_MESSAGES.some((needle) => message.includes(needle))
}

/**
 * Returns true when an automatic reload is allowed and records the attempt.
 * A recent attempt suppresses another reload to avoid an endless loop. Any
 * storage failure is treated as "do not reload" so the caller shows the error
 * UI instead of reloading forever.
 */
export function shouldAutoReload(storage: ChunkReloadStorage, now: number): boolean {
  try {
    const previous = storage.getItem(CHUNK_RELOAD_KEY)
    if (previous !== null) {
      const previousAt = Number(previous)
      if (Number.isFinite(previousAt) && now - previousAt < RELOAD_GUARD_MS) return false
    }
    storage.setItem(CHUNK_RELOAD_KEY, String(now))
    return true
  } catch {
    return false
  }
}
