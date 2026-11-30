import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  buildInviteRequest,
  buildUserRequest,
  canManageAccess,
  defaultInviteForm,
  findGroupName,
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
  it('defaults to a one-day member invite without grants', () => {
    assert.deepEqual(defaultInviteForm(), {
      role: 'member',
      expiresInSecs: 86_400,
      note: '',
      grants: [],
    })
  })

  it('rejects owner role, invalid expiry and malformed grants', () => {
    assert.equal(validateInviteForm({ ...defaultInviteForm(), role: 'owner' as never }), 'role')
    assert.equal(validateInviteForm({ ...defaultInviteForm(), expiresInSecs: 59 }), 'expires_in_secs')
    assert.equal(
      validateInviteForm({
        ...defaultInviteForm(),
        grants: [{ scope_kind: 'subject_group', scope_id: ' ', role: 'member' }],
      }),
      'grants',
    )
    assert.equal(validateInviteForm(defaultInviteForm()), null)
  })

  it('sends scope_kind grants and drops empty notes', () => {
    const request = buildInviteRequest({
      role: 'contributor',
      expiresInSecs: 3600,
      note: '  cohort A  ',
      grants: [{ scope_kind: 'subject_group', scope_id: ' group-a ', role: 'reviewer' }],
    })
    assert.deepEqual(request, {
      role: 'contributor',
      expires_in_secs: 3600,
      grants: [{ scope_kind: 'subject_group', scope_id: 'group-a', role: 'reviewer' }],
      note: 'cohort A',
    })
  })
})

describe('user form', () => {
  it('keeps subject-group grants and follows disabled_at', () => {
    const form = toUserForm({
      role: 'member',
      disabled_at: '2026-01-02T00:00:00Z',
      grants: [
        { scope_kind: 'subject_group', scope_id: 'g1', role: 'contributor' },
        { scope_kind: 'subject', scope_id: 'physics', role: 'reviewer' },
      ],
    })
    assert.deepEqual(form, {
      role: 'member',
      disabled: true,
      grants: [{ scope_kind: 'subject_group', scope_id: 'g1', role: 'contributor' }],
    })
    assert.deepEqual(buildUserRequest(form).grants, form.grants)
  })

  it('rejects grants without a subject group before saving', () => {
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
  })

  it('shows a group name or falls back to its id', () => {
    assert.equal(findGroupName([{ id: 'g1', name: 'Physics' }], 'g1'), 'Physics')
    assert.equal(findGroupName([], 'g2'), 'g2')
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
