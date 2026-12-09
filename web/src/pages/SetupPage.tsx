import { useEffect, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { useNavigate } from 'react-router'
import { asApiErrorTranslator, localizedErrorMessageFor, retryAfterSeconds } from '../api/errors'
import { useSetupAdmin } from '../api/hooks/useAccess'
import { Notice } from '../components/Notice'
import { useSiteName } from '../lib/useSiteName'

/** First-run setup: create the first administrator with a setup token. */
export function SetupPage() {
  const { t } = useTranslation()
  const siteName = useSiteName()
  const navigate = useNavigate()
  const setup = useSetupAdmin()
  const [setupToken, setSetupToken] = useState('')
  const [username, setUsername] = useState('')
  const [displayName, setDisplayName] = useState('')
  const [password, setPassword] = useState('')
  const [errorMsg, setErrorMsg] = useState<string | null>(null)
  const [retryIn, setRetryIn] = useState<number | null>(null)

  useEffect(() => {
    const fromUrl = new URLSearchParams(window.location.search).get('setup_token')?.trim()
    if (fromUrl) setSetupToken(fromUrl)
  }, [])

  async function handleSubmit(event: FormEvent) {
    event.preventDefault()
    setErrorMsg(null)
    setRetryIn(null)
    try {
      await setup.mutateAsync({
        setup_token: setupToken.trim(),
        username: username.trim(),
        ...(displayName.trim() ? { display_name: displayName.trim() } : {}),
        password,
      })
      void navigate('/', { replace: true })
    } catch (err) {
      const secs = retryAfterSeconds(err)
      setRetryIn(secs)
      setErrorMsg(localizedErrorMessageFor(err, asApiErrorTranslator(t), { seconds: secs ?? undefined }))
    }
  }

  return (
    <div className="mx-auto flex max-w-sm flex-col px-5 py-12">
      <div>
        <h1 className="text-2xl font-semibold tracking-tight text-ink">{t('auth.setup.title')}</h1>
        <p className="mt-1.5 text-sm text-ink-muted">{t('auth.setup.subtitle', { site: siteName })}</p>
        {errorMsg && (
          <div className="mt-4"><Notice tone="bad">{errorMsg}</Notice></div>
        )}
        <form onSubmit={handleSubmit} className="mt-5 space-y-4">
          <label className="block">
            <span className="text-sm font-medium text-ink">{t('auth.setup.token')}</span>
            <input type="text" required autoComplete="off" value={setupToken} onChange={(e) => setSetupToken(e.target.value)} className="rf-field mt-1.5" />
          </label>
          <label className="block">
            <span className="text-sm font-medium text-ink">{t('auth.username')}</span>
            <input type="text" required autoComplete="username" value={username} onChange={(e) => setUsername(e.target.value)} className="rf-field mt-1.5" />
          </label>
          <label className="block">
            <span className="text-sm font-medium text-ink">{t('auth.displayName')}</span>
            <input type="text" autoComplete="name" value={displayName} onChange={(e) => setDisplayName(e.target.value)} className="rf-field mt-1.5" />
          </label>
          <label className="block">
            <span className="text-sm font-medium text-ink">{t('auth.password')}</span>
            <input type="password" required autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} className="rf-field mt-1.5" />
          </label>
          <button type="submit" disabled={setup.isPending} className="rf-btn rf-btn-primary w-full">
            {setup.isPending ? t('common.loading') : t('auth.setup.submit')}
          </button>
          {retryIn !== null && (
            <p className="text-sm text-warn" aria-live="polite">{t('common.errors.rateLimited', { seconds: retryIn })}</p>
          )}
        </form>
      </div>
    </div>
  )
}
