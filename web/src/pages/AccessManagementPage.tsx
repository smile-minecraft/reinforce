import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  useCreateInvite,
  useInvites,
  useRevokeInvite,
  useRevokeUserSessions,
  useUpdateUser,
  useUser,
  useUsers,
} from '../api/hooks/useAccess'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import { useCatalogSubjects } from '../api/hooks/useCatalogSubjects'
import { useSubjectGroups } from '../api/hooks/useSubjectGroups'
import type { CreatedInvite, UserAccount, UserRole } from '../api/types'
import { AccessSummary, RoleFields, ScopeGrantFields } from '../components/AccessPermissions'
import { Notice } from '../components/Notice'
import { PageHeader } from '../components/PageHeader'
import { CopyButton } from '../settings/CopyButton'
import { formatDateTimeFull } from '../lib/format'
import {
  ASSIGNABLE_ROLES,
  INVITE_DURATIONS,
  USER_ROLES,
  buildInviteRequest,
  buildUserRequest,
  defaultInviteForm,
  deriveAccessRoute,
  inviteRegisterUrl,
  isAssignableRole,
  toUserForm,
  validateInviteForm,
  validateUserForm,
  type SubjectGroupOption,
} from '../settings/accessLogic'

interface AccessCatalog {
  groups: SubjectGroupOption[]
  subjects: string[]
}

function formatDate(value: string | null | undefined, language?: string): string {
  return formatDateTimeFull(value, language)
}

/** The invite link is copied first: the plaintext code is shown only once. */
function CreatedInviteNotice({
  created,
  groups,
  onDismiss,
}: {
  created: CreatedInvite
  groups: SubjectGroupOption[]
  onDismiss: () => void
}) {
  const { t, i18n } = useTranslation()
  const link = inviteRegisterUrl(window.location.origin, import.meta.env.BASE_URL, created.code)

  return (
    <Notice
      tone="ok"
      action={
        <div className="flex flex-wrap items-center gap-2">
          <CopyButton value={link} label={t('access.invites.copyLink')} variant="solid" />
          <CopyButton value={created.code} label={t('access.invites.copy')} />
        </div>
      }
    >
      <p className="font-medium">{t('access.invites.createdTitle')}</p>
      <p className="mt-1 text-xs text-pretty">{t('access.invites.linkHint')}</p>
      <code className="mt-2 block break-all rounded bg-surface px-2 py-1 font-mono text-xs">
        {link}
      </code>
      <p className="mt-2 text-xs text-pretty">{t('access.invites.createdOnce')}</p>
      <code className="mt-1 block break-all font-mono text-xs">{created.code}</code>
      <p className="mt-2 text-xs">
        <AccessSummary role={created.role} grants={created.grants} groups={groups} />
        {' · '}
        {t('access.invites.expiresAt', { value: formatDate(created.expires_at, i18n.language) })}
      </p>
      <button type="button" onClick={onDismiss} className="mt-2 min-h-9 text-xs underline">
        {t('access.invites.dismiss')}
      </button>
    </Notice>
  )
}

