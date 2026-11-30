import { useTranslation } from 'react-i18next'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import { PageHeader } from '../components/PageHeader'
import { AgentTokenManager } from '../settings/AgentTokenManager'
import { ConnectionSamples } from '../settings/ConnectionSamples'
import { OAuthManager } from '../settings/OAuthManager'
import { deriveManageAccess } from '../settings/permissions'
import { deriveSettingsAccess } from '../settings/settingsLogic'

export function AgentsPage() {
  const { t } = useTranslation()
  const { data: status, isLoading } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(status?.authenticated))
  const access = deriveSettingsAccess(status)
  const manage = deriveManageAccess(status, session)
  const origin = window.location.origin

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="rf-page">
        <PageHeader title={t('agents.title')} description={t('agents.description')} />
        {isLoading ? (
          <p className="py-6 text-sm text-ink-muted">{t('common.loading')}</p>
        ) : !manage.agents ? (
          <p className="py-6 text-sm text-ink-muted">{t('settings.noAccess')}</p>
        ) : (
          <div className="divide-y divide-border">
            {access.isInviteMode ? (
              <AgentTokenManager origin={origin} isOwner={access.isOwner} />
            ) : (
              <p className="max-w-[65ch] py-6 text-sm text-ink-muted">
                {t('settings.mcp.tokensSingleMode')}
              </p>
            )}
            <OAuthManager isOwner={access.isOwner} />
            <ConnectionSamples origin={origin} isInviteMode={access.isInviteMode} />
          </div>
        )}
      </div>
    </div>
  )
}
