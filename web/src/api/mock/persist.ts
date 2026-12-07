import type { Proposal, ReviseEntityKind, ReviseableEntity } from '../types'

/**
 * Switching the mock account reloads the page, which would wipe the in-memory
 * stores. Requests and the records they touch are kept for the browser tab so
 * "Avery sends, Casey approves, Avery sees it public" works across accounts.
 */
const STORAGE_KEY = 'reinforce:mock-review-state:v1'

export interface SavedMockState {
  proposals: Proposal[]
  /** `kind:id` → the record, or `null` when it was deleted. */
  entities: Record<string, { kind: ReviseEntityKind; data: ReviseableEntity } | null>
  counter: number
  proposalCounter?: number
}

function storage(): Storage | null {
  try {
    return typeof window === 'undefined' ? null : window.sessionStorage
  } catch {
    return null
  }
}

export function loadMockState(): SavedMockState | null {
  const store = storage()
  if (!store) return null
  try {
    const raw = store.getItem(STORAGE_KEY)
    if (!raw) return null
    const parsed = JSON.parse(raw) as SavedMockState
    if (!Array.isArray(parsed.proposals) || typeof parsed.entities !== 'object') return null
    return parsed
  } catch {
    return null
  }
}

export function saveMockState(state: SavedMockState): void {
  const store = storage()
  if (!store) return
  try {
    store.setItem(STORAGE_KEY, JSON.stringify(state))
  } catch {
    // A full or blocked store only costs the cross-account demo, never the page.
  }
}
