import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import { Notice } from '../components/Notice'
import { PageHeader } from '../components/PageHeader'
import {
  ASSIGNABLE_ROLES,
  GRANT_ROLES,
  USER_ROLES,
  buildInviteRequest,
  buildUserRequest,
  defaultInviteForm,
  findGroupName,
  deriveAccessRoute,
  toUserForm,
  validateInviteForm,
  validateUserForm,
} from '../settings/accessLogic'
import { useSubjectGroups } from '../api/hooks/useSubjectGroups'
import {
  useCreateInvite,
  useInvites,
  useRevokeInvite,
  useRevokeUserSessions,
  useUpdateUser,
  useUser,
  useUsers,
} from '../api/hooks/useAccess'
import { CopyButton } from '../settings/CopyButton'
import type {
  AssignableRole,
  CreatedInvite,
  ScopeGrantSpec,
  UserAccount,
  UserRole,
} from '../api/types'

function formatDate(value: string | null | undefined): string {
  if (!value) return '-'
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString()
}

function roleLabel(t: (key: string) => string, role: string): string {
  return t(`access.roles.${role}`)
}

function InviteManagement() {
  const { t } = useTranslation()
  const invitesQuery = useInvites(true)
  const groupsQuery = useSubjectGroups()
  const createInvite = useCreateInvite()
  const revokeInvite = useRevokeInvite()
  const [form, setForm] = useState(defaultInviteForm)
  const [created, setCreated] = useState<CreatedInvite | null>(null)
  const [formError, setFormError] = useState<string | null>(null)

  const groups = useMemo(
    () =>
      (groupsQuery.data ?? []).map((group) => ({ id: group.id, name: group.name })),
    [groupsQuery.data],
  )

  async function handleCreate() {
    const invalid = validateInviteForm(form)
    if (invalid) {
      setFormError(t(`access.error.${invalid}`))
      return
    }
    setFormError(null)
    try {
      const next = await createInvite.mutateAsync(buildInviteRequest(form))
      setCreated(next)
      setForm(defaultInviteForm())
    } catch {
      setFormError(t('access.error.createInviteFailed'))
    }
  }

  return (
    <section className="space-y-4 py-6">
      <div>
        <h2 className="text-lg font-semibold text-ink">{t('access.invites.title')}</h2>
        <p className="mt-1 text-sm text-ink-muted">{t('access.invites.subtitle')}</p>
      </div>

      {created && (
        <Notice tone="ok" action={<CopyButton value={created.code} label={t('access.invites.copy')} variant="solid" />}>
          <p className="font-medium">{t('access.invites.createdOnce')}</p>
          <code className="mt-1 block break-all rounded bg-surface px-2 py-1 font-mono text-sm">
            {created.code}
          </code>
          <p className="mt-1 text-xs">
            {t('access.invites.createdMeta', {
              role: roleLabel(t, created.role),
              expiresAt: formatDate(created.expires_at),
            })}
          </p>
          <button type="button" onClick={() => setCreated(null)} className="min-h-9 text-xs underline">
            {t('access.invites.dismiss')}
          </button>
        </Notice>
      )}

      <div className="grid gap-4 rounded-xl border border-border bg-canvas p-4 lg:grid-cols-2">
        <div className="space-y-3">
          <label className="block space-y-1 text-sm">
            <span className="font-medium">{t('access.invites.role')}</span>
            <select
              value={form.role}
              onChange={(e) => setForm({ ...form, role: e.target.value as AssignableRole })}
              className="rf-field"
            >
              {ASSIGNABLE_ROLES.map((role) => (
                <option key={role} value={role}>{roleLabel(t, role)}</option>
              ))}
            </select>
          </label>
          <label className="block space-y-1 text-sm">
            <span className="font-medium">{t('access.invites.expiresInSecs')}</span>
            <input
              type="number"
              min={60}
              max={2_592_000}
              value={form.expiresInSecs}
              onChange={(e) => setForm({ ...form, expiresInSecs: Number(e.target.value) })}
              className="rf-field"
            />
            <span className="block text-xs text-ink-muted">{t('access.invites.expiresHint')}</span>
          </label>
          <label className="block space-y-1 text-sm">
            <span className="font-medium">{t('access.invites.note')}</span>
            <input
              type="text"
              value={form.note}
              onChange={(e) => setForm({ ...form, note: e.target.value })}
              className="rf-field"
            />
          </label>
        </div>
        <div className="space-y-3">
          <div className="flex items-center justify-between gap-2">
            <span className="text-sm font-medium">{t('access.invites.grants')}</span>
            <button
              type="button"
              className="rf-btn rf-btn-quiet"
              disabled={groups.length === 0}
              onClick={() =>
                setForm({
                  ...form,
                  grants: [
                    ...form.grants,
                    { scope_kind: 'subject_group', scope_id: groups[0]?.id ?? '', role: 'member' },
                  ],
                })
              }
            >
              {t('access.invites.addGrant')}
            </button>
          </div>
          {groups.length === 0 && (
            <p className="text-xs text-ink-muted">{t('access.noSubjectGroups')}</p>
          )}
          {form.grants.length === 0 && (
            <p className="text-xs text-ink-muted">{t('access.invites.noGrants')}</p>
          )}
          {form.grants.map((grant, index) => (
            <div key={index} className="flex flex-wrap items-start gap-2">
              <select
                aria-label={t('access.invites.group')}
                value={grant.scope_id}
                onChange={(e) =>
                  setForm({
                    ...form,
                    grants: form.grants.map((item, i) =>
                      i === index ? { ...item, scope_id: e.target.value } : item,
                    ),
                  })
                }
                className="rf-field max-w-xs"
              >
                {groups.map((group) => (
                  <option key={group.id} value={group.id}>{group.name}</option>
                ))}
              </select>
              <select
                aria-label={t('access.invites.grantRole')}
                value={grant.role}
                onChange={(e) =>
                  setForm({
                    ...form,
                    grants: form.grants.map((item, i) =>
                      i === index ? { ...item, role: e.target.value as AssignableRole } : item,
                    ),
                  })
                }
                className="rf-field max-w-40"
              >
                {GRANT_ROLES.map((role) => (
                  <option key={role} value={role}>{roleLabel(t, role)}</option>
                ))}
              </select>
              <button
                type="button"
                className="rf-btn rf-btn-quiet"
                onClick={() => setForm({ ...form, grants: form.grants.filter((_, i) => i !== index) })}
              >
                {t('common.remove')}
              </button>
            </div>
          ))}
          {formError && <Notice tone="bad">{formError}</Notice>}
          <button
            type="button"
            disabled={createInvite.isPending}
            onClick={() => void handleCreate()}
            className="rf-btn rf-btn-primary"
          >
            {createInvite.isPending ? t('common.loading') : t('access.invites.create')}
          </button>
        </div>
      </div>

      {invitesQuery.isError && (
        <Notice tone="bad">{t('access.error.loadInvitesFailed')}</Notice>
      )}
      {invitesQuery.isLoading && <p className="text-sm text-ink-muted">{t('common.loading')}</p>}
      {invitesQuery.data?.invites.length === 0 && (
        <p className="text-sm text-ink-muted">{t('access.invites.empty')}</p>
      )}
      <div className="divide-y divide-border border-y border-border">
        {invitesQuery.data?.invites.map((invite) => (
          <div key={invite.id} className="flex flex-wrap items-center justify-between gap-3 py-3">
            <div className="min-w-0">
              <p className="font-medium">{invite.note || t('access.invites.unnamed')}</p>
              <p className="text-xs text-ink-muted">
                {roleLabel(t, invite.role)} · {t('access.invites.expiresAt', { value: formatDate(invite.expires_at) })} ·{' '}
                {invite.grants.map((grant) => findGroupName(groups, grant.scope_id)).join(t('common.listSeparator')) || t('access.invites.noGrants')}
              </p>
            </div>
            <button
              type="button"
              disabled={revokeInvite.isPending}
              onClick={() => revokeInvite.mutate(invite.id)}
              className="rf-btn rf-btn-danger"
            >
              {t('access.invites.revoke')}
            </button>
          </div>
        ))}
      </div>
    </section>
  )
}

