import { useEffect, useState } from 'react'
import {
  clearDraft,
  draftDiffers,
  loadDraft,
  saveDraft,
  type DraftKind,
  type LocalDraft,
} from './draftStore.ts'

/**
 * Keeps the editor's unsaved text in the browser while it differs from the
 * server copy. A draft left from an earlier visit is offered, never applied
 * silently, because the record may have moved on since.
 */
export function useLocalDraft({
  kind,
  id,
  title,
  markdown,
  baseUpdatedAt,
  dirty,
}: {
  kind: DraftKind
  id: string
  title: string
  markdown: string
  baseUpdatedAt: string | null
  dirty: boolean
}) {
  const [offer, setOffer] = useState<LocalDraft | null>(() => {
    const stored = loadDraft(kind, id)
    return draftDiffers(stored, { title, markdown }) ? stored : null
  })
  // Only edits made in this session write the draft; opening the editor alone
  // must not overwrite or clear a draft that is still being offered.
  const [touched, setTouched] = useState(false)

  useEffect(() => {
    if (!touched) return
    if (!dirty) {
      clearDraft(kind, id)
      return
    }
    saveDraft(kind, id, { title, markdown, baseUpdatedAt, savedAt: new Date().toISOString() })
  }, [touched, dirty, kind, id, title, markdown, baseUpdatedAt])

  return {
    offer,
    markTouched: () => setTouched(true),
    restore: (): LocalDraft | null => {
      const draft = offer
      setOffer(null)
      setTouched(true)
      return draft
    },
    discard: () => {
      clearDraft(kind, id)
      setOffer(null)
    },
    /** After reloading the server copy, offer the kept draft again. */
    afterReload: () => {
      setTouched(false)
      setOffer(loadDraft(kind, id))
    },
  }
}
