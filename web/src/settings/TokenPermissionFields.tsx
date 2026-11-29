import { useId } from 'react'
import { useTranslation } from 'react-i18next'
import { useSubjectGroups } from '../api/hooks/useSubjectGroups'
import type { AgentPermission } from '../api/types'
import {
  AGENT_PERMISSIONS,
  SENSITIVE_PERMISSIONS,
  canGrant,
  togglePermission,
} from './permissions'

/** Permission checkboxes and subject limit shared by the create and edit forms. */
export function TokenPermissionFields({
  permissions,
  groupId,
  isOwner,
  lockGroup = false,
  onPermissions,
  onGroup,
}: {
  permissions: AgentPermission[]
  groupId: string | null
  isOwner: boolean
  lockGroup?: boolean
  onPermissions: (next: AgentPermission[]) => void
  onGroup: (next: string | null) => void
}) {
  const { t } = useTranslation()
  const groupInput = useId()
  const groups = useSubjectGroups()

  return (
    <div className="space-y-4">
      <fieldset>
        <legend className="text-sm font-medium text-ink">{t('settings.tokens.permissions')}</legend>
        <div className="mt-2 grid gap-x-6 sm:grid-cols-2">
          {AGENT_PERMISSIONS.map((permission) => {
            const checked = permissions.includes(permission)
            const disabled = permission === 'read' || (!checked && !canGrant(permission, isOwner))
            return (
              <label
                key={permission}
                className={`flex min-h-11 items-start gap-3 py-2 ${disabled ? 'opacity-70' : 'cursor-pointer'}`}
              >
                <input
                  type="checkbox"
                  checked={checked}
                  disabled={disabled}
                  onChange={() => onPermissions(togglePermission(permissions, permission))}
                  className="mt-1 h-4 w-4 shrink-0 accent-accent"
                />
                <span className="min-w-0">
                  <span className="block text-sm font-medium text-ink">
                    {t(`settings.permission.${permission}.name`)}
                  </span>
                  <span className="block text-sm text-ink-muted">
                    {t(`settings.permission.${permission}.hint`)}
                  </span>
                </span>
              </label>
            )
          })}
        </div>
      </fieldset>

      {SENSITIVE_PERMISSIONS.some((permission) => permissions.includes(permission)) && (
        <p className="rounded-lg bg-warn-soft px-3 py-2 text-sm text-ink">
          {t('settings.tokens.sensitive')}
        </p>
      )}

      <div className="space-y-1.5">
        <label htmlFor={groupInput} className="block text-sm font-medium text-ink">
          {t('settings.tokens.group')}
        </label>
        <select
          id={groupInput}
          value={groupId ?? ''}
          disabled={lockGroup}
          onChange={(event) => onGroup(event.target.value || null)}
          className="rf-field max-w-sm"
        >
          <option value="">{t('settings.tokens.allSubjects')}</option>
          {(groups.data ?? []).map((group) => (
            <option key={group.id} value={group.id}>
              {group.name}
            </option>
          ))}
        </select>
        {lockGroup && <p className="text-sm text-ink-muted">{t('settings.tokens.groupLocked')}</p>}
      </div>
    </div>
  )
}