function GrantEditor({
  grants,
  groups,
  onChange,
}: {
  grants: ScopeGrantSpec[]
  groups: Array<{ id: string; name: string }>
  onChange: (grants: ScopeGrantSpec[]) => void
}) {
  const { t } = useTranslation()
  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between gap-2">
        <span className="text-sm font-medium">{t('access.users.grants')}</span>
        <button
          type="button"
          className="rf-btn rf-btn-quiet"
          disabled={groups.length === 0}
          onClick={() =>
            onChange([...grants, { scope_kind: 'subject_group', scope_id: groups[0]?.id ?? '', role: 'member' }])
          }
        >
          {t('access.invites.addGrant')}
        </button>
      </div>
      {groups.length === 0 && (
        <p className="text-xs text-ink-muted">{t('access.noSubjectGroups')}</p>
      )}
      {grants.map((grant, index) => (
        <div key={index} className="flex flex-wrap gap-2">
          <select
            aria-label={t('access.invites.group')}
            value={grant.scope_id}
            onChange={(e) =>
              onChange(
                grants.map((item, i) => (i === index ? { ...item, scope_id: e.target.value } : item)),
              )
            }
            className="rf-field max-w-xs"
          >
            {groups.map((group) => (
              <option key={group.id} value={group.id}>{group.name}</option>
            ))}
          </select>
          <select
            aria-label={t('access.invites.grantRole')}
            value={grant.role}
            onChange={(e) =>
              onChange(
                grants.map((item, i) =>
                  i === index ? { ...item, role: e.target.value as AssignableRole } : item,
                ),
              )
            }
            className="rf-field max-w-40"
          >
            {GRANT_ROLES.map((role) => (
              <option key={role} value={role}>{roleLabel(t, role)}</option>
            ))}
          </select>
          <button
            type="button"
            className="rf-btn rf-btn-quiet"
            onClick={() => onChange(grants.filter((_, i) => i !== index))}
          >
            {t('common.remove')}
          </button>
        </div>
      ))}
    </div>
  )
}

