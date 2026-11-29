import { useTranslation } from 'react-i18next'
import { useAuthStatus } from '../api/hooks/useAuth'
import { PageHeader } from '../components/PageHeader'
import { PluginsSection } from '../settings/PluginsSection'
import { deriveSettingsAccess } from '../settings/settingsLogic'

export function PluginsPage() {
  const { t } = useTranslation()
  const { data: status, isLoading } = useAuthStatus()
  const access = deriveSettingsAccess(status)
  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="rf-page">
        <PageHeader
          title={t('settings.plugins.title')}
          description={t('settings.plugins.subtitle')}
        />
        {isLoading ? (
          <p className="py-6 text-sm text-ink-muted">{t('common.loading')}</p>
        ) : access.isOwner ? (
          <PluginsSection />
        ) : (
          <p className="py-6 text-sm text-ink-muted">{t('settings.noAccess')}</p>
        )}
      </div>
    </div>
  )
}
