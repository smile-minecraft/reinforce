import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  useCreateInvite,
  useCreatePasswordResetLink,
  useInvites,
  useRevokeInvite,
  useRevokeUserSessions,
  useUpdateUser,
  useUsers,
} from '../api/hooks/useAccess'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import type { CreatedInvite, PasswordResetLink, UserAccount, UserRole } from '../api/types'
import { buildResetUrl, canChangeRole, countAdmins } from '../lib/authLogic'
import { formatDateTimeFull } from '../lib/format'
import { Notice } from '../components/Notice'
import { Pill } from '../components/Pill'
import { PageHeader } from '../components/PageHeader'
import { CopyButton } from '../settings/CopyButton'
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
} from '../settings/accessLogic'

const ROLE_LABEL_KEYS: Record<UserRole, string> = {
  user: 'access.roles.user',
  contributor: 'access.roles.contributor',
  admin: 'access.roles.admin',
}

function roleTone(role: UserRole): 'accent' | 'info' | 'neutral' {
  if (role === 'admin') return 'accent'
  if (role === 'contributor') return 'info'
  return 'neutral'
}

function CreatedInviteNotice({ created, onDismiss }: { created: CreatedInvite; onDismiss: () => void }) {
  const { t, i18n } = useTranslation()
  const link = inviteRegisterUrl(window.location.origin, import.meta.env.BASE_URL, created.code)
  return (
    <Notice tone="ok" action={<div className="flex flex-wrap items-center gap-2"><CopyButton value={link} label={t('access.invites.copyLink')} variant="solid" /><CopyButton value={created.code} label={t('access.invites.copy')} /></div>}>
      <p className="font-medium">{t('access.invites.createdTitle')}</p>
      <p className="mt-1 text-xs text-pretty">{t('access.invites.linkHint')}</p>
      <code className="mt-2 block break-all rounded-block bg-surface px-2 py-1 font-mono text-xs">{link}</code>
      <p className="mt-2 text-xs text-pretty">{t('access.invites.createdOnce')}</p>
      <code className="mt-1 block break-all font-mono text-xs">{created.code}</code>
      <p className="mt-2 text-xs">{t(ROLE_LABEL_KEYS[created.role])} · {t('access.invites.expiresAt', { value: formatDateTimeFull(created.expires_at, i18n.language) })}</p>
      <button type="button" onClick={onDismiss} className="mt-2 min-h-9 text-xs underline">{t('access.invites.dismiss')}</button>
    </Notice>
  )
}

