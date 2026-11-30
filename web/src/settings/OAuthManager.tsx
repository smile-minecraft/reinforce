import { Plus, Trash2 } from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import {
  useCreateOAuthClient,
  useDeleteOAuthClient,
  useOAuthClients,
  useOAuthGrants,
  useOAuthMeta,
  useRevokeOAuthGrant,
} from '../api/hooks/useOAuth'
import { useSubjectGroups } from '../api/hooks/useSubjectGroups'
import type { CreatedOAuthClient } from '../api/types'
import { Notice } from '../components/Notice'
import { parseConsentScopes } from '../oauth/oauthLogic'
import { CopyButton } from './CopyButton'
import { formatShortTimestamp } from '../triage/proposalHelpers'

export function OAuthManager({ isOwner }: { isOwner: boolean }) {
  const { t } = useTranslation()

  return (
    <section aria-labelledby="oauth-heading" className="space-y-6 py-6">
      <div className="max-w-[60ch]">
        <h2 id="oauth-heading" className="text-base font-semibold text-ink">
          {t('oauth.manage.title')}
        </h2>
        <p className="mt-1 text-sm text-ink-muted">{t('oauth.manage.subtitle')}</p>
      </div>
      <MetaPanel />
      <GrantPanel isOwner={isOwner} />
      <ClientPanel isOwner={isOwner} />
    </section>
  )
}

function MetaPanel() {
  const { t } = useTranslation()
  const meta = useOAuthMeta()

  if (meta.isLoading) {
    return <p className="text-sm text-ink-muted">{t('common.loading')}</p>
  }
  if (meta.isError || !meta.data) {
    return (
      <Notice tone="bad">
        {t('oauth.manage.metaLoadFailed', { message: meta.error?.message ?? '' })}
      </Notice>
    )
  }

  return (
    <div className="space-y-3 rounded-xl bg-canvas p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="text-sm font-semibold text-ink">{t('oauth.manage.metaTitle')}</h3>
        <span
          className={`rounded-full px-2.5 py-1 text-xs font-medium ${
            meta.data.dcr_enabled ? 'bg-ok-soft text-ok' : 'bg-subtle text-ink-muted'
          }`}
        >
          {meta.data.dcr_enabled
            ? t('oauth.manage.dcrEnabled')
            : t('oauth.manage.dcrDisabled')}
        </span>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <code className="min-w-0 flex-1 break-all font-mono text-xs text-ink">
          {meta.data.mcp_url}
        </code>
        <CopyButton value={meta.data.mcp_url} label={t('oauth.manage.copyEndpoint')} />
      </div>
    </div>
  )
}

function ScopeList({ permissions }: { permissions: readonly string[] }) {
  const { t } = useTranslation()
  const scopes = parseConsentScopes(permissions)
  if (scopes.length === 0) return <span>{t('oauth.manage.noScopes')}</span>
  return (
    <>
      {scopes
        .map((scope) => t(`settings.permission.${scope}.name`))
        .join(t('settings.tokens.separator'))}
    </>
  )
}

function GrantPanel({ isOwner }: { isOwner: boolean }) {
  const { t } = useTranslation()
  const grants = useOAuthGrants()
  const groups = useSubjectGroups()
  const revoke = useRevokeOAuthGrant()

  return (
    <section aria-labelledby="oauth-grants-heading" className="space-y-3">
      <h3 id="oauth-grants-heading" className="text-sm font-semibold text-ink">
        {t('oauth.manage.grantsTitle')}
      </h3>
      {grants.isLoading ? (
        <p className="text-sm text-ink-muted">{t('common.loading')}</p>
      ) : grants.isError ? (
        <Notice tone="bad">
          {t('oauth.manage.grantsLoadFailed', { message: grants.error.message })}
        </Notice>
      ) : !grants.data || grants.data.length === 0 ? (
        <p className="rounded-xl bg-canvas px-4 py-5 text-sm text-ink-muted">
          {t('oauth.manage.grantsEmpty')}
        </p>
      ) : (
        <ul className="divide-y divide-border border-y border-border">
          {grants.data.map((grant) => {
            const groupName = grant.subject_group_id
              ? (groups.data?.find((group) => group.id === grant.subject_group_id)?.name ??
                grant.subject_group_id)
              : t('oauth.manage.allSubjects')
            return (
              <li key={grant.id} className="flex flex-wrap items-start justify-between gap-3 py-4">
                <div className="min-w-0 space-y-1">
                  <p className="flex flex-wrap items-center gap-2 text-sm font-semibold text-ink">
                    {grant.client_name ?? grant.client_id}
                    <span className="rounded-full bg-subtle px-2 py-0.5 text-xs font-medium text-ink-muted">
                      {grant.is_dynamic
                        ? t('oauth.manage.dynamic')
                        : t('oauth.manage.static')}
                    </span>
                    {grant.revoked_at && (
                      <span className="rounded-full bg-warn-soft px-2 py-0.5 text-xs font-medium text-warn">
                        {t('oauth.manage.revoked')}
                      </span>
                    )}
                  </p>
                  <p className="break-all font-mono text-xs text-ink-muted">{grant.client_id}</p>
                  <p className="text-sm text-ink-muted">
                    <ScopeList permissions={grant.permissions} />
                  </p>
                  <p className="text-xs text-ink-muted">
                    {groupName}
                    {t('settings.tokens.separator')}
                    {t('oauth.manage.createdAt', {
                      time: formatShortTimestamp(grant.created_at),
                    })}
                    {t('settings.tokens.separator')}
                    {grant.last_used_at
                      ? t('oauth.manage.lastUsed', {
                          time: formatShortTimestamp(grant.last_used_at),
                        })
                      : t('oauth.manage.neverUsed')}
                  </p>
                </div>
                <button
                  type="button"
                  disabled={!isOwner || Boolean(grant.revoked_at) || revoke.isPending}
                  onClick={() => revoke.mutate(grant.id)}
                  className="rf-btn rf-btn-quiet text-bad"
                >
                  {revoke.isPending
                    ? t('oauth.manage.revoking')
                    : t('oauth.manage.revoke')}
                </button>
              </li>
            )
          })}
        </ul>
      )}
      {revoke.isError && (
        <Notice tone="bad">
          {t('oauth.manage.revokeFailed', { message: revoke.error.message })}
        </Notice>
      )}
    </section>
  )
}