function UserEditor({
  user,
  groups,
  onSaved,
  onCancel,
}: {
  user: UserAccount
  groups: Array<{ id: string; name: string }>
  onSaved: () => void
  onCancel: () => void
}) {
  const { t } = useTranslation()
  const updateUser = useUpdateUser()
  const revokeSessions = useRevokeUserSessions()
  const [form, setForm] = useState(() => toUserForm(user))
  const [message, setMessage] = useState<{ tone: 'ok' | 'bad'; text: string } | null>(null)

  async function save() {
    setMessage(null)
    const invalid = validateUserForm(form)
    if (invalid) {
      setMessage({ tone: 'bad', text: t(`access.error.${invalid}`) })
      return
    }
    try {
      await updateUser.mutateAsync({ id: user.user_id, body: buildUserRequest(form) })
      setMessage({ tone: 'ok', text: t('access.users.saved') })
      onSaved()
    } catch {
      setMessage({ tone: 'bad', text: t('access.users.saveFailed') })
    }
  }

  async function revoke() {
    setMessage(null)
    try {
      const res = await revokeSessions.mutateAsync(user.user_id)
      setMessage({ tone: 'ok', text: t('access.users.sessionsRevoked', { count: res.revoked }) })
    } catch {
      setMessage({ tone: 'bad', text: t('access.users.revokeSessionsFailed') })
    }
  }

  return (
    <div className="mt-3 space-y-4 rounded-xl border border-border bg-canvas p-4">
      <div className="grid gap-3 lg:grid-cols-2">
        <label className="block space-y-1 text-sm">
          <span className="font-medium">{t('access.users.role')}</span>
          <select
            value={form.role}
            onChange={(e) => setForm({ ...form, role: e.target.value as UserRole })}
            className="rf-field"
          >
            {USER_ROLES.map((role) => (
              <option key={role} value={role}>{roleLabel(t, role)}</option>
            ))}
          </select>
        </label>
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            checked={form.disabled}
            onChange={(e) => setForm({ ...form, disabled: e.target.checked })}
          />
          <span>{t('access.users.disabled')}</span>
        </label>
      </div>
      <GrantEditor
        grants={form.grants}
        groups={groups}
        onChange={(grants) => setForm({ ...form, grants })}
      />
      {message && <Notice tone={message.tone}>{message.text}</Notice>}
      <div className="flex flex-wrap gap-2">
        <button
          type="button"
          disabled={updateUser.isPending}
          onClick={() => void save()}
          className="rf-btn rf-btn-primary"
        >
          {t('settings.save')}
        </button>
        <button
          type="button"
          disabled={revokeSessions.isPending}
          onClick={() => void revoke()}
          className="rf-btn rf-btn-danger"
        >
          {t('access.users.revokeSessions')}
        </button>
        <button type="button" onClick={onCancel} className="rf-btn rf-btn-quiet">
          {t('common.close')}
        </button>
      </div>
    </div>
  )
}

