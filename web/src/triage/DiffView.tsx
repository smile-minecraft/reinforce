import { useTranslation } from 'react-i18next'
import { Pill, PillRow } from '../components/Pill'
import type { DiffSegment, FieldDiff } from './diff'
import { diffStats } from './diff'

const FIELD_TONE = { changed: 'warn', added: 'ok', removed: 'bad', same: 'neutral' } as const

/**
 * Removed text is struck through and added text underlined, so a change reads
 * without colour; each run also says what it is to assistive tech.
 */
export function DiffText({ segments }: { segments: DiffSegment[] }) {
  const { t } = useTranslation()
  return (
    <p className="rf-diff-text">
      {segments.map((segment, index) =>
        segment.kind === 'same' ? (
          <span key={index}>{segment.text}</span>
        ) : segment.kind === 'del' ? (
          <del key={index} className="rf-diff-del">
            <span className="sr-only">{t('review.diff.removedStart')}</span>
            {segment.text}
            <span className="sr-only">{t('review.diff.removedEnd')}</span>
          </del>
        ) : (
          <ins key={index} className="rf-diff-ins">
            <span className="sr-only">{t('review.diff.addedStart')}</span>
            {segment.text}
            <span className="sr-only">{t('review.diff.addedEnd')}</span>
          </ins>
        ),
      )}
    </p>
  )
}

/** Field-by-field comparison of one record; unchanged fields are named, not repeated. */
export function DiffView({ fields }: { fields: FieldDiff[] }) {
  const { t } = useTranslation()
  const changed = fields.filter((field) => field.status !== 'same')
  const unchanged = fields.filter((field) => field.status === 'same')
  const stats = diffStats(fields)
  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-sm text-ink-muted">
        <span className="tabular-nums">
          {t('review.diff.summary', { added: stats.added, removed: stats.removed })}
        </span>
        <span aria-hidden="true" className="flex items-center gap-3">
          <del className="rf-diff-del">{t('review.diff.legendRemoved')}</del>
          <ins className="rf-diff-ins">{t('review.diff.legendAdded')}</ins>
        </span>
      </div>
      {changed.length === 0 ? (
        <p className="text-sm text-ink-muted">{t('review.diff.noChanges')}</p>
      ) : (
        <dl className="space-y-5">
          {changed.map((field) => (
            <div key={field.key} className="space-y-2">
              <dt>
                <PillRow>
                  <span className="text-sm font-semibold text-ink">
                    {t(`review.fields.${field.key}`)}
                  </span>
                  <Pill tone={FIELD_TONE[field.status]}>{t(`review.diff.${field.status}`)}</Pill>
                </PillRow>
              </dt>
              <dd className="rounded-block border border-border bg-canvas px-4 py-3">
                <DiffText segments={field.segments} />
              </dd>
            </div>
          ))}
        </dl>
      )}
      {unchanged.length > 0 && (
        <p className="text-sm text-ink-muted">
          {t('review.diff.unchanged', {
            fields: unchanged.map((field) => t(`review.fields.${field.key}`)).join(t('review.listJoiner')),
          })}
        </p>
      )}
    </div>
  )
}
