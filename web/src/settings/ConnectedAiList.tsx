import { useId, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useAgentTokens, useRevokeAgentToken } from '../api/hooks/useAgentTokens'
import { useOAuthGrants, useRevokeOAuthGrant } from '../api/hooks/useOAuth'
import type { CapabilityId } from '../api/types'
import { formatDateTimeFull } from '../lib/format'
import { permissionLabelKey } from './permissions'
import { mergeConnectedAi, type ConnectedAiEntry } from './connectedAiLogic'
import type { PermissionPlanId } from './permissionPlans'

const PLAN_LABEL_KEYS: Record<PermissionPlanId, string> = {
  readonly: 'agents.planReadonly',
  propose: 'agents.planPropose',
  full: 'agents.planFull',
  custom: 'agents.customPlan',
}

function planLabel(plan: PermissionPlanId): string {
  return PLAN_LABEL_KEYS[plan]
}

export function ConnectedAiList({
  caps,
  enabled,
}: {
  caps: readonly CapabilityId[] | undefined
  enabled: boolean
}) {
  const { t, i18n } = useTranslation()
  const headingId = useId()
  const tokens = useAgentTokens(enabled)
  const grants = useOAuthGrants()
  const revokeToken = useRevokeAgentToken()
  const revokeGrant = useRevokeOAuthGrant()
  const [confirmingId, setConfirmingId] = useState<string | null>(null)

  const entries = useMemo<ConnectedAiEntry[]>(
    () =>
      mergeConnectedAi({
        tokens: enabled ? (tokens.data?.tokens ?? []) : [],
        grants: grants.data ?? [],
        caps,
        unnamedTokenName: t('agents.unnamedConnection'),
        unnamedGrantName: t('agents.unnamedAppConnection'),
      }),
    [caps, enabled, grants.data, t, tokens.data],
  )

  const isLoading = enabled ? tokens.isLoading || grants.isLoading : grants.isLoading
  const loadError = tokens.isError ? tokens.error : grants.isError ? grants.error : null
  const disconnectFailed = revokeToken.isError
    ? revokeToken.error
    : revokeGrant.isError
      ? revokeGrant.error
      : null

  function disconnect(entry: ConnectedAiEntry) {
    if (entry.kind === 'token') {
      revokeToken.mutate(entry.id.slice('token:'.length))
    } else {
      revokeGrant.mutate(entry.id.slice('grant:'.length))
    }
    setConfirmingId(null)
  }

  function refetch() {
    if (enabled) void tokens.refetch()
    void grants.refetch()
  }

  return (
    <section aria-labelledby={headingId} className="space-y-4 py-6">
      <div className="max-w-[60ch]">
        <h2 id={headingId} className="text-base font-semibold text-ink">
          {t('agents.connectedTitle')}
        </h2>
        <p className="mt-1 text-sm text-ink-muted">{t('agents.connectedSubtitle')}</p>
      </div>

      {isLoading ? (
        <p className="text-sm text-ink-muted">{t('common.loading')}</p>
      ) : loadError ? (
        <div role="alert" className="flex flex-wrap items-center gap-3 text-sm text-bad">
          <span>{t('agents.connectedLoadFailed', { message: loadError.message })}</span>
          <button type="button" onClick={refetch} className="rf-btn rf-btn-quiet rounded-control">
            {t('common.retry')}
          </button>
        </div>
      ) : entries.length === 0 ? (
        <p className="rounded-block bg-canvas px-4 py-5 text-sm text-ink-muted">
          {t('agents.connectedEmpty')}
        </p>
      ) : (
        <ul className="divide-y divide-border border-y border-border" aria-label={t('agents.connectedTitle')}>
          {entries.map((entry) => {
            const disconnected = Boolean(entry.revokedAt)
            const confirming = confirmingId === entry.id
            const pending =
              (entry.kind === 'token' && revokeToken.isPending) ||
              (entry.kind === 'oauth' && revokeGrant.isPending)
            const planText = t('agents.planOf', { plan: t(planLabel(entry.plan)) })
            const permissionText = entry.permissions
              .map((permission) => t(permissionLabelKey(permission)))
              .join(t('settings.tokens.separator'))
            return (
              <li key={entry.id} className="flex flex-wrap items-start justify-between gap-3 py-4">
                <div className="min-w-0 space-y-1">
                  <p className="truncate text-sm font-semibold text-ink">{entry.name}</p>
                  <p className="text-sm text-ink-muted">
                    {planText}
                    {permissionText ? ' · ' + permissionText : ''}
                    {entry.kind === 'oauth' ? ' · ' + t('agents.appConnected') : ''}
                  </p>
                  <p className="text-xs text-ink-muted tabular-nums">
                    {entry.lastUsedAt
                      ? t('agents.lastUsedAt', { time: formatDateTimeFull(entry.lastUsedAt, i18n.language) })
                      : t('agents.neverUsedAt')}
                    {entry.createdAt
                      ? ' · ' + t('agents.createdAt', { time: formatDateTimeFull(entry.createdAt, i18n.language) })
                      : ''}
                    {disconnected ? ' · ' + t('oauth.manage.revoked') : ''}
                  </p>
                </div>
                {disconnected ? null : confirming ? (
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-sm text-bad">{t('agents.confirmDisconnect')}</span>
                    <button
                      type="button"
                      onClick={() => setConfirmingId(null)}
                      className="rf-btn rf-btn-quiet rounded-control"
                    >
                      {t('common.cancel')}
                    </button>
                    <button
                      type="button"
                      disabled={pending}
                      onClick={() => disconnect(entry)}
                      className="rf-btn rf-btn-danger rounded-control"
                    >
                      {pending ? t('agents.disconnecting') : t('agents.disconnect')}
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    aria-label={t('agents.disconnect') + ' · ' + entry.name}
                    disabled={pending}
                    onClick={() => setConfirmingId(entry.id)}
                    className="rf-btn rf-btn-quiet text-bad rounded-control"
                  >
                    {pending ? t('agents.disconnecting') : t('agents.disconnect')}
                  </button>
                )}
              </li>
            )
          })}
        </ul>
      )}

      {disconnectFailed && (
        <p role="alert" className="text-sm text-bad">
          {t('agents.disconnectFailed', { message: disconnectFailed.message })}
        </p>
      )}
    </section>
  )
}
