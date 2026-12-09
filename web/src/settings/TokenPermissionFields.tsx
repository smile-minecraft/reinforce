import { useTranslation } from 'react-i18next'
import type { CapabilityId } from '../api/types'
import {
  AGENT_PERMISSIONS,
  effectiveCapabilities,
  grantablePermissions,
  isFullPermissionSet,
  isRequiredPermission,
  togglePermission,
  type AgentPermission,
} from './permissions'

const PERMISSION_LABEL_KEYS: Record<AgentPermission, string> = {
  read: 'agents.permissions.read',
  write: 'agents.permissions.write',
  upload: 'agents.permissions.upload',
  publish: 'agents.permissions.publish',
  comment: 'agents.permissions.comment',
  study: 'agents.permissions.study',
  review: 'agents.permissions.review',
  admin: 'agents.permissions.admin',
}

const PERMISSION_HINT_KEYS: Record<AgentPermission, string> = {
  read: 'agents.permissionHints.read',
  write: 'agents.permissionHints.write',
  upload: 'agents.permissionHints.upload',
  publish: 'agents.permissionHints.publish',
  comment: 'agents.permissionHints.comment',
  study: 'agents.permissionHints.study',
  review: 'agents.permissionHints.review',
  admin: 'agents.permissionHints.admin',
}

export const CAPABILITY_LABEL_KEYS: Record<CapabilityId, string> = {
  read_public: 'agents.caps.read_public',
  read_own: 'agents.caps.read_own',
  write_own: 'agents.caps.write_own',
  publish: 'agents.caps.publish',
  withdraw: 'agents.caps.withdraw',
  edit_public_own: 'agents.caps.edit_public_own',
  edit_public_any: 'agents.caps.edit_public_any',
  review: 'agents.caps.review',
  verify: 'agents.caps.verify',
  comment: 'agents.caps.comment',
  resolve_comment_any: 'agents.caps.resolve_comment_any',
  delete_public: 'agents.caps.delete_public',
  revert_revision: 'agents.caps.revert_revision',
  admin: 'agents.caps.admin',
  upload: 'agents.caps.upload',
  study: 'agents.caps.study',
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
    onPermissions(togglePermission(caps, permissions, permission))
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
            const required = isRequiredPermission(permission)
            const checked = required || permissions.includes(permission)
            const allowed = grantable.has(permission)
            const locked = !allowed || required
            return (
              <label key={permission} className={'flex min-h-11 items-start gap-3 py-2 ' + (locked ? (allowed ? '' : 'opacity-70') : 'cursor-pointer')}>
                <input type="checkbox" checked={checked} disabled={locked} onChange={() => toggle(permission)} className="mt-1 h-4 w-4 shrink-0 accent-accent" />
                <span className="min-w-0">
                  <span className="block text-sm font-medium text-ink">{t(PERMISSION_LABEL_KEYS[permission])}</span>
                  <span className="block text-sm text-ink-muted">{t(PERMISSION_HINT_KEYS[permission])}</span>
                  {required && allowed && <span className="mt-0.5 block text-xs text-ink-muted">{t('agents.permissionAlwaysOn')}</span>}
                  {permission === 'publish' && allowed && <span className="mt-0.5 block text-xs text-ink-muted">{t('agents.publishNeedsWrite')}</span>}
                  {!allowed &&<span className="mt-0.5 block text-xs text-warn">{t('agents.notGrantedReason', { permission: t(PERMISSION_LABEL_KEYS[permission]) })}</span>}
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

