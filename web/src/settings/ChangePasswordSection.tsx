import { KeyRound } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useChangePassword } from '../api/hooks/useAccess'
import { Notice } from '../components/Notice'
import { validatePasswordForm } from '../settings/accessLogic'

export function ChangePasswordSection() {
  const { t } = useTranslation()
  const changePassword = useChangePassword()
  const [currentPassword, setCurrentPassword] = useState('')
  const [newPassword, setNewPassword] = useState('')
  const [confirmation, setConfirmation] = useState('')
  const [errorField, setErrorField] = useState<'current' | 'new' | 'confirm' | null>(null)
  const [feedback, setFeedback] = useState<{ tone: 'ok' | 'bad'; text: string } | null>(null)

  async function submit() {
    setFeedback(null)
    const invalid = validatePasswordForm(currentPassword, newPassword, confirmation)
    setErrorField(invalid)
    if (invalid) return
    try {
      await changePassword.mutateAsync({
        current_password: currentPassword,
        new_password: newPassword,
      })
      setCurrentPassword('')
      setNewPassword('')
      setConfirmation('')
      setFeedback({ tone: 'ok', text: t('access.password.changed') })
    } catch {
      setFeedback({ tone: 'bad', text: t('access.password.failed') })
    }
  }

  return (
    <section className="space-y-3 py-6">
      <h2 className="flex items-center gap-2 text-base font-semibold text-ink">
        <KeyRound className="h-4 w-4 shrink-0" />
        {t('access.password.title')}
      </h2>
      <p className="text-sm text-ink-muted">{t('access.password.subtitle')} {t('access.password.hint')}</p>
      <div className="grid max-w-xl gap-3">
        <label className="block space-y-1 text-sm">
          <span className="font-medium">{t('access.password.current')}</span>
          <input
            type="password"
            autoComplete="current-password"
            value={currentPassword}
            aria-invalid={errorField === 'current'}
            onChange={(e) => setCurrentPassword(e.target.value)}
            className="rf-field"
          />
          {errorField === 'current' && (
            <span className="text-xs text-bad">{t('access.password.currentRequired')}</span>
          )}
        </label>
        <label className="block space-y-1 text-sm">
          <span className="font-medium">{t('access.password.new')}</span>
          <input
            type="password"
            autoComplete="new-password"
            value={newPassword}
            aria-invalid={errorField === 'new'}
            onChange={(e) => setNewPassword(e.target.value)}
            className="rf-field"
          />
          {errorField === 'new' && (
            <span className="text-xs text-bad">{t('access.password.length')}</span>
          )}
        </label>
        <label className="block space-y-1 text-sm">
          <span className="font-medium">{t('access.password.confirm')}</span>
          <input
            type="password"
            autoComplete="new-password"
            value={confirmation}
            aria-invalid={errorField === 'confirm'}
            onChange={(e) => setConfirmation(e.target.value)}
            className="rf-field"
          />
          {errorField === 'confirm' && (
            <span className="text-xs text-bad">{t('access.password.mismatch')}</span>
          )}
        </label>
        <div>
          <button
            type="button"
            disabled={changePassword.isPending}
            onClick={() => void submit()}
            className="rf-btn rf-btn-primary"
          >
            {changePassword.isPending ? t('common.loading') : t('access.password.submit')}
          </button>
        </div>
        {feedback && <Notice tone={feedback.tone}>{feedback.text}</Notice>}
      </div>
    </section>
  )
}
