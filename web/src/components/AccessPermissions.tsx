import { useId } from 'react'
import { useTranslation } from 'react-i18next'
import type { ScopeGrantSpec, ScopeKind, UserRole } from '../api/types'
import {
  GRANT_ROLES,
  grantTargetName,
  parseScopeSelectValue,
  scopeSelectValue,
  type SubjectGroupOption,
} from '../settings/accessLogic'

/**
 * Radio list for the role that applies to everything. Each option carries one
 * plain sentence, because the role names alone say nothing about what they do.
 */
export function RoleFields({
  legend,
  hint,
  roles,
  value,
  onChange,
}: {
  legend: string
  hint: string
  roles: readonly UserRole[]
  value: UserRole
  onChange: (role: UserRole) => void
}) {
  const { t } = useTranslation()
  const name = useId()

  return (
    <fieldset className="space-y-2">
      <legend className="text-sm font-medium text-ink">{legend}</legend>
      <p className="max-w-[60ch] text-sm text-pretty text-ink-muted">{hint}</p>
      <div className="grid gap-2 sm:grid-cols-2">
        {roles.map((role) => (
          <label key={role} className="rf-choice">
            <input
              type="radio"
              name={name}
              value={role}
              checked={value === role}
              onChange={() => onChange(role)}
            />
            <span className="min-w-0">
              <span className="block text-sm font-semibold text-ink">
                {t(`access.roles.${role}`)}
              </span>
              <span className="block text-sm text-pretty text-ink-muted">
                {t(`access.roleHint.${role}`)}
              </span>
            </span>
          </label>
        ))}
      </div>
    </fieldset>
  )
}

/**
 * Additive grants on top of the base role: one scope plus the role it gets
 * there. A scope is either a subject group (folder) or a single subject, which
 * is the only option when no group exists yet.
 */
export function ScopeGrantFields({
  groups,
  subjects,
  grants,
  onChange,
}: {
  groups: SubjectGroupOption[]
  subjects: readonly string[]
  grants: ScopeGrantSpec[]
  onChange: (grants: ScopeGrantSpec[]) => void
}) {
  const { t } = useTranslation()
  const unavailable = groups.length === 0 && subjects.length === 0
  const knownValues = new Set([
    ...groups.map((group) => `subject_group:${group.id}`),
    ...subjects.map((subject) => `subject:${subject}`),
  ])

  function addGrant() {
    const first: ScopeGrantSpec | null =
      groups.length > 0
        ? { scope_kind: 'subject_group', scope_id: groups[0].id, role: 'member' }
        : subjects.length > 0
          ? { scope_kind: 'subject', scope_id: subjects[0], role: 'member' }
          : null
    if (first) onChange([...grants, first])
  }

  function replace(index: number, patch: Partial<ScopeGrantSpec>) {
    onChange(grants.map((grant, i) => (i === index ? { ...grant, ...patch } : grant)))
  }

  return (
    <fieldset className="space-y-2">
      <legend className="text-sm font-medium text-ink">{t('access.grants.legend')}</legend>
      <p className="max-w-[60ch] text-sm text-pretty text-ink-muted">{t('access.grants.hint')}</p>

      {grants.length === 0 ? (
        <p className="text-xs text-ink-muted">{t('access.grants.empty')}</p>
      ) : (
        <ul className="space-y-2">
          {grants.map((grant, index) => {
            const current = scopeSelectValue(grant)
            return (
              <li
                key={`${current}-${index}`}
                className="rounded-xl border border-border bg-surface p-3"
              >
                <div className="flex flex-wrap items-end gap-2">
                  <label className="min-w-40 flex-1 space-y-1 text-sm">
                    <span className="block font-medium text-ink">{t('access.grants.target')}</span>
                    <select
                      value={current}
                      onChange={(event) =>
                        replace(index, parseScopeSelectValue(event.target.value))
                      }
                      className="rf-field"
                    >
                      {!knownValues.has(current) && (
                        <option value={current}>{grantTargetName(groups, grant)}</option>
                      )}
                      {groups.length > 0 && (
                        <optgroup label={t('access.grants.groupOption')}>
                          {groups.map((group) => (
                            <option key={group.id} value={`subject_group:${group.id}`}>
                              {group.name}
                            </option>
                          ))}
                        </optgroup>
                      )}
                      {subjects.length > 0 && (
                        <optgroup label={t('access.grants.subjectOption')}>
                          {subjects.map((subject) => (
                            <option key={subject} value={`subject:${subject}`}>
                              {subject}
                            </option>
                          ))}
                        </optgroup>
                      )}
                    </select>
                  </label>
                  <label className="min-w-32 space-y-1 text-sm">
                    <span className="block font-medium text-ink">{t('access.grants.role')}</span>
                    <select
                      value={grant.role}
                      onChange={(event) =>
                        replace(index, {
                          role: event.target.value as ScopeGrantSpec['role'],
                        })
                      }
                      className="rf-field"
                    >
                      {GRANT_ROLES.map((role) => (
                        <option key={role} value={role}>
                          {t(`access.roles.${role}`)}
                        </option>
                      ))}
                    </select>
                  </label>
                  <button
                    type="button"
                    className="rf-btn rf-btn-quiet"
                    onClick={() => onChange(grants.filter((_, i) => i !== index))}
                  >
                    {t('common.remove')}
                  </button>
                </div>
                <p className="mt-1.5 text-xs text-pretty text-ink-muted">
                  {t(`access.roleHint.${grant.role}`)}
                </p>
              </li>
            )
          })}
        </ul>
      )}

      {groups.length === 0 && !unavailable && (
        <p className="text-xs text-ink-muted">{t('access.grants.noGroups')}</p>
      )}
      {unavailable && <p className="text-xs text-ink-muted">{t('access.grants.unavailable')}</p>}
      <button
        type="button"
        className="rf-btn rf-btn-quiet"
        disabled={unavailable}
        onClick={addGrant}
      >
        {t('access.grants.add')}
      </button>
    </fieldset>
  )
}

/** "All content: member · +physics (subject): contributor", in the reader's language. */
export function AccessSummary({
  role,
  grants,
  groups,
  className,
}: {
  role: UserRole
  grants: Array<{ scope_kind: ScopeKind; scope_id: string; role: UserRole }>
  groups: SubjectGroupOption[]
  className?: string
}) {
  const { t } = useTranslation()
  const parts = [
    t('access.summary.base', { role: t(`access.roles.${role}`) }),
    ...grants.map((grant) =>
      t('access.summary.grant', {
        scope: grantTargetName(groups, grant),
        kind: t(
          grant.scope_kind === 'subject_group' ? 'access.scope.group' : 'access.scope.subject',
        ),
        role: t(`access.roles.${grant.role}`),
      }),
    ),
  ]

  return <span className={className}>{parts.join(t('access.summary.separator'))}</span>
}