function PendingInvites() {
  const { t, i18n } = useTranslation()
  const invitesQuery = useInvites(true)
  const revokeInvite = useRevokeInvite()
  const invites = invitesQuery.data?.invites ?? []
  return (
    <div className="space-y-2">
      <h3 className="text-sm font-medium text-ink">{t('access.invites.pending')}</h3>
      {invitesQuery.isError && <Notice tone="bad">{t('access.error.loadInvitesFailed')}</Notice>}
      {invitesQuery.isLoading && <p className="text-sm text-ink-muted">{t('common.loading')}</p>}
      {!invitesQuery.isLoading && !invitesQuery.isError && invites.length === 0 && <p className="text-sm text-ink-muted">{t('access.invites.empty')}</p>}
      {invites.length > 0 && (
        <ul className="rf-list rounded-block border border-border bg-canvas px-4">
          {invites.map((invite) => (
            <li key={invite.id} className="flex flex-wrap items-center justify-between gap-3 py-3">
              <div className="min-w-0 space-y-0.5">
                <p className="font-medium text-ink">{invite.note || t('access.invites.unnamed')}</p>
                <p className="text-xs text-pretty text-ink-muted">{t(ROLE_LABEL_KEYS[invite.role])}{invite.token_hint ? ' · ' + invite.token_hint : ''}</p>
                <p className="text-xs text-ink-muted">{t('access.invites.expiresAt', { value: formatDateTimeFull(invite.expires_at, i18n.language) })}</p>
              </div>
              <button type="button" disabled={revokeInvite.isPending} onClick={() => revokeInvite.mutate(invite.id)} className="rf-btn rf-btn-danger">{t('access.invites.revoke')}</button>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

function InviteSection() {
  const { t } = useTranslation()
  const createInvite = useCreateInvite()
  const [form, setForm] = useState(defaultInviteForm)
  const [created, setCreated] = useState<CreatedInvite | null>(null)
  const [formError, setFormError] = useState<string | null>(null)

  async function handleCreate() {
    const invalid = validateInviteForm(form)
    if (invalid) { setFormError(t(invalid === 'expires_in_secs' ? 'access.error.expires_in_secs' : 'access.error.role')); return }
    setFormError(null)
    try {
      setCreated(await createInvite.mutateAsync(buildInviteRequest(form)))
      setForm(defaultInviteForm())
    } catch { setFormError(t('access.error.createInviteFailed')) }
  }

  return (
    <section className="space-y-4" aria-labelledby="access-invite-heading">
      <div>
        <h2 id="access-invite-heading" className="text-lg font-semibold text-ink">{t('access.invites.title')}</h2>
        <p className="mt-1 max-w-[65ch] text-sm text-pretty text-ink-muted">{t('access.invites.subtitle')}</p>
      </div>
      {created && <CreatedInviteNotice created={created} onDismiss={() => setCreated(null)} />}
      <div className="space-y-5 rounded-block border border-border bg-canvas p-4 sm:p-5">
        <fieldset>
          <legend className="text-sm font-medium text-ink">{t('access.baseRole.legend')}</legend>
          <p className="mt-0.5 text-xs text-ink-muted">{t('access.baseRole.hintInvite')}</p>
          <div className="mt-2 flex flex-wrap gap-2">
            {ASSIGNABLE_ROLES.map((role) => (
              <label key={role} className={'inline-flex cursor-pointer items-center gap-2 rounded-control border px-3 py-2 text-sm ' + (form.role === role ? 'border-accent bg-accent-soft text-ink' : 'border-border bg-surface text-ink')}>
                <input type="radio" name="invite-role" checked={form.role === role} onChange={() => { if (isAssignableRole(role)) setForm({ ...form, role }) }} className="h-4 w-4 accent-accent" />
                <span>{t(ROLE_LABEL_KEYS[role])}</span>
              </label>
            ))}
          </div>
        </fieldset>
        <div className="grid gap-3 sm:grid-cols-2">
          <label className="block space-y-1 text-sm">
            <span className="block font-medium text-ink">{t('access.invites.durationLabel')}</span>
            <select value={form.expiresInSecs} onChange={(event) => setForm({ ...form, expiresInSecs: Number(event.target.value) })} className="rf-field">
              {INVITE_DURATIONS.map((duration) => (<option key={duration.secs} value={duration.secs}>{t('access.invites.duration', { count: duration.days })}</option>))}
            </select>
          </label>
          <label className="block space-y-1 text-sm">
            <span className="block font-medium text-ink">{t('access.invites.note')}</span>
            <input type="text" value={form.note} onChange={(event) => setForm({ ...form, note: event.target.value })} className="rf-field" placeholder={t('access.invites.notePlaceholder')} />
          </label>
        </div>
        {formError && <Notice tone="bad">{formError}</Notice>}
        <div className="flex flex-wrap gap-2">
          <button type="button" disabled={createInvite.isPending} onClick={() => void handleCreate()} className="rf-btn rf-btn-primary">{createInvite.isPending ? t('common.loading') : t('access.invites.create')}</button>
        </div>
      </div>
      <PendingInvites />
    </section>
  )
}

function ResetLinkResult({ link, onDismiss }: { link: PasswordResetLink; onDismiss: () => void }) {
  const { t } = useTranslation()
  const url = link.reset_url || buildResetUrl(window.location.origin, link.token)
  return (
    <div className="mt-3 space-y-2 rounded-block bg-canvas p-3 text-sm">
      <p className="text-ink">{t('access.users.resetLinkReady')}</p>
      <code className="block break-all font-mono text-xs">{url}</code>
      <div className="flex flex-wrap gap-2">
        <CopyButton value={url} label={t('access.users.copyResetLink')} variant="solid" />
        <button type="button" onClick={onDismiss} className="rf-btn rf-btn-quiet">{t('access.invites.dismiss')}</button>
      </div>
    </div>
  )
}

function UserRow({ user, actorUserId, users }: { user: UserAccount; actorUserId: string | null; users: UserAccount[] }) {
  const { t, i18n } = useTranslation()
  const updateUser = useUpdateUser()
  const revokeSessions = useRevokeUserSessions()
  const createReset = useCreatePasswordResetLink()
  const [form, setForm] = useState(() => toUserForm(user))
  const [resetLink, setResetLink] = useState<PasswordResetLink | null>(null)
  const [feedback, setFeedback] = useState<{ tone: 'ok' | 'bad'; text: string } | null>(null)
  const disabled = Boolean(user.disabled_at)
  const isSelf = actorUserId === user.user_id
  const lastAdmin = user.role === 'admin' && countAdmins(users) <= 1
  const roleGuard = canChangeRole({ actorUserId, target: user, nextRole: form.role, users })
  const invalid = validateUserForm(form)
  const canSave = !invalid && roleGuard.ok && (form.role !== user.role || form.disabled !== disabled)

  async function save() {
    setFeedback(null)
    if (invalid) { setFeedback({ tone: 'bad', text: t('access.error.role') }); return }
    if (!roleGuard.ok) { setFeedback({ tone: 'bad', text: t('access.errors.lastAdmin') }); return }
    try {
      await updateUser.mutateAsync({ id: user.user_id, body: buildUserRequest(form) })
      setFeedback({ tone: 'ok', text: t('access.users.saved') })
    } catch { setFeedback({ tone: 'bad', text: t('access.errors.lastAdmin') }) }
  }

  async function toggleDisabled() {
    const nextDisabled = !disabled
    if (isSelf && nextDisabled) { setFeedback({ tone: 'bad', text: t('access.errors.cannotDisableSelf') }); return }
    try {
      await updateUser.mutateAsync({ id: user.user_id, body: { disabled: nextDisabled } })
    } catch { setFeedback({ tone: 'bad', text: t('access.errors.cannotDisableSelf') }) }
  }

  async function makeResetLink() {
    setFeedback(null)
    try { setResetLink(await createReset.mutateAsync(user.user_id)) } catch { setFeedback({ tone: 'bad', text: t('access.users.resetFailed') }) }
  }

  return (
    <li className="py-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <p className="flex flex-wrap items-center gap-2 text-sm font-semibold text-ink">
            <span className="truncate">{user.display_name || user.username}</span>
            <Pill tone={roleTone(user.role)}>{t(ROLE_LABEL_KEYS[user.role])}</Pill>
            {disabled && <Pill tone="bad">{t('access.users.disabled')}</Pill>}
            {isSelf && <Pill tone="neutral">{t('access.users.you')}</Pill>}
          </p>
          <p className="text-xs text-ink-muted">@{user.username}</p>
          <p className="text-xs text-ink-muted">{t('access.users.lastLogin', { value: user.last_login_at ? formatDateTimeFull(user.last_login_at, i18n.language) : t('access.users.neverLogin') })}</p>
        </div>
      </div>
      <div className="mt-3 grid gap-3 sm:grid-cols-2">
        <label className="block space-y-1 text-sm">
          <span className="font-medium text-ink">{t('access.users.roleLabel')}</span>
          <select value={form.role} onChange={(event) => setForm({ ...form, role: event.target.value as UserRole })} className="rf-field" aria-describedby={lastAdmin ? 'last-admin-note-' + user.user_id : undefined}>
            {USER_ROLES.map((role) => (<option key={role} value={role}>{t(ROLE_LABEL_KEYS[role])}</option>))}
          </select>
        </label>
        <div className="flex flex-wrap items-end gap-2">
          <button type="button" disabled={!canSave || updateUser.isPending} onClick={() => void save()} className="rf-btn rf-btn-primary">{updateUser.isPending ? t('common.loading') : t('access.users.save')}</button>
          <button type="button" disabled={updateUser.isPending} onClick={() => void toggleDisabled()} className="rf-btn rf-btn-quiet">{disabled ? t('access.users.enable') : t('access.users.disable')}</button>
          <button type="button" disabled={revokeSessions.isPending} onClick={() => void revokeSessions.mutateAsync(user.user_id)} className="rf-btn rf-btn-quiet">{t('access.users.revokeSessions')}</button>
          <button type="button" disabled={createReset.isPending} onClick={() => void makeResetLink()} className="rf-btn rf-btn-quiet">{t('access.users.createResetLink')}</button>
        </div>
      </div>
      {lastAdmin && (<p id={'last-admin-note-' + user.user_id} className="mt-2 text-sm text-warn">{t('access.users.lastAdminNote')}</p>)}
      {isSelf && disabled === false && form.disabled && <p className="mt-2 text-sm text-warn">{t('access.errors.cannotDisableSelf')}</p>}
      {feedback && <div className="mt-3"><Notice tone={feedback.tone}>{feedback.text}</Notice></div>}
      {resetLink && <ResetLinkResult link={resetLink} onDismiss={() => setResetLink(null)} />}
    </li>
  )
}

export function AccessManagementPage() {
  const { t } = useTranslation()
  const { data: status } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(status?.authenticated))
  const route = deriveAccessRoute(status?.auth_mode, status?.authenticated, session?.caps)
  const usersQuery = useUsers(route.canManage)
  const users = useMemo(() => usersQuery.data?.users ?? [], [usersQuery.data])
  const actorUserId = session?.user_id ?? null

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="rf-page space-y-8">
        <PageHeader title={t('access.title')} description={t('access.subtitle')} />
        {!route.inviteMode ? (
          <Notice tone="info">{t('access.onlyInviteMode')}</Notice>
        ) : !route.authenticated ? (
          <Notice tone="warn">{t('access.error.signInToManage')}</Notice>
        ) : !route.canManage ? (
          <Notice tone="warn">{t('access.error.noPermission')}</Notice>
        ) : (
          <>
            <section className="space-y-3" aria-labelledby="access-users-heading">
              <h2 id="access-users-heading" className="text-lg font-semibold text-ink">{t('access.users.title')}</h2>
              <p className="text-sm text-ink-muted">{t('access.users.subtitle')}</p>
              {usersQuery.isError && <Notice tone="bad">{t('access.error.loadUsersFailed')}</Notice>}
              {usersQuery.isLoading && <p className="text-sm text-ink-muted">{t('common.loading')}</p>}
              {!usersQuery.isLoading && users.length > 0 && (
                <ul className="divide-y divide-border border-y border-border">
                  {users.map((user) => (<UserRow key={user.user_id} user={user} actorUserId={actorUserId} users={users} />))}
                </ul>
              )}
            </section>
            <InviteSection />
          </>
        )}
      </div>
    </div>
  )
}

