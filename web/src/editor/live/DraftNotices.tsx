import { History, Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { clearDraft, draftDiffers, loadDraft, type DraftKind, type LocalDraft } from './draftStore.ts'

/** The draft's time in the interface language, not the browser's. */
function useDraftTime(): (iso: string) => string {
  const { i18n } = useTranslation()
  return (iso) => {
    const date = new Date(iso)
    if (Number.isNaN(date.getTime())) return iso
    return new Intl.DateTimeFormat(i18n.language, {
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    }).format(date)
  }
}

export function DraftOffer({
  draft,
  currentUpdatedAt,
  onRestore,
  onDiscard,
}: {
  draft: LocalDraft
  currentUpdatedAt: string | null
  onRestore: () => void
  onDiscard: () => void
}) {
  const { t } = useTranslation()
  const formatTime = useDraftTime()
  const moved = Boolean(draft.baseUpdatedAt && currentUpdatedAt && draft.baseUpdatedAt !== currentUpdatedAt)
  return (
    <div role="status" className="rounded-block border border-info/40 bg-info-soft p-3 text-sm text-ink">
      <div className="flex items-start gap-2">
        <History className="mt-0.5 h-4 w-4 shrink-0 text-info" aria-hidden />
        <div className="min-w-0 flex-1">
          <p className="font-medium">
            {t('editor.live.draftFound', { time: formatTime(draft.savedAt) })}
          </p>
          {moved && <p className="mt-1 text-ink-muted">{t('editor.live.draftOutdated')}</p>}
          <div className="mt-2 flex flex-wrap gap-2">
            <button
              type="button"
              onClick={onRestore}
              className="inline-flex min-h-11 items-center rounded-control bg-accent px-4 text-sm font-medium text-on-accent hover:bg-accent-hover"
            >
              {t('editor.live.draftRestore')}
            </button>
            <button
              type="button"
              onClick={onDiscard}
              className="inline-flex min-h-11 items-center gap-1.5 rounded-control border border-border bg-surface px-3 text-sm font-medium text-ink hover:bg-subtle"
            >
              <Trash2 className="h-4 w-4" aria-hidden />
              {t('editor.live.draftDiscard')}
            </button>
          </div>
        </div>
      </div>
    </div>
  )
}

/**
 * On a reading page: a draft from an earlier visit is waiting. Continuing
 * opens the editor, which offers the draft.
 */
export function UnsavedDraftNotice({
  kind,
  id,
  opened,
  onContinue,
}: {
  kind: DraftKind
  id: string
  /** What the editor would open with; without it any stored draft counts. */
  opened?: { title: string; markdown: string }
  onContinue: () => void
}) {
  const { t } = useTranslation()
  const formatTime = useDraftTime()
  const [draft, setDraft] = useState(() => loadDraft(kind, id))
  if (!draft || (opened && !draftDiffers(draft, opened))) return null
  return (
    <div role="status" className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-block border border-info/40 bg-info-soft px-3 py-2 text-sm text-ink">
      <History className="h-4 w-4 shrink-0 text-info" aria-hidden />
      <span className="min-w-0 flex-1">
        {t('editor.live.draftFound', { time: formatTime(draft.savedAt) })}
      </span>
      <button
        type="button"
        onClick={onContinue}
        className="inline-flex min-h-11 items-center rounded-control bg-accent px-4 text-sm font-medium text-on-accent hover:bg-accent-hover"
      >
        {t('editor.live.draftContinue')}
      </button>
      <button
        type="button"
        onClick={() => {
          clearDraft(kind, id)
          setDraft(null)
        }}
        className="inline-flex min-h-11 items-center rounded-control border border-border bg-surface px-3 text-sm font-medium text-ink hover:bg-subtle"
      >
        {t('editor.live.draftDiscard')}
      </button>
    </div>
  )
}
