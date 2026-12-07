import { LogIn, LogOut, Monitor, Moon, Sun } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { useAuthSession, useAuthStatus, useLogout, useMeta } from '../api/hooks/useAuth'
import { useTheme, type ThemePreference } from '../components/themeContext'
import { SUPPORTED_LANGUAGES, type Language } from '../i18n'
import { PageHeader } from '../components/PageHeader'
import { ReviewPolicySection } from '../settings/ReviewPolicySection'
import { ChangePasswordSection } from '../settings/ChangePasswordSection'
import { deriveSettingsAccess } from '../settings/settingsLogic'
import { useWorkspace } from '../workspace/workspaceContextValue'

const THEME_OPTIONS: Array<{ id: ThemePreference; icon: typeof Sun; key: string }> = [
  { id: 'system', icon: Monitor, key: 'app.themeSystem' },
  { id: 'light', icon: Sun, key: 'app.themeLight' },
  { id: 'dark', icon: Moon, key: 'app.themeDark' },
]

export function SettingsPage() {
  const { t, i18n } = useTranslation()
  const { preference, setPreference } = useTheme()
  const { displayName, setDisplayName } = useWorkspace()
  const { data: authStatus } = useAuthStatus()
  const { data: meta } = useMeta()
  const logout = useLogout()
  const { data: session } = useAuthSession(Boolean(authStatus?.authenticated))
  const access = deriveSettingsAccess(authStatus, session?.caps)

  const [nameInput, setNameInput] = useState(displayName)

  function handleSaveName() {
    setDisplayName(nameInput)
  }

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="rf-page">
        <PageHeader
          title={t('workspace.settings.title')}
          description={t('workspace.settings.subtitle')}
        />
        <div className="divide-y divide-border">

        {/* Display Name */}
        <section className="space-y-3 py-6">
          <h2 className="text-base font-semibold text-ink">
            <label htmlFor="settings-display-name">{t('workspace.settings.displayName')}</label>
          </h2>
          <div className="flex gap-2">
            <input
              type="text"
              value={nameInput}
              onChange={(e) => setNameInput(e.target.value)}
              placeholder={t('workspace.settings.displayNamePlaceholder')}
              id="settings-display-name"
              className="rf-field max-w-sm"
            />
            <button
              type="button"
              onClick={handleSaveName}
              className="rf-btn rf-btn-primary"
            >
              {t('settings.save')}
            </button>
          </div>
        </section>

        {/* Appearance */}
        <section className="space-y-3 py-6">
          <h2 className="text-base font-semibold text-ink">{t('workspace.settings.appearance')}</h2>
          <div className="rf-segments">
            {THEME_OPTIONS.map(({ id, icon: Icon, key }) => {
              const active = preference === id
              return (
                <button
                  key={id}
                  type="button"
                  onClick={() => setPreference(id)}
                  aria-pressed={active}
                >
                  <Icon className="h-4 w-4" />
                  <span>{t(key)}</span>
                </button>
              )
            })}
          </div>
        </section>

        {/* Language */}
        <section className="space-y-3 py-6">
          <h2 className="flex items-center gap-2 text-base font-semibold text-ink">
            <span>{t('workspace.settings.language')}</span>
          </h2>
          <div className="rf-segments">
            {SUPPORTED_LANGUAGES.map((lang: Language) => {
              const active = i18n.language === lang
              return (
                <button
                  key={lang}
                  type="button"
                  onClick={() => void i18n.changeLanguage(lang)}
                  aria-pressed={active}
                >
                  {lang === 'zh-TW' ? '繁體中文（台灣）' : 'English'}
                </button>
              )
            })}
          </div>
        </section>

        {/* Account & Version */}
        <section className="space-y-3 py-6">
          <div className="flex items-center justify-between">
            <h2 className="text-base font-semibold text-ink">{t('workspace.settings.account')}</h2>
            {meta?.version && (
              <span className="text-sm text-ink-muted">
                Reinforce v{meta.version}
              </span>
            )}
          </div>

          {authStatus?.auth_mode === 'invite' ? (
            authStatus.authenticated ? (
              <button
                type="button"
                onClick={() => logout.mutate()}
                className="rf-btn rf-btn-quiet"
              >
                <LogOut className="h-3.5 w-3.5" />
                <span>{t('nav.signOut')}</span>
              </button>
            ) : (
              <Link
                to="/login"
                className="rf-btn rf-btn-primary"
              >
                <LogIn className="h-3.5 w-3.5" />
                <span>{t('nav.signIn')}</span>
              </Link>
            )
          ) : (
            <p className="text-xs text-ink-muted">{t('settings.singleMode')}</p>
          )}
        </section>

        {authStatus?.auth_mode === 'invite' && authStatus.authenticated && (
          <ChangePasswordSection />
        )}

        {access.isInviteMode && access.isOwner && <ReviewPolicySection />}
        </div>
      </div>
    </div>
  )
}