function ClientPanel({ isOwner }: { isOwner: boolean }) {
  const { t } = useTranslation()
  const clients = useOAuthClients()
  const remove = useDeleteOAuthClient()
  const [creating, setCreating] = useState(false)
  const [created, setCreated] = useState<CreatedOAuthClient | null>(null)

  return (
    <section aria-labelledby="oauth-clients-heading" className="space-y-3">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="max-w-[60ch]">
          <h3 id="oauth-clients-heading" className="text-sm font-semibold text-ink">
            {t('oauth.manage.clientsTitle')}
          </h3>
          <p className="mt-1 text-sm text-ink-muted">{t('oauth.manage.clientsSubtitle')}</p>
        </div>
        {isOwner && !creating && (
          <button
            type="button"
            onClick={() => setCreating(true)}
            className="rf-btn rf-btn-primary"
          >
            <Plus className="h-4 w-4" />
            {t('oauth.manage.create')}
          </button>
        )}
      </div>

      {creating && (
        <CreateClientForm
          onCancel={() => setCreating(false)}
          onCreated={(client) => {
            setCreated(client)
            setCreating(false)
          }}
        />
      )}

      {created && (
        <div role="status" className="space-y-3 rounded-xl bg-warn-soft p-4 text-sm text-ink">
          <p className="font-medium">{t('oauth.manage.createdNotice')}</p>
          <CredentialField
            label={t('oauth.manage.clientIdLabel')}
            value={created.client_id}
            copyLabel={t('oauth.manage.copyClientId')}
          />
          {created.client_secret && (
            <CredentialField
              label={t('oauth.manage.clientSecretLabel')}
              value={created.client_secret}
              copyLabel={t('oauth.manage.copyClientSecret')}
            />
          )}
          <button
            type="button"
            onClick={() => setCreated(null)}
            className="rf-btn rf-btn-quiet"
          >
            {t('oauth.manage.dismiss')}
          </button>
        </div>
      )}

      {clients.isLoading ? (
        <p className="text-sm text-ink-muted">{t('common.loading')}</p>
      ) : clients.isError ? (
        <Notice tone="bad">
          {t('oauth.manage.clientsLoadFailed', { message: clients.error.message })}
        </Notice>
      ) : !clients.data || clients.data.length === 0 ? (
        !creating && (
          <p className="rounded-xl bg-canvas px-4 py-5 text-sm text-ink-muted">
            {t('oauth.manage.clientsEmpty')}
          </p>
        )
      ) : (
        <ul className="divide-y divide-border border-y border-border">
          {clients.data.map((client) => (
            <li key={client.client_id} className="flex flex-wrap items-start justify-between gap-3 py-4">
              <div className="min-w-0 space-y-1">
                <p className="flex flex-wrap items-center gap-2 text-sm font-semibold text-ink">
                  {client.name}
                  {client.is_confidential && (
                    <span className="rounded-full bg-subtle px-2 py-0.5 text-xs font-medium text-ink-muted">
                      {t('oauth.manage.confidential')}
                    </span>
                  )}
                </p>
                <p className="break-all font-mono text-xs text-ink-muted">{client.client_id}</p>
                <ul className="space-y-0.5">
                  {client.redirect_uris.map((uri) => (
                    <li key={uri} className="break-all text-xs text-ink-muted">
                      {uri}
                    </li>
                  ))}
                </ul>
                <p className="text-xs text-ink-muted">
                  {t('oauth.manage.createdAt', { time: formatShortTimestamp(client.created_at) })}
                </p>
              </div>
              <button
                type="button"
                disabled={!isOwner || remove.isPending}
                onClick={() => {
                  remove.mutate(client.client_id, {
                    onSuccess: () => {
                      if (created?.client_id === client.client_id) setCreated(null)
                    },
                  })
                }}
                className="rf-btn rf-btn-quiet text-bad"
              >
                <Trash2 className="h-4 w-4" />
                {remove.isPending ? t('oauth.manage.deleting') : t('oauth.manage.delete')}
              </button>
            </li>
          ))}
        </ul>
      )}
      {remove.isError && (
        <Notice tone="bad">
          {t('oauth.manage.deleteFailed', { message: remove.error.message })}
        </Notice>
      )}
    </section>
  )
}

