import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { ExamSet } from '../../api/types'

/**
 * The exam metadata a reader checks against the paper in front of them.
 * Callers append the derived counts they already queried.
 */
export function ExamSetInfo({
  examSet,
  extraRows,
}: {
  examSet: ExamSet
  extraRows?: ReactNode
}) {
  const { t } = useTranslation()
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 rounded-block bg-canvas p-5 text-sm">
      <dt className="text-ink-muted">{t('editor.examSourceKind')}</dt>
      <dd className="text-ink">
        {t(`questionPages.examSet.sourceKinds.${examSet.source_kind}`)}
      </dd>
      <dt className="text-ink-muted">{t('editor.examYear')}</dt>
      <dd className="text-ink tabular-nums">{examSet.exam_year ?? '—'}</dd>
      <dt className="text-ink-muted">{t('editor.expectedQuestions')}</dt>
      <dd className="text-ink tabular-nums">{examSet.expected_questions ?? '—'}</dd>
      {extraRows}
    </dl>
  )
}