function PendingInvites({ groups }: { groups: SubjectGroupOption[] }) {
  const { t, i18n } = useTranslation()
  const invitesQuery = useInvites(true)
  const revokeInvite = useRevokeInvite()
  const invites = invitesQuery.data?.invites ?? []

  return (
    <div className="space-y-2">
      <h3 className="text-sm font-medium text-ink">{t('access.invites.pending')}</h3>
      {invitesQuery.isError && <Notice tone="bad">{t('access.error.loadInvitesFailed')}</Notice>}
      {invitesQuery.isLoading && (
        <p className="text-sm text-ink-muted">{t('common.loading')}</p>
      )}
      {!invitesQuery.isLoading && !invitesQuery.isError && invites.length === 0 && (
        <p className="text-sm text-ink-muted">{t('access.invites.empty')}</p>
      )}
      {invites.length > 0 && (
        <ul className="rf-list rounded-xl border border-border bg-canvas px-4">
          {invites.map((invite) => (
            <li
              key={invite.id}
              className="flex flex-wrap items-center justify-between gap-3 py-3"
            >
              <div className="min-w-0 space-y-0.5">
                <p className="font-medium text-ink">
                  {invite.note || t('access.invites.unnamed')}
                </p>
                <p className="text-xs text-pretty text-ink-muted">
                  <AccessSummary role={invite.role} grants={invite.grants} groups={groups} />
                </p>
                <p className="text-xs text-ink-muted">
                  {t('access.invites.expiresAt', { value: formatDate(invite.expires_at, i18n.language) })}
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
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

function InviteSection({ groups, subjects }: AccessCatalog) {
  const { t, i18n } = useTranslation()
  const createInvite = useCreateInvite()
  const [form, setForm] = useState(defaultInviteForm)
  const [created, setCreated] = useState<CreatedInvite | null>(null)
  const [formError, setFormError] = useState<string | null>(null)

  async function handleCreate() {
    const invalid = validateInviteForm(form)
    if (invalid) {
      setFormError(t(`access.error.${invalid}`))
      return
    }
    setFormError(null)
    try {
      setCreated(await createInvite.mutateAsync(buildInviteRequest(form)))
      setForm(defaultInviteForm())
    } catch {
      setFormError(t('access.error.createInviteFailed'))
    }
  }

  return (
    <section className="space-y-4" aria-labelledby="access-invite-heading">
      <div>
        <h2 id="access-invite-heading" className="text-lg font-semibold text-ink">
          {t('access.invites.title')}
        </h2>
        <p className="mt-1 max-w-[65ch] text-sm text-pretty text-ink-muted">
          {t('access.invites.subtitle')}
        </p>
      </div>

      {created && (
        <CreatedInviteNotice
          created={created}
          groups={groups}
          onDismiss={() => setCreated(null)}
        />
      )}

      <div className="space-y-5 rounded-xl border border-border bg-canvas p-4 sm:p-5">
        <RoleFields
          legend={t('access.baseRole.legend')}
          hint={t('access.baseRole.hintInvite')}
          roles={ASSIGNABLE_ROLES}
          value={form.role}
          onChange={(role) => {
            if (isAssignableRole(role)) setForm({ ...form, role })
          }}
        />

        <div className="grid gap-3 sm:grid-cols-2">
          <label className="block space-y-1 text-sm">
            <span className="block font-medium text-ink">{t('access.invites.durationLabel')}</span>
            <select
              value={form.expiresInSecs}
              onChange={(event) =>
                setForm({ ...form, expiresInSecs: Number(event.target.value) })
              }
              className="rf-field"
            >
              {INVITE_DURATIONS.map((duration) => (
                <option key={duration.secs} value={duration.secs}>
                  {t('access.invites.duration', { count: duration.days })}
                </option>
              ))}
            </select>
          </label>
          <label className="block space-y-1 text-sm">
            <span className="block font-medium text-ink">{t('access.invites.note')}</span>
            <input
              type="text"
              value={form.note}
              onChange={(event) => setForm({ ...form, note: event.target.value })}
              className="rf-field"
              placeholder={t('access.invites.notePlaceholder')}
            />
          </label>
        </div>

        <ScopeGrantFields
          groups={groups}
          subjects={subjects}
          grants={form.grants}
          onChange={(grants) => setForm({ ...form, grants })}
        />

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

      <PendingInvites groups={groups} />
    </section>
  )
}

function MemberEditor({
  user,
  groups,
  subjects,
  onSaved,
  onCancel,
}: AccessCatalog & {
  user: UserAccount
  onSaved: () => void
  onCancel: () => void
}) {
  const { t, i18n } = useTranslation()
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
    <div className="mt-3 space-y-5 rounded-xl border border-border bg-canvas p-4 sm:p-5">
      <RoleFields
        legend={t('access.baseRole.legend')}
        hint={t('access.baseRole.hint')}
        roles={USER_ROLES}
        value={form.role}
        onChange={(role: UserRole) => setForm({ ...form, role })}
      />

      <ScopeGrantFields
        groups={groups}
        subjects={subjects}
        grants={form.grants}
        onChange={(grants) => setForm({ ...form, grants })}
      />

      <label className="flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          checked={form.disabled}
          onChange={(event) => setForm({ ...form, disabled: event.target.checked })}
        />
        <span>{t('access.users.disabled')}</span>
      </label>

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

function MemberSection({ groups, subjects }: AccessCatalog) {
  const { t, i18n } = useTranslation()
  const usersQuery = useUsers(true)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const userQuery = useUser(selectedId, Boolean(selectedId))
  const users = usersQuery.data?.users ?? []

  return (
    <section className="space-y-3" aria-labelledby="access-member-heading">
      <div>
        <h2 id="access-member-heading" className="text-lg font-semibold text-ink">
          {t('access.users.title')}
        </h2>
        <p className="mt-1 max-w-[65ch] text-sm text-pretty text-ink-muted">
          {t('access.users.subtitle')}
        </p>
      </div>

      {usersQuery.isError && <Notice tone="bad">{t('access.error.loadUsersFailed')}</Notice>}
      {usersQuery.isLoading && <p className="text-sm text-ink-muted">{t('common.loading')}</p>}
      {!usersQuery.isLoading && !usersQuery.isError && users.length === 0 && (
        <p className="text-sm text-ink-muted">{t('access.users.empty')}</p>
      )}

      {users.length > 0 && (
        <ul className="rf-list rounded-xl border border-border bg-canvas px-4">
          {users.map((user) => (
            <li key={user.user_id} className="py-3">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="min-w-0 space-y-0.5">
                  <p className="font-medium text-ink">{user.display_name}</p>
                  <p className="text-xs text-ink-muted">
                    {user.username} ·{' '}
                    {user.disabled_at
                      ? t('access.users.statusDisabled')
                      : t('access.users.statusActive')}
                  </p>
                  <p className="text-xs text-pretty text-ink-muted">
                    <AccessSummary role={user.role} grants={user.grants} groups={groups} />
                  </p>
                </div>
                <button
                  type="button"
                  className="rf-btn rf-btn-quiet"
                  aria-expanded={selectedId === user.user_id}
                  onClick={() =>
                    setSelectedId(selectedId === user.user_id ? null : user.user_id)
                  }
                >
                  {selectedId === user.user_id ? t('common.close') : t('access.users.edit')}
                </button>
              </div>
              {selectedId === user.user_id &&
                (userQuery.isError ? (
                  <Notice tone="bad">{t('access.error.loadUserFailed')}</Notice>
                ) : userQuery.data ? (
                  <MemberEditor
                    user={userQuery.data}
                    groups={groups}
                    subjects={subjects}
                    onSaved={() => void usersQuery.refetch()}
                    onCancel={() => setSelectedId(null)}
                  />
                ) : (
                  <p className="mt-3 text-sm text-ink-muted">{t('common.loading')}</p>
                ))}
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}

export function AccessManagementPage() {
  const { t, i18n } = useTranslation()
  const { data: status } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(status?.authenticated))
  const route = deriveAccessRoute(
    status?.auth_mode,
    status?.authenticated,
    status?.role ?? session?.role,
  )
  const groupsQuery = useSubjectGroups()
  const catalog = useCatalogSubjects()

  const groups = useMemo(
    () => (groupsQuery.data ?? []).map((group) => ({ id: group.id, name: group.name })),
    [groupsQuery.data],
  )

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="rf-page">
        <PageHeader title={t('access.title')} description={t('access.subtitle')} />
        <div className="mt-6 space-y-10">
          {!route.canManage ? (
            <Notice tone="info">
              {route.inviteMode
                ? route.authenticated
                  ? t('access.deniedMember')
                  : t('access.deniedAnonymous')
                : t('access.deniedSingle')}
            </Notice>
          ) : (
            <>
              <InviteSection groups={groups} subjects={catalog.subjects} />
              <MemberSection groups={groups} subjects={catalog.subjects} />
            </>
          )}
        </div>
      </div>
    </div>
  )
}