function CredentialField({
  label,
  value,
  copyLabel,
}: {
  label: string
  value: string
  copyLabel: string
}) {
  return (
    <div className="flex flex-wrap items-center gap-2">
      <span className="w-28 shrink-0 text-xs font-medium text-ink-muted">{label}</span>
      <input
        readOnly
        value={value}
        aria-label={label}
        onFocus={(event) => event.currentTarget.select()}
        className="rf-field min-w-0 flex-1 font-mono text-xs"
      />
      <CopyButton value={value} label={copyLabel} variant="solid" />
    </div>
  )
}

function CreateClientForm({
  onCancel,
  onCreated,
}: {
  onCancel: () => void
  onCreated: (client: CreatedOAuthClient) => void
}) {
  const { t } = useTranslation()
  const nameId = useId()
  const urisId = useId()
  const confidentialId = useId()
  const create = useCreateOAuthClient()
  const [name, setName] = useState('')
  const [redirectUris, setRedirectUris] = useState('')
  const [confidential, setConfidential] = useState(true)

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const uris = redirectUris
      .split('\n')
      .map((uri) => uri.trim())
      .filter(Boolean)
    const trimmedName = name.trim()
    if (!trimmedName || uris.length === 0) return
    create.mutate(
      { name: trimmedName, redirect_uris: uris, is_confidential: confidential },
      { onSuccess: onCreated },
    )
  }

  return (
    <form onSubmit={submit} className="space-y-4 rounded-xl bg-canvas p-5">
      <div className="space-y-1.5">
        <label htmlFor={nameId} className="block text-sm font-medium text-ink">
          {t('oauth.manage.nameLabel')}
        </label>
        <input
          id={nameId}
          autoFocus
          type="text"
          required
          maxLength={120}
          value={name}
          onChange={(event) => setName(event.target.value)}
          placeholder={t('oauth.manage.namePlaceholder')}
          className="rf-field max-w-sm"
        />
      </div>
      <div className="space-y-1.5">
        <label htmlFor={urisId} className="block text-sm font-medium text-ink">
          {t('oauth.manage.redirectUrisLabel')}
        </label>
        <textarea
          id={urisId}
          required
          rows={3}
          value={redirectUris}
          onChange={(event) => setRedirectUris(event.target.value)}
          className="rf-field max-w-xl"
        />
        <p className="text-xs text-ink-muted">{t('oauth.manage.redirectUrisHint')}</p>
      </div>
      <label htmlFor={confidentialId} className="flex items-start gap-2 text-sm text-ink">
        <input
          id={confidentialId}
          type="checkbox"
          checked={confidential}
          onChange={(event) => setConfidential(event.target.checked)}
          className="mt-0.5 h-4 w-4 shrink-0 accent-accent"
        />
        <span>
          {t('oauth.manage.confidentialLabel')}
          <span className="mt-0.5 block text-xs text-ink-muted">
            {t('oauth.manage.confidentialHint')}
          </span>
        </span>
      </label>
      {create.isError && (
        <Notice tone="bad">
          {t('oauth.manage.createFailed', { message: create.error.message })}
        </Notice>
      )}
      <div className="flex flex-wrap gap-2">
        <button type="submit" disabled={create.isPending} className="rf-btn rf-btn-primary">
          {create.isPending ? t('oauth.manage.creating') : t('oauth.manage.create')}
        </button>
        <button type="button" onClick={onCancel} className="rf-btn rf-btn-quiet">
          {t('common.cancel')}
        </button>
      </div>
    </form>
  )
}
