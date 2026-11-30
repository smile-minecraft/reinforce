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

describe('mock entity revise handlers', () => {
  const CARD_ID = '01a21714-c98d-716e-9b53-ead7c8ee810f'
  const reviseUrl = `/api/entities/knowledge_card/${CARD_ID}/revise`

  it('requires review permission to publish and preserves protected fields', async () => {
    const before = body(await handleMockRequest(`/api/knowledge_cards/${CARD_ID}`))

    const denied = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'contributor' },
      body: JSON.stringify({ publish_now: true, data: { title: 'Denied' } }),
    })
    assert.equal(denied.status, 403)

    const published = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'reviewer' },
      body: JSON.stringify({
        expected_updated_at: before.updated_at,
        publish_now: true,
        data: {
          id: 'tampered-id',
          created_at: '1970-01-01T00:00:00.000000Z',
          anchor_ids: ['tampered-anchor'],
          title: 'Published revision',
        },
      }),
    })
    assert.equal(published.status, 200)
    const result = body(published)
    assert.equal(result.published, true)
    assert.equal(result.applied, 1)
    assert.equal(result.proposal.status, 'approved')
    assert.equal(result.entity.id, CARD_ID)
    assert.equal(result.entity.created_at, before.created_at)
    assert.deepEqual(result.entity.anchor_ids, before.anchor_ids)
    assert.equal(result.entity.title, 'Published revision')
    assert.notEqual(result.entity.updated_at, before.updated_at)

    const after = body(await handleMockRequest(`/api/knowledge_cards/${CARD_ID}`))
    assert.equal(after.title, 'Published revision')
    assert.deepEqual(after.anchor_ids, before.anchor_ids)
  })

  it('rejects a stale expected_updated_at with 409', async () => {
    const conflict = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'reviewer' },
      body: JSON.stringify({
        expected_updated_at: '1970-01-01T00:00:00.000000Z',
        data: { title: 'Stale revision' },
      }),
    })
    assert.equal(conflict.status, 409)
    assert.equal(body(conflict).error.code, 'conflict')
  })

  it('creates a pending proposal for contributors without changing the entity', async () => {
    const before = body(await handleMockRequest(`/api/knowledge_cards/${CARD_ID}`))
    const pending = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'contributor' },
      body: JSON.stringify({
        expected_updated_at: before.updated_at,
        data: { title: 'Pending revision' },
      }),
    })
    assert.equal(pending.status, 200)
    const result = body(pending)
    assert.equal(result.published, false)
    assert.equal(result.applied, 1)
    assert.equal(result.proposal.status, 'pending')

    const after = body(await handleMockRequest(`/api/knowledge_cards/${CARD_ID}`))
    assert.equal(after.title, before.title)

    const proposal = await handleMockRequest(
      `/api/proposals/${encodeURIComponent(result.proposal.id)}`,
    )
    assert.equal(proposal.status, 200)
    assert.equal(body(proposal).status, 'pending')
  })

  it('rejects members and invalid revisions', async () => {
    const forbidden = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'member' },
      body: JSON.stringify({ data: { title: 'Member revision' } }),
    })
    assert.equal(forbidden.status, 403)

    const invalid = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'contributor' },
      body: JSON.stringify({ data: { title: '' } }),
    })
    assert.equal(invalid.status, 422)
    assert.equal(body(invalid).error.code, 'validation_failed')
    assert.ok(
      body(invalid).error.details.errors.some(
        (error: { field_path: string }) => error.field_path === 'title',
      ),
    )
  })
})
