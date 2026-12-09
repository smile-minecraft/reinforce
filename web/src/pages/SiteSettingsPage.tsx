import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import { useServerSettings, useUpdateServerSettings } from '../api/hooks/useServerSettings'
import { ErrorNotice, Notice } from '../components/Notice'
import { PageHeader } from '../components/PageHeader'
import { useDefaultSiteName } from '../lib/useSiteName'
import { ReviewPolicySection } from '../settings/ReviewPolicySection'
import {
  SITE_NAME_MAX_LENGTH,
  deriveSiteSettingsAccess,
  siteNameRequestValue,
} from '../settings/siteSettingsLogic'

function SiteNameSection({ enabled }: { enabled: boolean }) {
  const { t } = useTranslation()
  const defaultName = useDefaultSiteName()
  const settings = useServerSettings(enabled)
  const update = useUpdateServerSettings()
  // null until the admin edits, so the field shows the stored name without
  // copying server data into state from an effect.
  const [edited, setEdited] = useState<string | null>(null)
  const [saved, setSaved] = useState(false)
  const serverName = settings.data?.site_name ?? null
  const draft = edited ?? serverName ?? ''

  function handleSubmit(event: FormEvent) {
    event.preventDefault()
    setSaved(false)
    update.mutate(
      { site_name: siteNameRequestValue(draft) },
      {
        onSuccess: () => {
          setEdited(null)
          setSaved(true)
        },
      },
    )
  }

  return (
    <section className="space-y-3 py-6" aria-labelledby="site-name-heading">
      <div className="max-w-[60ch]">
        <h2 id="site-name-heading" className="text-base font-semibold text-ink">
          {t('siteSettings.name.title')}
        </h2>
        <p className="mt-1 text-sm text-ink-muted">
          {t('siteSettings.name.hint', { site: defaultName })}
        </p>
      </div>

      {settings.isError ? (
        <ErrorNotice error={settings.error} onRetry={() => void settings.refetch()} />
      ) : (
        <form onSubmit={handleSubmit} className="space-y-3">
          <div className="max-w-md space-y-1.5">
            <label htmlFor="site-name-input" className="block text-sm font-medium text-ink">
              {t('siteSettings.name.label')}
            </label>
            <input
              id="site-name-input"
              type="text"
              value={draft}
              maxLength={SITE_NAME_MAX_LENGTH}
              placeholder={defaultName}
              aria-describedby="site-name-count"
              disabled={settings.isLoading || update.isPending}
              onChange={(event) => {
                setEdited(event.target.value)
                setSaved(false)
              }}
              className="rf-field"
            />
            <p id="site-name-count" className="text-right text-xs text-ink-muted">
              {t('siteSettings.name.count', {
                length: draft.length,
                max: SITE_NAME_MAX_LENGTH,
              })}
            </p>
          </div>

          {serverName && (
            <p className="text-xs text-ink-muted">
              {t('siteSettings.name.current', { site: serverName })}
            </p>
          )}

          <div className="flex flex-wrap items-center gap-3">
            <button
              type="submit"
              disabled={settings.isLoading || update.isPending || !settings.data}
              className="rf-btn rf-btn-primary"
            >
              {update.isPending ? t('settings.saving') : t('settings.save')}
            </button>
            {saved && !update.isPending && (
              <Notice tone="ok">{t('settings.saved')}</Notice>
            )}
            {update.isError && (
              <Notice tone="bad">
                {localizedErrorMessage(update.error, asApiErrorTranslator(t))}
              </Notice>
            )}
          </div>
        </form>
      )}
    </section>
  )
}

export function SiteSettingsPage() {
  const { t } = useTranslation()
  const { data: status, isLoading } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(status?.authenticated))
  const access = deriveSiteSettingsAccess(status, session?.caps)

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="rf-page">
        <PageHeader
          title={t('nav.siteSettings')}
          description={t('siteSettings.subtitle')}
        />
        {isLoading ? (
          <p className="py-6 text-sm text-ink-muted">{t('common.loading')}</p>
        ) : !access.isAdmin ? (
          <div className="py-6">
            <Notice tone="warn">{t('settings.noAccess')}</Notice>
          </div>
        ) : (
          <div className="divide-y divide-border">
            <SiteNameSection enabled={access.isAdmin} />
            <ReviewPolicySection />
          </div>
        )}
      </div>
    </div>
  )
}