function UserManagement() {
  const { t } = useTranslation()
  const usersQuery = useUsers(true)
  const groupsQuery = useSubjectGroups()
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const userQuery = useUser(selectedId, Boolean(selectedId))

  const groups = useMemo(
    () =>
      (groupsQuery.data ?? []).map((group) => ({ id: group.id, name: group.name })),
    [groupsQuery.data],
  )

  return (
    <section className="space-y-4 py-6">
      <div>
        <h2 className="text-lg font-semibold text-ink">{t('access.users.title')}</h2>
        <p className="mt-1 text-sm text-ink-muted">{t('access.users.subtitle')}</p>
      </div>
      {usersQuery.isError && <Notice tone="bad">{t('access.error.loadUsersFailed')}</Notice>}
      {usersQuery.isLoading && <p className="text-sm text-ink-muted">{t('common.loading')}</p>}
      {usersQuery.data?.users.length === 0 && (
        <p className="text-sm text-ink-muted">{t('access.users.empty')}</p>
      )}
      <div className="divide-y divide-border border-y border-border">
        {usersQuery.data?.users.map((user) => (
          <div key={user.user_id} className="py-3">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div>
                <p className="font-medium">{user.display_name}</p>
                <p className="text-xs text-ink-muted">
                  {user.username} · {roleLabel(t, user.role)} ·{' '}
                  {user.disabled_at
                    ? t('access.users.statusDisabled')
                    : t('access.users.statusActive')}
                  {' · '}
                  {t('access.users.grantCount', {
                    count: user.grants.filter((grant) => grant.scope_kind === 'subject_group').length,
                  })}
                </p>
              </div>
              <button
                type="button"
                className="rf-btn rf-btn-quiet"
                onClick={() => setSelectedId(selectedId === user.user_id ? null : user.user_id)}
              >
                {t('access.users.edit')}
              </button>
            </div>
            {selectedId === user.user_id &&
              (userQuery.isError ? (
                <Notice tone="bad">{t('access.error.loadUserFailed')}</Notice>
              ) : userQuery.data ? (
                <UserEditor
                  user={userQuery.data}
                  groups={groups}
                  onSaved={() => void usersQuery.refetch()}
                  onCancel={() => setSelectedId(null)}
                />
              ) : (
                <p className="mt-3 text-sm text-ink-muted">{t('common.loading')}</p>
              ))}
          </div>
        ))}
      </div>
    </section>
  )
}

export function AccessManagementPage() {
  const { t } = useTranslation()
  const { data: status } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(status?.authenticated))
  const route = deriveAccessRoute(status?.auth_mode, status?.authenticated, status?.role ?? session?.role)

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="rf-page">
        <PageHeader
          title={t('access.title')}
          description={t('access.subtitle')}
        />
        <div className="divide-y divide-border">
          {!route.canManage && (
            <Notice tone="info">
              {route.inviteMode
                ? route.authenticated
                  ? t('access.deniedMember')
                  : t('access.deniedAnonymous')
                : t('access.deniedSingle')}
            </Notice>
          )}
          {route.canManage && (
            <>
              <InviteManagement />
              <UserManagement />
            </>
          )}
        </div>
      </div>
    </div>
  )
}
