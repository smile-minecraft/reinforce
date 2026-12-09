import { History, RotateCcw, X } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { canOf } from '../api/access'
import { useVersions, useRestoreVersion } from '../api/hooks/useComments'
import type { ContentAccess, ReviseEntityKind, ReviseableEntity } from '../api/types'
import { ErrorNotice, Notice } from '../components/Notice'
import { Pill } from '../components/Pill'
import { isCurrentVersion, sortedVersions, versionDiff } from './versionHistory'
import { DiffView } from '../triage/DiffView.tsx'
import { formatDateTimeFull } from '../lib/format'

interface Props {
  kind: ReviseEntityKind
  id: string
  /** The live record, for its restore right and its current timestamp. */
  entity: ContentAccess & ReviseableEntity
  onClose?: () => void
  /** Called after a successful restore so the reader can reload the page. */
  onRestored?: () => void
}

/**
 * One record's change trail: who changed it, when, and whether an agent did
 * it. Selecting a version shows its difference from the one before; only an
 * administrator sees the restore action, and it always asks first.
 */
export function VersionHistoryPanel({ kind, id, entity, onClose, onRestored }: Props) {
  const { t, i18n } = useTranslation()
  const language = i18n.language
  const { data: versions = [], isLoading, error, refetch } = useVersions(kind, id)
  const restore = useRestoreVersion(kind, id)
  const canRestore = Boolean(canOf(entity).restore)
  const [selected, setSelected] = useState<number | null>(null)
  const [confirming, setConfirming] = useState<number | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)

  const ordered = useMemo(() => sortedVersions(versions), [versions])
  const active = selected ?? ordered.map((entry) => entry.version)[0] ?? null
  const fields = useMemo(
    () => (active === null ? [] : versionDiff(versions, active)),
    [versions, active],
  )

  async function doRestore(version: number) {
    setActionError(null)
    try {
      const expected = (entity as { updated_at?: string }).updated_at ?? null
      await restore.mutateAsync({ version, expectedUpdatedAt: expected })
      setNotice(t('versions.restored', { version }))
      setConfirming(null)
      onRestored?.()
    } catch {
      setActionError(t('versions.errors.restore'))
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border px-4 py-3">
        <div className="flex min-w-0 items-center gap-2">
          <History className="h-4 w-4 shrink-0 text-accent" />
          <h2 className="truncate text-sm font-semibold text-ink">{t('versions.title')}</h2>
        </div>
        {onClose && (
          <button type="button" onClick={onClose} aria-label={t('common.close')} className="rf-icon-btn">
            <X className="h-5 w-5" />
          </button>
        )}
      </div>

      <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-4 py-4">
        {isLoading && <p className="text-sm text-ink-muted">{t('common.loading')}</p>}
        {error && <ErrorNotice error={error} onRetry={() => void refetch()} />}
        {notice && <Notice tone="ok">{notice}</Notice>}
        {actionError && <Notice tone="warn">{actionError}</Notice>}
        {!isLoading && !error && ordered.length === 0 && (
          <p className="rounded-block bg-canvas px-4 py-6 text-sm text-ink-muted">{t('versions.empty')}</p>
        )}

        {ordered.length > 0 && (
          <>
            <ul className="space-y-2" aria-label={t('versions.listLabel')}>
              {ordered.map((entry) => {
                const current = isCurrentVersion(versions, entry.version)
                const picked = active === entry.version
                return (
                  <li key={entry.version}>
                    <button
                      type="button"
                      onClick={() => setSelected(entry.version)}
                      aria-pressed={picked}
                      className={`w-full rounded-block border px-3 py-2.5 text-left transition-colors ${
                        picked ? 'border-accent bg-accent-soft' : 'border-border bg-surface hover:bg-subtle'
                      }`}
                    >
                      <span className="flex flex-wrap items-center justify-between gap-2">
                        <span className="text-sm font-semibold text-ink">
                          {t('versions.versionNo', { version: entry.version })}
                          {current && <span className="ml-1 text-xs font-normal text-ink-muted">({t('versions.current')})</span>}
                        </span>
                        <time className="text-xs text-ink-muted tabular-nums" dateTime={entry.created_at}>
                          {formatDateTimeFull(entry.created_at, language)}
                        </time>
                      </span>
                      <span className="mt-1 block text-xs text-ink-muted">
                        {t('versions.by', { name: entry.actor.display_name })}
                        {entry.source === 'restore' && entry.restored_from !== null && entry.restored_from !== undefined
                          ? ` · ${t('versions.restoredFrom', { version: entry.restored_from })}`
                          : ''}
                      </span>
                      <span className="mt-2 flex flex-wrap gap-1.5">
                        {entry.via_token && <Pill tone="warn">{t('versions.viaAgent')}</Pill>}
                        {entry.source === 'restore' && <Pill tone="info">{t('versions.sourceRestore')}</Pill>}
                        {entry.source === 'proposal' && <Pill tone="neutral">{t('versions.sourceProposal')}</Pill>}
                      </span>
                    </button>
                  </li>
                )
              })}
            </ul>

            {active !== null && (
              <section aria-label={t('versions.diffHeading', { version: active })} className="space-y-3">
                <h3 className="text-sm font-semibold text-ink">
                  {t('versions.diffHeading', { version: active })}
                </h3>
                <DiffView fields={fields} />
                {canRestore && !isCurrentVersion(versions, active) && (
                  <div className="rounded-block border border-border bg-canvas p-3">
                    {confirming === active ? (
                      <div className="space-y-2">
                        <p className="text-sm text-ink">{t('versions.confirmBody', { version: active })}</p>
                        <div className="flex flex-wrap justify-end gap-2">
                          <button type="button" onClick={() => setConfirming(null)} className="rf-btn rf-btn-ghost rf-btn-sm">
                            {t('common.cancel')}
                          </button>
                          <button
                            type="button"
                            disabled={restore.isPending}
                            onClick={() => void doRestore(active)}
                            className="rf-btn rf-btn-primary rf-btn-sm"
                          >
                            <RotateCcw className="h-4 w-4" />
                            {t('versions.confirmRestore')}
                          </button>
                        </div>
                      </div>
                    ) : (
                      <button
                        type="button"
                        onClick={() => setConfirming(active)}
                        className="rf-btn rf-btn-quiet rf-btn-sm"
                      >
                        <RotateCcw className="h-4 w-4" />
                        {t('versions.restore')}
                      </button>
                    )}
                  </div>
                )}
              </section>
            )}
          </>
        )}
      </div>
    </div>
  )
}
