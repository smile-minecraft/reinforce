import { AlertTriangle } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type { ValidationReport } from '../api/types'
import { Pill } from '../components/Pill'

export function ValidationBanner({
  report,
  onSelectOperation,
}: {
  report: ValidationReport | null
  onSelectOperation?: (opIndex: number) => void
}) {
  const { t } = useTranslation()

  if (!report || report.errors.length === 0) return null

  return (
    <div
      role="alert"
      className="rounded-block border border-bad/40 bg-bad-soft p-4 text-sm text-bad"
    >
      <div className="flex items-center gap-2 font-semibold">
        <AlertTriangle className="h-4 w-4 shrink-0" />
        <span>{t('triage.validationHeading', { count: report.errors.length })}</span>
      </div>

      <ul className="mt-2.5 space-y-1.5">
        {report.errors.map((err, idx) => {
          const canJump = err.op_index !== null && Boolean(onSelectOperation)
          return (
            <li
              key={`${err.op_index ?? 'global'}-${err.field_path}-${idx}`}
              className="flex flex-wrap items-baseline gap-1.5 text-xs"
            >
              {err.op_index !== null && (
                <button
                  type="button"
                  disabled={!canJump}
                  onClick={() => err.op_index !== null && onSelectOperation?.(err.op_index)}
                  className="rounded-control bg-bad/15 px-1.5 py-0.5 font-mono font-semibold text-bad hover:bg-bad/25 disabled:cursor-default"
                >
                  {t('triage.validationOpRef', { index: err.op_index + 1 })}
                </button>
              )}
              <code className="rounded-control bg-surface/80 px-1.5 py-0.5 font-mono text-xs text-ink">
                {err.field_path}
              </code>
              <Pill tone="bad" className="self-center font-mono">
                {err.rule}
              </Pill>
              <span className="text-ink">{err.message}</span>
            </li>
          )
        })}
      </ul>
    </div>
  )
}
