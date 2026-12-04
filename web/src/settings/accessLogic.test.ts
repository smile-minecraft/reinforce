import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  DEFAULT_INVITE_SECS,
  INVITE_DURATIONS,
  MAX_INVITE_SECS,
  MIN_INVITE_SECS,
  buildInviteRequest,
  buildUserRequest,
  canManageAccess,
  defaultInviteForm,
  findGroupName,
  grantTargetName,
  inviteRegisterUrl,
  parseScopeSelectValue,
  scopeSelectValue,
  toUserForm,
  validateInviteForm,
  validatePasswordForm,
  validateUserForm,
} from './accessLogic.ts'

describe('access management permission', () => {
  it('allows only an authenticated invite-mode owner', () => {
    assert.equal(canManageAccess('invite', true, 'owner'), true)
    assert.equal(canManageAccess('invite', true, 'reviewer'), false)
    assert.equal(canManageAccess('invite', false, 'owner'), false)
    assert.equal(canManageAccess('single', true, 'owner'), false)
    assert.equal(canManageAccess(undefined, true, 'owner'), false)
  })
})

describe('invite form', () => {
  it('defaults to a seven-day member invite without grants', () => {
    assert.deepEqual(defaultInviteForm(), {
      role: 'member',
      expiresInSecs: 604_800,
      note: '',
      grants: [],
    })
  })

  it('offers 1, 7 and 30 days inside the range the server accepts', () => {
    assert.deepEqual(
      INVITE_DURATIONS.map((duration) => duration.secs),
      [86_400, 604_800, 2_592_000],
    )
    assert.equal(INVITE_DURATIONS[2].secs, MAX_INVITE_SECS)
    for (const duration of INVITE_DURATIONS) {
      assert.ok(duration.secs >= MIN_INVITE_SECS && duration.secs <= MAX_INVITE_SECS)
      assert.equal(
        validateInviteForm({ ...defaultInviteForm(), expiresInSecs: duration.secs }),
        null,
      )
    }
    assert.equal(INVITE_DURATIONS.some((duration) => duration.secs === DEFAULT_INVITE_SECS), true)
  })

  it('rejects owner role, invalid expiry and malformed grants', () => {
    assert.equal(validateInviteForm({ ...defaultInviteForm(), role: 'owner' as never }), 'role')
    assert.equal(validateInviteForm({ ...defaultInviteForm(), expiresInSecs: 59 }), 'expires_in_secs')
    assert.equal(validateInviteForm({ ...defaultInviteForm(), expiresInSecs: 60 }), null)
    assert.equal(
      validateInviteForm({
        ...defaultInviteForm(),
        grants: [{ scope_kind: 'subject_group', scope_id: ' ', role: 'member' }],
      }),
      'grants',
    )
    assert.equal(validateInviteForm(defaultInviteForm()), null)
  })

  it('accepts a subject scope when no group exists', () => {
    assert.equal(
      validateInviteForm({
        ...defaultInviteForm(),
        grants: [{ scope_kind: 'subject', scope_id: 'physics', role: 'contributor' }],
      }),
      null,
    )
  })

  it('sends scope_kind grants and drops empty notes', () => {
    const request = buildInviteRequest({
      role: 'contributor',
      expiresInSecs: 3600,
      note: '  cohort A  ',
      grants: [
        { scope_kind: 'subject_group', scope_id: ' group-a ', role: 'reviewer' },
        { scope_kind: 'subject', scope_id: ' calculus ', role: 'member' },
      ],
    })
    assert.deepEqual(request, {
      role: 'contributor',
      expires_in_secs: 3600,
      grants: [
        { scope_kind: 'subject_group', scope_id: 'group-a', role: 'reviewer' },
        { scope_kind: 'subject', scope_id: 'calculus', role: 'member' },
      ],
      note: 'cohort A',
    })
  })
})

