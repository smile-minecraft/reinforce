import { AlertTriangle, ArrowLeft, CheckCircle2, FileQuestion, Info } from 'lucide-react'
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { isNotFoundError } from '../api/client'
import {
  asApiErrorTranslator,
  isRetryableApiError,
  localizedErrorMessage,
  technicalErrorDetail,
} from '../api/errors'

const TONES = {
  bad: { box: 'bg-bad-soft text-bad', icon: AlertTriangle },
  warn: { box: 'bg-warn-soft text-warn', icon: AlertTriangle },
  ok: { box: 'bg-ok-soft text-ok', icon: CheckCircle2 },
  info: { box: 'bg-subtle text-ink', icon: Info },
}

/** Inline message. Errors are announced at once, everything else politely. */
export function Notice({
  tone,
  children,
  action,
}: {
  tone: keyof typeof TONES
  children: ReactNode
  action?: ReactNode
}) {
  const { box, icon: Icon } = TONES[tone]
  return (
    <div
      role={tone === 'bad' ? 'alert' : 'status'}
      className={`flex flex-wrap items-center gap-x-3 gap-y-2 rounded-xl px-4 py-3 text-sm ${box}`}
    >
      <Icon className="h-4 w-4 shrink-0" aria-hidden="true" />
      <div className="min-w-0 flex-1">{children}</div>
      {action}
    </div>
  )
}

export function EmptyState({ children, action }: { children: ReactNode; action?: ReactNode }) {
  return (
    <div className="space-y-3 rounded-xl bg-canvas px-5 py-6 text-sm text-ink-muted">
      <p className="max-w-[60ch]">{children}</p>
      {action}
    </div>
  )
}

/**
 * Failure state for a single record. A record the server no longer has cannot be
 * retried, so it says so in the reader's language and offers the way back;
 * anything else keeps a retry button. The backend message is never shown.
 */
export function ErrorNotice({
  error,
  onRetry,
  backTo,
}: {
  error: unknown
  onRetry?: () => void
  backTo?: string
}) {
  const { t } = useTranslation()
  return (
    <div className="space-y-3">
      {isNotFoundError(error) ? (
        <div className="flex items-start gap-3 rounded-xl bg-canvas px-4 py-3 text-sm">
          <FileQuestion className="mt-0.5 h-4 w-4 shrink-0 text-ink-muted" aria-hidden="true" />
          <div className="min-w-0 space-y-1">
            <p className="font-medium text-ink">{t('common.notFoundTitle')}</p>
            <p className="max-w-[60ch] text-ink-muted">{t('common.notFoundDesc')}</p>
          </div>
        </div>
      ) : (
        <Notice
          tone="bad"
          action={
            onRetry &&
            isRetryableApiError(error) && (
              <button type="button" onClick={onRetry} className="rf-btn rf-btn-quiet">
                {t('common.retry')}
              </button>
            )
          }
        >
          <span>{localizedErrorMessage(error, asApiErrorTranslator(t))}</span>
          {technicalErrorDetail(error) ? (
            <details className="mt-1 text-xs">
              <summary className="cursor-pointer opacity-80">
                {t('common.errors.technicalDetails')}
              </summary>
              <span className="mt-1 block break-words font-mono opacity-80">
                {technicalErrorDetail(error)}
              </span>
            </details>
          ) : null}
        </Notice>
      )}
      {backTo && (
        <Link
          to={backTo}
          className="inline-flex min-h-11 items-center gap-1.5 text-sm font-medium text-accent hover:underline"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          <span>{t('common.back')}</span>
        </Link>
      )}
    </div>
  )
}

/** Rows in the shape of the list that is loading. */
export function ListSkeleton({ rows = 3, label }: { rows?: number; label: string }) {
  return (
    <div role="status" aria-label={label} className="divide-y divide-border border-y border-border">
      {Array.from({ length: rows }, (_, index) => (
        <div key={index} className="space-y-2.5 py-4">
          <div className="h-4 w-2/5 rounded bg-subtle" />
          <div className="h-3 w-3/5 rounded bg-subtle" />
        </div>
      ))}
    </div>
  )
}
