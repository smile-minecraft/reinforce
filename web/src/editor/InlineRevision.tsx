import { AlertTriangle, Check, Loader2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type { ValidationReport } from '../api/types.ts'
import { ValidationBanner } from '../triage/ValidationBanner.tsx'

export function InlineRevisionBar({
  dirty,
  canPublish,
  publishNow,
  setPublishNow,
  saving,
  onSave,
  onDone,
  error,
  conflict,
  onReload,
  saved,
  report,
  conflictBody,
}: {
  /** Replaces the default conflict explanation. */
  conflictBody?: string
  dirty: boolean
  /** A proposal draft has nothing to publish yet, so the choice is hidden. */
  canPublish?: boolean
  publishNow: boolean
  setPublishNow: (value: boolean) => void
  saving: boolean
  onSave: () => void
  onDone: () => void
  error: string | null
  conflict: boolean
  onReload: () => void
  saved: string | null
  report: ValidationReport | null
}) {
  const { t } = useTranslation()

  return (
    <div className="rf-inline-save-bar sticky bottom-0 z-30 mt-4 space-y-2 rounded-block border border-border bg-surface/95 p-3 shadow-md backdrop-blur">
      {conflict && (
        <div role="alert" className="rounded-block border border-warn/40 bg-warn-soft p-3 text-xs text-warn">
          <div className="flex items-center gap-2 font-semibold">
            <AlertTriangle className="h-4 w-4 shrink-0" />
            {t('editor.inline.conflictTitle')}
          </div>
          <p className="mt-1">{conflictBody ?? t('editor.inline.conflictBody')}</p>
          <button type="button" onClick={onReload} className="rf-inline-icon-btn mt-2 min-h-11 rounded-control border border-warn bg-surface px-3 font-medium text-warn">
            {t('editor.inline.reload')}
          </button>
        </div>
      )}
      {error && !conflict && (
        <div role="alert" className="flex items-center gap-2 text-xs text-bad">
          <AlertTriangle className="h-4 w-4 shrink-0" />
          {error}
        </div>
      )}
      <ValidationBanner report={report} />
      {saved && (
        <div className="flex items-center gap-2 text-xs text-ok">
          <Check className="h-4 w-4" />
          {saved}
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-3">
          {canPublish !== false && (
            <label className="inline-flex min-h-11 cursor-pointer items-center gap-2 text-sm text-ink">
              <input
                type="checkbox"
                checked={publishNow}
                onChange={(event) => setPublishNow(event.target.checked)}
                className="h-4 w-4 accent-accent"
              />
              {t('editor.publishNow')}
            </label>
          )}
          <span className={`text-xs ${dirty ? 'font-medium text-warn' : 'text-ink-muted'}`}>
            {dirty ? t('editor.inline.unsaved') : saved ? t('editor.inline.saved') : ''}
          </span>
          {canPublish !== false && (
            <span className="hidden text-xs text-ink-muted sm:inline">
              {t('editor.inline.saveHint')}
            </span>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={onDone}
            className="rf-inline-icon-btn min-h-11 rounded-control border border-border bg-surface px-3 text-sm font-medium text-ink hover:bg-subtle"
          >
            {t('editor.inline.done')}
          </button>
          <button
            type="button"
            onClick={onSave}
            disabled={saving}
            className="inline-flex min-h-11 items-center gap-2 rounded-control bg-accent px-4 text-sm font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
          >
            {saving ? <Loader2 className="h-4 w-4 animate-spin" /> : <Check className="h-4 w-4" />}
            {t('editor.inline.save')}
          </button>
        </div>
      </div>
    </div>
  )
}
