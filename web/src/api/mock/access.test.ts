import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { handleMockRequest } from './handler.ts'
import type { SubjectGroup } from '../types.ts'

const GROUP_ID = '01a21714-c98d-7000-8000-000000001002'

function body(res: { body: unknown }): any {
  return res.body as any
}

describe('mock access handlers', () => {
  it('lists invites and creates one with a one-time plaintext code', async () => {
    const initial = await handleMockRequest('/api/auth/invites')
    assert.equal(initial.status, 200)

    const created = await handleMockRequest('/api/auth/invites', {
      method: 'POST',
      body: JSON.stringify({
        role: 'contributor',
        expires_in_secs: 3600,
        grants: [{ scope_kind: 'subject_group', scope_id: GROUP_ID, role: 'reviewer' }],
      }),
    })
    assert.equal(created.status, 200)
    assert.match(String(body(created).code), /^mock-code-/)
    await handleMockRequest(`/api/auth/invites/${encodeURIComponent(body(created).id)}`, {
      method: 'DELETE',
    })

    const after = await handleMockRequest('/api/auth/invites')
    assert.equal(body(after).invites.some((invite: { id: string }) => invite.id === body(created).id), false)
  })

  it('rejects owner invites and unknown subject groups', async () => {
    const owner = await handleMockRequest('/api/auth/invites', {
      method: 'POST',
      body: JSON.stringify({ role: 'owner' }),
    })
    assert.equal(owner.status, 400)

    const missingGroup = await handleMockRequest('/api/auth/invites', {
      method: 'POST',
      body: JSON.stringify({
        grants: [{ scope_kind: 'subject_group', scope_id: 'missing-group', role: 'member' }],
      }),
    })
    assert.equal(missingGroup.status, 400)
  })

  it('updates a member role, disabled state and grants', async () => {
    const userId = '01a21714-0000-7000-8000-000000000002'
    const updated = await handleMockRequest(`/api/auth/users/${userId}`, {
      method: 'PATCH',
      body: JSON.stringify({
        role: 'reviewer',
        disabled: true,
        grants: [{ scope_kind: 'subject_group', scope_id: GROUP_ID, role: 'reviewer' }],
      }),
    })
    assert.equal(updated.status, 200)
    assert.equal(body(updated).role, 'reviewer')
    assert.ok(body(updated).disabled_at)
    assert.equal(body(updated).grants.length, 1)

    const sessions = await handleMockRequest(`/api/auth/users/${userId}/sessions`, {
      method: 'DELETE',
    })
    assert.equal(body(sessions).ok, true)
    assert.equal(body(sessions).revoked, 2)
  })

  it('checks password length and the demo current password', async () => {
    const short = await handleMockRequest('/api/auth/password', {
      method: 'POST',
      body: JSON.stringify({ current_password: 'current-pass', new_password: 'short' }),
    })
    assert.equal(short.status, 400)

    const wrong = await handleMockRequest('/api/auth/password', {
      method: 'POST',
      body: JSON.stringify({ current_password: 'nope', new_password: 'long-enough' }),
    })
    assert.equal(wrong.status, 401)

    const ok = await handleMockRequest('/api/auth/password', {
      method: 'POST',
      body: JSON.stringify({ current_password: 'current-pass', new_password: 'long-enough' }),
    })
    assert.equal(body(ok).ok, true)
  })

  it('keeps mock subject groups usable as grant targets', async () => {
    const groups = await handleMockRequest('/api/subject_groups')
    assert.ok(body(groups).some((group: SubjectGroup) => group.id === GROUP_ID))
  })
})
