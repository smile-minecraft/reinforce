import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useNavigate } from 'react-router'
import { asApiErrorTranslator, localizedErrorMessageFor, retryAfterSeconds } from '../api/errors'
import { useAuthStatus, useLogin, useRegister } from '../api/hooks/useAuth'
import { Notice } from '../components/Notice'
import { useSiteName } from '../lib/useSiteName'
import { resolveLoginRedirect } from '../oauth/oauthLogic'

/** The invite link an owner shares ends on this page as `?invite=<code>`. */
function inviteCodeFromUrl(): string {
  if (typeof window === 'undefined') return ''
  return new URLSearchParams(window.location.search).get('invite')?.trim() ?? ''
}

export function LoginPage() {
  const { t } = useTranslation()
  const siteName = useSiteName()
  const navigate = useNavigate()
  const loginRedirect = resolveLoginRedirect(
    new URLSearchParams(window.location.search).get('return_to'),
  )
  const { data: status } = useAuthStatus()
  const login = useLogin()
  const register = useRegister()

  // An invite link opens the registration form with the code already filled in.
  const [mode, setMode] = useState<'login' | 'register'>(() =>
    inviteCodeFromUrl() ? 'register' : 'login',
  )
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [inviteCode, setInviteCode] = useState(inviteCodeFromUrl)
  const [notice, setNotice] = useState<string | null>(() =>
    inviteCodeFromUrl() ? t('auth.invitePrefilled') : null,
  )
  const [errorMsg, setErrorMsg] = useState<string | null>(null)
  const [retryIn, setRetryIn] = useState<number | null>(null)

  async function handleSubmit(event: FormEvent) {
    event.preventDefault()
    setErrorMsg(null)
    setRetryIn(null)
    setNotice(null)
    try {
      if (mode === 'login') {
        await login.mutateAsync({ username, password })
        if (loginRedirect.kind === 'full_page') {
          window.location.assign(loginRedirect.path)
          return
        }
        void navigate(loginRedirect.path, { replace: true })
      } else {
        await register.mutateAsync({ invite_code: inviteCode, username, password })
        // Server auto-signs-in after registration; go straight in.
        if (loginRedirect.kind === 'full_page') {
          window.location.assign(loginRedirect.path)
          return
        }
        void navigate(loginRedirect.path, { replace: true })
      }
    } catch (err) {
      const secs = retryAfterSeconds(err)
      setRetryIn(secs)
      setErrorMsg(localizedErrorMessageFor(err, asApiErrorTranslator(t), { seconds: secs ?? undefined }))
    }
  }

  return (
    <div className="mx-auto flex max-w-sm flex-col px-5 py-12">
      <div>
        <h1 className="text-2xl font-semibold tracking-tight text-ink">
          {mode === 'login' ? t('auth.titleSignIn', { site: siteName }) : t('auth.titleRegister')}
        </h1>
        <p className="mt-1.5 text-sm text-ink-muted">{t('auth.subtitleInvite')}</p>

        {status?.needs_owner_setup && (
          <div className="mt-4"><Notice tone="warn">
            {t('auth.needsOwnerSetup')}
          </Notice></div>
        )}

        {notice && (
          <div className="mt-4"><Notice tone="ok">{notice}</Notice></div>
        )}

        {errorMsg && (
          <div className="mt-4"><Notice tone="bad">{errorMsg}</Notice></div>
        )}

        {mode === 'login' && (
          <div className="mt-3 text-right text-sm">
            <Link to="/reset-password" className="text-accent hover:underline">
              {t('auth.forgotPassword')}
            </Link>
          </div>
        )}

        <form onSubmit={handleSubmit} className="mt-5 space-y-4">
          {mode === 'register' && (
            <label className="block">
              <span className="text-sm font-medium text-ink">{t('auth.inviteCode')}</span>
              <input
                type="text"
                required
                value={inviteCode}
                onChange={(e) => setInviteCode(e.target.value)}
                className="rf-field mt-1.5"
              />
            </label>
          )}

          <label className="block">
            <span className="text-sm font-medium text-ink">{t('auth.username')}</span>
            <input
              type="text"
              required
              autoComplete="username"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              className="rf-field mt-1.5"
            />
          </label>

          <label className="block">
            <span className="text-sm font-medium text-ink">{t('auth.password')}</span>
            <input
              type="password"
              required
              autoComplete={mode === 'login' ? 'current-password' : 'new-password'}
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              className="rf-field mt-1.5"
            />
          </label>

          <button
            type="submit"
            disabled={login.isPending || register.isPending}
            className="rf-btn rf-btn-primary w-full"
          >
            {mode === 'login' ? t('auth.submitSignIn') : t('auth.submitRegister')}
          </button>

          {retryIn !== null && (
            <p className="text-sm text-warn" aria-live="polite">
              {t('common.errors.rateLimited', { seconds: retryIn })}
            </p>
          )}
        </form>

        <button
          type="button"
          onClick={() => {
            setMode(mode === 'login' ? 'register' : 'login')
            setErrorMsg(null)
          }}
          className="rf-btn rf-btn-ghost mt-3 w-full"
        >
          {mode === 'login' ? t('auth.switchToRegister') : t('auth.switchToSignIn')}
        </button>
      </div>
    </div>
  )
}
