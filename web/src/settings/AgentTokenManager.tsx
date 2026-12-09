import { useId, useState, type SubmitEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Plus, TriangleAlert } from 'lucide-react'
import {
  useAgentTokens,
  useCreateAgentToken,
  useRevokeAgentToken,
  useUpdateAgentToken,
} from '../api/hooks/useAgentTokens'
import { useAuthSession } from '../api/hooks/useAuth'
import { formatDateTimeFull } from '../lib/format'
import type { AgentTokenSummary, CreatedAgentToken } from '../api/types'

import { CopyButton } from './CopyButton'
import { TokenPermissionFields } from './TokenPermissionFields'
import { AGENT_PERMISSIONS, constrainPermissions, grantablePermissions, permissionLabelKey, type AgentPermission } from './permissions'
import { buildHttpConfig } from './settingsLogic'

export function AgentTokenManager({ origin }: { origin: string }) {
  const { t } = useTranslation()
  const { data: session } = useAuthSession(true)
  const caps = session?.caps
  const tokens = useAgentTokens(true)
  const [creating, setCreating] = useState(false)
  const [created, setCreated] = useState<CreatedAgentToken | null>(null)
  const [openId, setOpenId] = useState<string | null>(null)
  const list = tokens.data?.tokens ?? []

  return (
    <section aria-labelledby="agent-tokens-heading" className="space-y-4 py-6">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="max-w-[60ch]">
          <h2 id="agent-tokens-heading" className="text-base font-semibold text-ink">
            {t('settings.tokens.title')}
          </h2>
          <p className="mt-1 text-sm text-ink-muted">{t('settings.tokens.subtitle')}</p>
        </div>
        {!creating && (
          <button type="button" onClick={() => setCreating(true)} className="rf-btn rf-btn-primary">
            <Plus className="h-4 w-4" />
            {t('settings.tokens.create')}
          </button>
        )}
      </div>

      {creating && (
        <CreateTokenForm
          caps={caps}
          onCancel={() => setCreating(false)}
          onCreated={(token) => {
            setCreated(token)
            setCreating(false)
          }}
        />
      )}

      {created && (
        <div role="status" className="space-y-3 rounded-block bg-warn-soft p-4 text-sm text-ink">
          <p className="flex items-start gap-2 font-medium">
            <TriangleAlert className="mt-0.5 h-4 w-4 shrink-0 text-warn" />
            {t('settings.tokens.createdNotice', {
              name: created.name ?? t('settings.tokens.unnamed'),
            })}
          </p>
          <input
            readOnly
            value={created.token}
            aria-label={t('settings.tokens.plaintextLabel')}
            onFocus={(event) => event.currentTarget.select()}
            className="rf-field font-mono text-xs"
          />
          <div className="flex flex-wrap gap-2">
            <CopyButton value={created.token} label={t('settings.tokens.copyToken')} variant="solid" />
            <CopyButton
              value={buildHttpConfig(origin, true, created.token)}
              label={t('settings.tokens.copyConfig')}
            />
            <button type="button" onClick={() => setCreated(null)} className="rf-btn rf-btn-quiet">
              {t('settings.tokens.dismiss')}
            </button>
          </div>
        </div>
      )}

      {tokens.isLoading ? (
        <p className="text-sm text-ink-muted">{t('common.loading')}</p>
      ) : tokens.isError ? (
        <div role="alert" className="flex flex-wrap items-center gap-3 text-sm text-bad">
          <span>{t('settings.tokens.loadFailed', { message: tokens.error.message })}</span>
          <button
            type="button"
            onClick={() => void tokens.refetch()}
            className="rf-btn rf-btn-quiet"
          >
            {t('common.retry')}
          </button>
        </div>
      ) : list.length === 0 ? (
        !creating && <p className="py-4 text-sm text-ink-muted">{t('settings.tokens.empty')}</p>
      ) : (
        <ul
          className="divide-y divide-border border-y border-border"
          aria-label={t('settings.tokens.listLabel')}
        >
          {list.map((token) => (
            <TokenRow
              key={token.id}
              token={token}
              caps={caps}
              open={openId === token.id}
              onToggle={() => setOpenId((id) => (id === token.id ? null : token.id))}
              onRevoked={() => {
                if (created?.id === token.id) setCreated(null)
              }}
            />
          ))}
        </ul>
      )}
    </section>
  )
}

