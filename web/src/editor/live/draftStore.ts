/**
 * Unsaved editor drafts kept in the browser, so closing the tab (or a crash)
 * does not lose work. Storage can be missing, full or blocked (private mode,
 * cleared site data), so every access is guarded and failure only means the
 * draft is not kept; the editor itself never depends on it.
 */
export type DraftKind = 'card' | 'note'

export interface LocalDraft {
  title: string
  markdown: string
  /** `updated_at` of the server record the draft started from. */
  baseUpdatedAt: string | null
  /** When the draft was last written, as an ISO string. */
  savedAt: string
}

const PREFIX = 'reinforce:draft:v1'

export function draftKey(kind: DraftKind, id: string): string {
  return `${PREFIX}:${kind}:${id}`
}

function defaultStorage(): Storage | null {
  try {
    return typeof window === 'undefined' ? null : window.localStorage
  } catch {
    return null
  }
}

function isDraft(value: unknown): value is LocalDraft {
  if (!value || typeof value !== 'object') return false
  const draft = value as Record<string, unknown>
  return (
    typeof draft.title === 'string' &&
    typeof draft.markdown === 'string' &&
    (draft.baseUpdatedAt === null || typeof draft.baseUpdatedAt === 'string') &&
    typeof draft.savedAt === 'string'
  )
}

export function loadDraft(
  kind: DraftKind,
  id: string,
  storage: Storage | null = defaultStorage(),
): LocalDraft | null {
  if (!storage) return null
  try {
    const raw = storage.getItem(draftKey(kind, id))
    if (!raw) return null
    const parsed: unknown = JSON.parse(raw)
    return isDraft(parsed) ? parsed : null
  } catch {
    return null
  }
}

/** Returns whether the draft was kept. */
export function saveDraft(
  kind: DraftKind,
  id: string,
  draft: LocalDraft,
  storage: Storage | null = defaultStorage(),
): boolean {
  if (!storage) return false
  try {
    storage.setItem(draftKey(kind, id), JSON.stringify(draft))
    return true
  } catch {
    return false
  }
}

export function clearDraft(
  kind: DraftKind,
  id: string,
  storage: Storage | null = defaultStorage(),
): void {
  if (!storage) return
  try {
    storage.removeItem(draftKey(kind, id))
  } catch {
    // Nothing to recover: a draft that cannot be removed is simply offered again.
  }
}

/**
 * Whether a stored draft is worth offering: it must differ from what the
 * editor would open with anyway.
 */
export function draftDiffers(
  draft: LocalDraft | null,
  current: { title: string; markdown: string },
): draft is LocalDraft {
  return Boolean(draft && (draft.title !== current.title || draft.markdown !== current.markdown))
}