describe('user form', () => {
  it('round-trips both grant scopes so editing never deletes access', () => {
    const user = {
      role: 'member' as const,
      disabled_at: '2026-01-02T00:00:00Z',
      grants: [
        { scope_kind: 'subject_group' as const, scope_id: 'g1', role: 'contributor' as const },
        { scope_kind: 'subject' as const, scope_id: 'physics', role: 'reviewer' as const },
      ],
    }
    const form = toUserForm(user)
    assert.deepEqual(form, { role: 'member', disabled: true, grants: user.grants })
    assert.deepEqual(buildUserRequest(form), {
      role: 'member',
      disabled: true,
      grants: user.grants,
    })
  })

  it('rejects grants without a scope before saving', () => {
    const form = toUserForm({
      role: 'reviewer',
      disabled_at: null,
      grants: [{ scope_kind: 'subject_group', scope_id: 'g1', role: 'member' }],
    })
    assert.equal(validateUserForm(form), null)
    assert.equal(
      validateUserForm({ ...form, grants: [{ scope_kind: 'subject_group', scope_id: ' ', role: 'member' }] }),
      'grants',
    )
    assert.equal(
      validateUserForm({ ...form, grants: [{ scope_kind: 'subject', scope_id: '', role: 'member' }] }),
      'grants',
    )
    assert.equal(validateUserForm({ ...form, role: 'bogus' as never }), 'role')
  })

  it('accepts a subject scope without a subject group', () => {
    const form = toUserForm({
      role: 'none',
      disabled_at: null,
      grants: [{ scope_kind: 'subject', scope_id: 'calculus', role: 'member' }],
    })
    assert.equal(validateUserForm(form), null)
    assert.deepEqual(buildUserRequest(form).grants, [
      { scope_kind: 'subject', scope_id: 'calculus', role: 'member' },
    ])
  })

  it('names a grant by its group or by the subject itself', () => {
    assert.equal(findGroupName([{ id: 'g1', name: 'Physics' }], 'g1'), 'Physics')
    assert.equal(findGroupName([], 'g2'), 'g2')
    assert.equal(grantTargetName([], { scope_kind: 'subject', scope_id: 'calculus' }), 'calculus')
    assert.equal(
      grantTargetName([{ id: 'g1', name: 'Physics' }], { scope_kind: 'subject_group', scope_id: 'g1' }),
      'Physics',
    )
  })
})

describe('scope picker values', () => {
  it('keeps the scope kind and a subject name that contains a colon', () => {
    for (const grant of [
      { scope_kind: 'subject_group' as const, scope_id: '01a21714-c98d-7000-8000-000000001002' },
      { scope_kind: 'subject' as const, scope_id: 'Chapter 1: Kinematics' },
    ]) {
      assert.deepEqual(parseScopeSelectValue(scopeSelectValue(grant)), grant)
    }
  })
})

describe('invite register link', () => {
  it('points at the login page with the code and keeps the app base path', () => {
    assert.equal(
      inviteRegisterUrl('https://notes.example', '/', 'abc 123'),
      'https://notes.example/login?invite=abc%20123',
    )
    assert.equal(
      inviteRegisterUrl('https://notes.example', '/app', 'code'),
      'https://notes.example/app/login?invite=code',
    )
    assert.equal(
      inviteRegisterUrl('https://notes.example', '/app/', 'code'),
      'https://notes.example/app/login?invite=code',
    )
  })
})

describe('password form', () => {
  it('matches server byte limits and confirmation', () => {
    assert.equal(validatePasswordForm('old', '', ''), 'new')
    assert.equal(validatePasswordForm('old', '1234567', '1234567'), 'new')
    assert.equal(validatePasswordForm('old', '12345678', '87654321'), 'confirm')
    assert.equal(validatePasswordForm('', '12345678', '12345678'), 'current')
    assert.equal(validatePasswordForm('old', '12345678', '12345678'), null)
  })
})
