import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ChevronDown } from 'lucide-react'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import { PageHeader } from '../components/PageHeader'
import { AgentTokenManager } from '../settings/AgentTokenManager'
import { ConnectAiAssistant } from '../settings/ConnectAiAssistant'
import { ConnectedAiList } from '../settings/ConnectedAiList'
import { ConnectionSamples } from '../settings/ConnectionSamples'
import { OAuthManager } from '../settings/OAuthManager'
import { deriveManageAccess } from '../lib/authLogic'
import { deriveSettingsAccess } from '../settings/settingsLogic'

export function AgentsPage() {
  const { t } = useTranslation()
  const { data: status, isLoading } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(status?.authenticated))
  const access = deriveSettingsAccess(status, session?.caps)
  const manage = deriveManageAccess(status, session?.caps)
  const [advancedOpen, setAdvancedOpen] = useState(false)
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
            <ConnectAiAssistant origin={origin} isInviteMode={access.isInviteMode} caps={session?.caps} />
            <ConnectedAiList caps={session?.caps} enabled={access.isInviteMode} />
            {access.isOwner && (
              <section className="py-6">
                <h2 className="sr-only">{t('agents.advancedTitle')}</h2>
                <button
                  type="button"
                  aria-expanded={advancedOpen}
                  onClick={() => setAdvancedOpen((open) => !open)}
                  className="rf-btn rf-btn-quiet rounded-control"
                >
                  {t('agents.advancedTitle')}
                  <ChevronDown className={'h-4 w-4 transition-transform ' + (advancedOpen ? 'rotate-180' : '')} aria-hidden="true" />
                </button>
                {advancedOpen && (
                  <div className="mt-2 divide-y divide-border">
                    <p className="py-4 text-sm text-ink-muted">{t('agents.advancedSubtitle')}</p>
                    {access.isInviteMode && <AgentTokenManager origin={origin} />}
                    <OAuthManager isOwner={access.isOwner} />
                    <ConnectionSamples origin={origin} isInviteMode={access.isInviteMode} />
                  </div>
                )}
              </section>
            )}
          </div>
        )}
      </div>
    </div>
  )
}
