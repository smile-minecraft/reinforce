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

const PERMISSION_LABEL_KEYS: Record<AgentPermission, string> = {
  read: 'agents.permissions.read',
  write: 'agents.permissions.write',
  upload: 'agents.permissions.upload',
  export: 'agents.permissions.export',
  edit_note_view_settings: 'agents.permissions.edit_note_view_settings',
  review: 'agents.permissions.review',
  manage_topics: 'agents.permissions.manage_topics',
  admin: 'agents.permissions.admin',
}

const PERMISSION_HINT_KEYS: Record<AgentPermission, string> = {
  read: 'agents.permissionHints.read',
  write: 'agents.permissionHints.write',
  upload: 'agents.permissionHints.upload',
  export: 'agents.permissionHints.export',
  edit_note_view_settings: 'agents.permissionHints.edit_note_view_settings',
  review: 'agents.permissionHints.review',
  manage_topics: 'agents.permissionHints.manage_topics',
  admin: 'agents.permissionHints.admin',
}

export const CAPABILITY_LABEL_KEYS: Record<CapabilityId, string> = {
  read: 'agents.caps.read',
  submit: 'agents.caps.submit',
  review: 'agents.caps.review',
  export: 'agents.caps.export',
  manage_topics: 'agents.caps.manage_topics',
  edit_note_views: 'agents.caps.edit_note_views',
  admin: 'agents.caps.admin',
  manage_users: 'agents.caps.manage_users',
}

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
        <legend className="text-sm font-medium text-ink">{t('agents.planCustomHint')}</legend>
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
                  <span className="block text-sm font-medium text-ink">{t(PERMISSION_LABEL_KEYS[permission])}</span>
                  <span className="block text-sm text-ink-muted">{t(PERMISSION_HINT_KEYS[permission])}</span>
                  {!allowed && <span className="mt-0.5 block text-xs text-warn">{t('agents.notGrantedReason', { permission: t(PERMISSION_LABEL_KEYS[permission]) })}</span>}
                </span>
              </label>
            )
          })}
        </div>
      </fieldset>
      <p className="text-sm text-ink-muted">{t('agents.planAllows')}: {effective.map((cap) => t(CAPABILITY_LABEL_KEYS[cap])).join(t('agents.listSeparator')) || '—'}</p>
      {full && <p className="rounded-block bg-accent-soft px-3 py-2 text-sm text-ink" role="status">{t('agents.equalToSelf')}</p>}
    </div>
  )
}

