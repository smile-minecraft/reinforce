import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useServerSettings, useUpdateServerSettings } from '../api/hooks/useServerSettings'
import { Switch } from '../components/Switch'

/** Owner switch for the review of agent submissions. */
export function ReviewPolicySection() {
  const { t } = useTranslation()
  const labelId = useId()
  const hintId = useId()
  const settings = useServerSettings(true)
  const update = useUpdateServerSettings()
  const [confirming, setConfirming] = useState(false)
  const required = settings.data?.review_required ?? true

  function save(reviewRequired: boolean) {
    update.mutate({ review_required: reviewRequired }, { onSuccess: () => setConfirming(false) })
  }

  return (
    <section className="space-y-3 py-6">
      <div className="flex items-start justify-between gap-6">
        <div className="max-w-[60ch]">
          <h2 id={labelId} className="text-base font-semibold text-ink">
            {t('settings.review.title')}
          </h2>
          <p id={hintId} className="mt-1 text-sm text-ink-muted">
            {settings.isLoading
              ? t('common.loading')
              : required
                ? t('settings.review.onHint')
                : t('settings.review.offHint')}
          </p>
        </div>
        <Switch
          checked={required}
          disabled={!settings.data || update.isPending}
          labelledBy={labelId}
          describedBy={hintId}
          onChange={(next) => (next ? save(true) : setConfirming(true))}
        />
      </div>

      {settings.isError && (
        <p role="alert" className="text-sm text-bad">
          {t('settings.review.loadFailed')}{' '}
          <button
            type="button"
            className="min-h-10 font-medium underline"
            onClick={() => void settings.refetch()}
          >
            {t('common.retry')}
          </button>
        </p>
      )}

      {confirming && required && (
        <div role="alertdialog" aria-labelledby={labelId} className="rounded-block bg-warn-soft p-4">
          <p className="max-w-[65ch] text-sm text-ink">{t('settings.review.confirmBody')}</p>
          <div className="mt-3 flex flex-wrap gap-2">
            <button
              type="button"
              autoFocus
              onClick={() => setConfirming(false)}
              className="rf-btn rf-btn-quiet"
            >
              {t('settings.review.keep')}
            </button>
            <button
              type="button"
              disabled={update.isPending}
              onClick={() => save(false)}
              className="rf-btn rf-btn-danger"
            >
              {t('settings.review.turnOff')}
            </button>
          </div>
        </div>
      )}
      {update.isError && (
        <p role="alert" className="text-sm text-bad">
          {t('settings.saveFailed', { message: update.error.message })}
        </p>
      )}
    </section>
  )
}
