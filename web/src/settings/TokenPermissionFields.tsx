import { useTranslation } from 'react-i18next'
import type { CapabilityId } from '../api/types'
import {
  AGENT_PERMISSIONS,
  constrainPermissions,
  effectiveCapabilities,
  grantablePermissions,
  isFullPermissionSet,
  type AgentPermission,
} from './permissions'

export function TokenPermissionFields({ permissions, caps, onPermissions }: {
  permissions: AgentPermission[]
  caps: readonly CapabilityId[] | null | undefined
  onPermissions: (next: AgentPermission[]) => void
}) {
  const { t } = useTranslation()
  const grantable = new Set(grantablePermissions(caps))
  const effective = effectiveCapabilities(caps, permissions)
  const full = isFullPermissionSet(caps, permissions)

  function toggle(permission: AgentPermission) {
    const next = permissions.includes(permission)
      ? permissions.filter((item) => item !== permission)
      : [...permissions, permission]
    onPermissions(constrainPermissions(caps, next))
  }

  function selectAll() {
    onPermissions(grantablePermissions(caps))
  }

  return (
    <div className="space-y-4">
      <fieldset>
        <legend className="text-sm font-medium text-ink">{t('agents.permissionsLegend')}</legend>
        <div className="mt-2 flex flex-wrap items-center gap-3">
          <button type="button" onClick={selectAll} disabled={grantable.size === 0} className="rf-btn rf-btn-ghost text-sm">
            {t('agents.selectAll')}
          </button>
          {full && <span className="text-sm text-accent">{t('agents.equalToSelf')}</span>}
        </div>
        <div className="mt-2 grid gap-x-6 sm:grid-cols-2">
          {AGENT_PERMISSIONS.map((permission) => {
            const checked = permissions.includes(permission)
            const allowed = grantable.has(permission)
            return (
              <label key={permission} className={'flex min-h-11 items-start gap-3 py-2 ' + (allowed ? 'cursor-pointer' : 'opacity-70')}>
                <input type="checkbox" checked={checked} disabled={!allowed} onChange={() => toggle(permission)} className="mt-1 h-4 w-4 shrink-0 accent-accent" />
                <span className="min-w-0">
                  <span className="block text-sm font-medium text-ink">{t('agents.permissions.' + permission)}</span>
                  <span className="block text-sm text-ink-muted">{t('agents.permissionHints.' + permission)}</span>
                  {!allowed && <span className="mt-0.5 block text-xs text-warn">{t('agents.notGrantedReason', { permission: t('agents.permissions.' + permission) })}</span>}
                </span>
              </label>
            )
          })}
        </div>
      </fieldset>
      <p className="text-sm text-ink-muted">{t('agents.effectiveCaps')}: {effective.map((cap) => t('agents.caps.' + cap)).join(', ') || '—'}</p>
      {full && <p className="rounded-lg bg-accent-soft px-3 py-2 text-sm text-ink" role="status">{t('agents.equalToSelf')}</p>}
    </div>
  )
}

