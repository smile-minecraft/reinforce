import { ShieldCheck, ShieldX } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { AgentPermission } from '../api/types'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import { useOAuthAuthorizeContext, useSubmitOAuthAuthorization } from '../api/hooks/useOAuth'
import { Notice } from '../components/Notice'
import { useSiteName } from '../lib/useSiteName'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import { Pill } from '../components/Pill'
import {
  buildOAuthAuthorizationRequest,
  consentScopes,
  parseConsentScopes,
  toggleConsentScope,
} from '../oauth/oauthLogic'
import { permissionHintKey, permissionLabelKey } from '../settings/permissions'
import { deriveSettingsAccess } from '../settings/settingsLogic'


interface ConsentSelection {
  key: string
  permissions: AgentPermission[]
  subjectGroupId: string
}

export function OAuthConsentPage() {
  const { t } = useTranslation()
  const siteName = useSiteName()
  const search = window.location.search
  const context = useOAuthAuthorizeContext(search)
  const submit = useSubmitOAuthAuthorization()
  const { data: status } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(status?.authenticated))
  const isOwner = deriveSettingsAccess(status, session?.caps).isOwner
  const [selection, setSelection] = useState<ConsentSelection | null>(null)
  const [error, setError] = useState<string | null>(null)

  const data = context.data
  const selectionKey = data ? `${data.client.client_id}:${data.state}` : ''
  const active: ConsentSelection =
    data && selection?.key === selectionKey
      ? selection
      : {
          key: selectionKey,
          permissions: data ? consentScopes(data) : [],
          subjectGroupId: '',
        }
  const { permissions, subjectGroupId } = active

  const availableScopes = useMemo(() => {
    if (!data) return []
    return parseConsentScopes(data.allowed_scopes).filter(
      (scope) => scope !== 'review' || isOwner,
    )
  }, [data, isOwner])

  function decide(decision: 'approve' | 'deny') {
    if (!data) return
    setError(null)
    submit.mutate(
      buildOAuthAuthorizationRequest({
        context: data,
        decision,
        permissions: decision === 'approve' ? permissions : [],
        subjectGroupId,
      }),
      {
        onSuccess: (response) => {
          window.location.assign(response.redirect_to)
        },
        onError: (err) => setError(localizedErrorMessage(err, asApiErrorTranslator(t))),
      },
    )
  }

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="mx-auto max-w-2xl px-5 py-12">
        <h1 className="text-2xl font-semibold tracking-tight text-ink">
          {t('oauth.consent.title')}
        </h1>
        <p className="mt-1.5 text-sm text-ink-muted">{t('oauth.consent.subtitle', { site: siteName })}</p>

        {context.isLoading ? (
          <p className="py-8 text-sm text-ink-muted">{t('common.loading')}</p>
        ) : context.isError ? (
          <div className="mt-6 space-y-3">
            <Notice tone="bad">
              {t('oauth.consent.loadFailed')}
            </Notice>
            <button
              type="button"
              onClick={() => void context.refetch()}
              className="rf-btn rf-btn-quiet"
            >
              {t('common.retry')}
            </button>
          </div>
        ) : data ? (
          <div className="mt-6 space-y-6">
            <section className="space-y-3 rounded-block border border-border bg-surface p-5">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0">
                  <p className="text-xs font-medium uppercase tracking-wide text-ink-muted">
                    {t('oauth.consent.application')}
                  </p>
                  <p className="mt-1 break-words text-lg font-semibold text-ink">
                    {data.client.name}
                  </p>
                  <p className="mt-1 break-all font-mono text-xs text-ink-muted">
                    {data.client.client_id}
                  </p>
                </div>
                <Pill>
                  {data.client.is_dynamic
                    ? t('oauth.consent.dynamic')
                    : t('oauth.consent.static')}
                </Pill>
              </div>
              <p className="text-sm text-ink-muted">
                {t('oauth.consent.redirectOrigin', { origin: data.client.redirect_origin })}
              </p>
              {data.resource && (
                <p className="break-all text-xs text-ink-muted">
                  {t('oauth.consent.resource', { resource: data.resource })}
                </p>
              )}
            </section>

            <section aria-labelledby="oauth-scopes-heading" className="space-y-3">
              <h2 id="oauth-scopes-heading" className="text-base font-semibold text-ink">
                {t('oauth.consent.permissions')}
              </h2>
              <p className="text-sm text-ink-muted">{t('oauth.consent.permissionsHint')}</p>
              <div className="divide-y divide-border rounded-block border border-border bg-surface">
                {availableScopes.length === 0 ? (
                  <p className="p-4 text-sm text-ink-muted">{t('oauth.consent.noScopes')}</p>
                ) : (
                  availableScopes.map((scope) => (
                    <label key={scope} className="flex cursor-pointer gap-3 p-4">
                      <input
                        type="checkbox"
                        checked={permissions.includes(scope)}
                        disabled={scope === 'read'}
                        onChange={() =>
                          setSelection({
                            key: selectionKey,
                            permissions: toggleConsentScope(
                              permissions,
                              scope,
                              availableScopes,
                            ),
                            subjectGroupId,
                          })
                        }
                        className="mt-0.5 h-4 w-4 shrink-0 accent-accent"
                      />
                      <span className="min-w-0 space-y-1">
                        <span className="flex flex-wrap items-center gap-2 text-sm font-medium text-ink">
                          {t(permissionLabelKey(scope))}
                          {(scope === 'review' || scope === 'admin') && (
                            <Pill tone="warn">{t('oauth.consent.sensitive')}</Pill>
                          )}
                        </span>
                        <span className="block text-xs text-ink-muted">
                          {t(permissionHintKey(scope))}
                        </span>
                      </span>
                    </label>
                  ))
                )}
              </div>
            </section>

            {data.subject_groups.length > 0 && (
              <section className="space-y-1.5">
                <label htmlFor="oauth-subject-group" className="block text-sm font-medium text-ink">
                  {t('oauth.consent.subjectGroup')}
                </label>
                <select
                  id="oauth-subject-group"
                  value={subjectGroupId}
                  onChange={(event) =>
                    setSelection({
                      key: selectionKey,
                      permissions,
                      subjectGroupId: event.target.value,
                    })
                  }
                  className="rf-field max-w-sm"
                >
                  <option value="">{t('oauth.consent.allSubjects')}</option>
                  {data.subject_groups.map((group) => (
                    <option key={group.id} value={group.id}>
                      {group.name}
                    </option>
                  ))}
                </select>
                <p className="text-xs text-ink-muted">{t('oauth.consent.subjectGroupHint')}</p>
              </section>
            )}

            {error && <Notice tone="bad">{error}</Notice>}

            <div className="flex flex-wrap gap-3 border-t border-border pt-5">
              <button
                type="button"
                disabled={submit.isPending}
                onClick={() => decide('approve')}
                className="rf-btn rf-btn-primary"
              >
                <ShieldCheck className="h-4 w-4" />
                {submit.isPending
                  ? t('oauth.consent.submitting')
                  : t('oauth.consent.approve')}
              </button>
              <button
                type="button"
                disabled={submit.isPending}
                onClick={() => decide('deny')}
                className="rf-btn rf-btn-quiet text-bad"
              >
                <ShieldX className="h-4 w-4" />
                {t('oauth.consent.deny')}
              </button>
            </div>
          </div>
        ) : null}
      </div>
    </div>
  )
}
