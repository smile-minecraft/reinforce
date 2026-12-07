import { useMemo, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useNavigate } from 'react-router'
import { asApiErrorTranslator, localizedErrorMessageFor, retryAfterSeconds } from '../api/errors'
import { useRedeemPasswordReset } from '../api/hooks/useAccess'
import { Notice } from '../components/Notice'
import { parseResetToken } from '../lib/authLogic'

/** Redeem a one-time reset link (?token=...) and set a new password. */
export function PasswordResetPage() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const redeem = useRedeemPasswordReset()
  const tokenFromUrl = useMemo(() => parseResetToken(window.location.search), []);
  const [token, setToken] = useState(tokenFromUrl ?? '');
  const [password, setPassword] = useState('');
  const [confirmation, setConfirmation] = useState('');
  const [errorMsg, setErrorMsg] = useState<string | null>(null)
  const [retryIn, setRetryIn] = useState<number | null>(null)
  const mismatch = password.length > 0 && confirmation.length > 0 && password !== confirmation

  async function handleSubmit(event: FormEvent) {
    event.preventDefault()
    setErrorMsg(null)
    setRetryIn(null)
    if (password !== confirmation) {
      setErrorMsg(t('access.password.mismatch'))
      return
    }
    try {
      await redeem.mutateAsync({ token: token.trim(), new_password: password })
      void navigate('/login', { replace: true })
    } catch (err) {
      const secs = retryAfterSeconds(err)
      setRetryIn(secs)
      setErrorMsg(localizedErrorMessageFor(err, asApiErrorTranslator(t), { seconds: secs ?? undefined }))
    }
  }

  return (
    <div className="mx-auto flex max-w-sm flex-col px-5 py-12">
      <div>
        <h1 className="text-2xl font-semibold tracking-tight text-ink">{t('auth.reset.title')}</h1>
        <p className="mt-1.5 text-sm text-ink-muted">{t('auth.reset.subtitle')}</p>
        {errorMsg && (
          <div className="mt-4"><Notice tone="bad">{errorMsg}</Notice></div>
        )}
        <form onSubmit={handleSubmit} className="mt-5 space-y-4">
          <label className="block">
            <span className="text-sm font-medium text-ink">{t('auth.reset.token')}</span>
            <input type="text" required autoComplete="off" value={token} onChange={(e) => setToken(e.target.value)} className="rf-field mt-1.5" />
          </label>
          <label className="block">
            <span className="text-sm font-medium text-ink">{t('auth.password')}</span>
            <input type="password" required autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} className="rf-field mt-1.5" />
          </label>
          <label className="block">
            <span className="text-sm font-medium text-ink">{t('auth.passwordConfirm')}</span>
            <input type="password" required autoComplete="new-password" value={confirmation} onChange={(e) => setConfirmation(e.target.value)} className="rf-field mt-1.5" aria-invalid={mismatch} />
            {mismatch && <span className="mt-1 block text-xs text-bad">{t('access.password.mismatch')}</span>}
          </label>
          <button type="submit" disabled={redeem.isPending} className="rf-btn rf-btn-primary w-full">
            {redeem.isPending ? t('common.loading') : t('auth.reset.submit')}
          </button>
          {retryIn !== null && (
            <p className="text-sm text-warn" aria-live="polite">{t('common.errors.rateLimited', { seconds: retryIn })}</p>
          )}
        </form>
        <div className="mt-4 text-sm">
          <Link to="/login" className="text-accent hover:underline">{t('auth.switchToSignIn')}</Link>
        </div>
      </div>
    </div>
  )
}