function CreateTokenForm({
  caps,
  onCancel,
  onCreated,
}: {
  caps: readonly string[] | undefined
  onCancel: () => void
  onCreated: (token: CreatedAgentToken) => void
}) {
  const { t } = useTranslation()
  const nameId = useId()
  const create = useCreateAgentToken()
  const [name, setName] = useState('')
  const [permissions, setPermissions] = useState<AgentPermission[]>(() =>
    constrainPermissions(caps as never, grantablePermissions(caps as never)),
  )

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    const trimmed = name.trim()
    create.mutate(
      {
        ...(trimmed ? { name: trimmed } : {}),
        permissions: constrainPermissions(caps as never, permissions),
      },
      { onSuccess: onCreated },
    )
  }

  return (
    <form onSubmit={submit} className="space-y-4 rounded-block bg-canvas p-5">
      <div className="space-y-1.5">
        <label htmlFor={nameId} className="block text-sm font-medium text-ink">
          {t('settings.tokens.nameLabel')}
        </label>
        <input
          id={nameId}
          autoFocus
          type="text"
          value={name}
          maxLength={64}
          onChange={(event) => setName(event.target.value)}
          placeholder={t('settings.tokens.namePlaceholder')}
          className="rf-field max-w-sm"
        />
      </div>
      <TokenPermissionFields permissions={permissions} caps={caps as never} onPermissions={setPermissions} />
      {create.isError && (
        <p role="alert" className="text-sm text-bad">
          {t('settings.tokens.createFailed', { message: create.error.message })}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <button type="submit" disabled={create.isPending} className="rf-btn rf-btn-primary">
          {create.isPending ? t('settings.tokens.creating') : t('settings.tokens.create')}
        </button>
        <button type="button" onClick={onCancel} className="rf-btn rf-btn-quiet">
          {t('common.cancel')}
        </button>
      </div>
    </form>
  )
}

function TokenRow({
  token,
  caps,
  open,
  onToggle,
  onRevoked,
}: {
  token: AgentTokenSummary
  caps: readonly string[] | undefined
  open: boolean
  onToggle: () => void
  onRevoked: () => void
}) {
  const { t, i18n } = useTranslation()
  const label = token.name ?? t('settings.tokens.unnamed')

  return (
    <li className="py-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <p className="truncate text-sm font-semibold text-ink">{label}</p>
          <p className="text-sm text-ink-muted">
            {AGENT_PERMISSIONS.filter((item) => token.permissions.includes(item)).map(
              (permission, index) => (
              <span key={permission}>
                {index > 0 && t('settings.tokens.separator')}
                <span>
                  {t(permissionLabelKey(permission))}
                </span>
              </span>
            ))}
          </p>
          <p className="text-xs text-ink-muted tabular-nums">
            {token.last_used_at
              ? t('settings.tokens.lastUsed', { time: formatDateTimeFull(token.last_used_at, i18n.language) })
              : t('settings.tokens.neverUsed')}
          </p>
        </div>
        <button
          type="button"
          aria-expanded={open}
          aria-label={t('settings.tokens.editNamed', { name: label })}
          onClick={onToggle}
          className="rf-btn rf-btn-quiet"
        >
          {open ? t('common.close') : t('settings.tokens.edit')}
        </button>
      </div>
      {open && (
        <EditTokenForm
          key={token.id}
          token={token}
          caps={caps}
          onDone={onToggle}
          onRevoked={onRevoked}
        />
      )}
    </li>
  )
}

function EditTokenForm({
  token,
  caps,
  onDone,
  onRevoked,
}: {
  token: AgentTokenSummary
  caps: readonly string[] | undefined
  onDone: () => void
  onRevoked: () => void
}) {
  const { t } = useTranslation()
  const nameId = useId()
  const update = useUpdateAgentToken()
  const revoke = useRevokeAgentToken()
  const [name, setName] = useState(token.name ?? '')
  const [permissions, setPermissions] = useState<AgentPermission[]>(token.permissions)
  const [confirming, setConfirming] = useState(false)

  const trimmed = name.trim()
  const samePermissions =
    permissions.length === token.permissions.length &&
    permissions.every((item) => token.permissions.includes(item))
  const body = {
    ...(trimmed && trimmed !== token.name ? { name: trimmed } : {}),
    ...(samePermissions ? {} : { permissions: constrainPermissions(caps as never, permissions) }),
  }
  const changed = Object.keys(body).length > 0

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    update.mutate({ id: token.id, body }, { onSuccess: onDone })
  }

  return (
    <form onSubmit={submit} className="mt-4 space-y-4 rounded-block bg-canvas p-5">
      <div className="space-y-1.5">
        <label htmlFor={nameId} className="block text-sm font-medium text-ink">
          {t('settings.tokens.nameLabel')}
        </label>
        <input
          id={nameId}
          type="text"
          value={name}
          maxLength={64}
          onChange={(event) => setName(event.target.value)}
          className="rf-field max-w-sm"
        />
      </div>
      <TokenPermissionFields permissions={permissions} caps={caps as never} onPermissions={setPermissions} />
      {(update.isError || revoke.isError) && (
        <p role="alert" className="text-sm text-bad">
          {t('settings.saveFailed', { message: (update.error ?? revoke.error)?.message })}
        </p>
      )}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <button
          type="submit"
          disabled={!changed || update.isPending}
          className="rf-btn rf-btn-primary"
        >
          {update.isPending ? t('settings.saving') : t('settings.save')}
        </button>
        {confirming ? (
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm text-bad">{t('settings.tokens.confirmRevokeShort')}</span>
            <button
              type="button"
              autoFocus
              onClick={() => setConfirming(false)}
              className="rf-btn rf-btn-quiet"
            >
              {t('common.cancel')}
            </button>
            <button
              type="button"
              disabled={revoke.isPending}
              onClick={() =>
                revoke.mutate(token.id, {
                  onSuccess: () => {
                    onRevoked()
                    onDone()
                  },
                })
              }
              className="rf-btn rf-btn-danger"
            >
              {revoke.isPending ? t('settings.tokens.revoking') : t('settings.tokens.revoke')}
            </button>
          </div>
        ) : (
          <button
            type="button"
            onClick={() => setConfirming(true)}
            className="rf-btn rf-btn-quiet text-bad"
          >
            {t('settings.tokens.revoke')}
          </button>
        )}
      </div>
    </form>
  )
}
