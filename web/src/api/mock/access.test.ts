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

  it('keeps subject-scope grants, which need no existing subject group', async () => {
    const userId = '01a21714-0000-7000-8000-000000000002'
    const updated = await handleMockRequest(`/api/auth/users/${userId}`, {
      method: 'PATCH',
      body: JSON.stringify({
        grants: [{ scope_kind: 'subject', scope_id: 'calculus', role: 'member' }],
      }),
    })
    assert.equal(updated.status, 200)
    assert.deepEqual(body(updated).grants, [
      {
        id: `${userId}-grant-0`,
        user_id: userId,
        scope_kind: 'subject',
        scope_id: 'calculus',
        role: 'member',
        granted_by: '01a21714-0000-7000-8000-000000000001',
        created_at: body(updated).grants[0].created_at,
      },
    ])

    const created = await handleMockRequest('/api/auth/invites', {
      method: 'POST',
      body: JSON.stringify({
        grants: [{ scope_kind: 'subject', scope_id: 'not-yet-written', role: 'reviewer' }],
      }),
    })
    assert.equal(created.status, 200)
    assert.deepEqual(body(created).grants, [
      { scope_kind: 'subject', scope_id: 'not-yet-written', role: 'reviewer' },
    ])
    await handleMockRequest(`/api/auth/invites/${encodeURIComponent(body(created).id)}`, {
      method: 'DELETE',
    })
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
      body: JSON.stringify({
        expected_updated_at: before.updated_at,
        publish_now: true,
        data: { title: 'Denied' },
      }),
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
          verification: 'verified',
          unsure_count: 99,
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
    assert.equal(result.entity.verification, 'unchecked')
    assert.equal(result.entity.unsure_count, before.unsure_count)
    assert.equal(result.entity.title, 'Published revision')
    assert.notEqual(result.entity.updated_at, before.updated_at)

    const after = body(await handleMockRequest(`/api/knowledge_cards/${CARD_ID}`))
    assert.equal(after.title, 'Published revision')
    assert.deepEqual(after.anchor_ids, before.anchor_ids)
  })

  it('freezes verification and unsure_count and downgrades verification for non-owners', async () => {
    const cards = body(await handleMockRequest('/api/knowledge_cards'))
    const target = cards.find((card: any) => card.id !== CARD_ID && card.verification === 'verified')
    assert.ok(target)
    const url = `/api/entities/knowledge_card/${target.id}/revise`
    const before = body(await handleMockRequest(`/api/knowledge_cards/${target.id}`))

    const reviewer = await handleMockRequest(url, {
      method: 'POST',
      headers: { 'x-mock-role': 'reviewer' },
      body: JSON.stringify({
        expected_updated_at: before.updated_at,
        publish_now: true,
        data: { verification: 'verified', unsure_count: 99, id: 'tampered-id' },
      }),
    })
    assert.equal(reviewer.status, 200)
    assert.equal(body(reviewer).entity.verification, 'unchecked')
    assert.notEqual(before.verification, 'unchecked')
    assert.equal(body(reviewer).entity.unsure_count, before.unsure_count)
    assert.equal(body(reviewer).entity.id, target.id)

    const afterReviewer = body(await handleMockRequest(`/api/knowledge_cards/${target.id}`))
    assert.equal(afterReviewer.verification, 'unchecked')
    assert.equal(afterReviewer.unsure_count, before.unsure_count)

    const owner = await handleMockRequest(url, {
      method: 'POST',
      headers: { 'x-mock-role': 'owner' },
      body: JSON.stringify({
        expected_updated_at: afterReviewer.updated_at,
        publish_now: true,
        data: { verification: 'verified', unsure_count: 42 },
      }),
    })
    assert.equal(owner.status, 200)
    assert.equal(body(owner).entity.verification, afterReviewer.verification)
    assert.equal(body(owner).entity.unsure_count, afterReviewer.unsure_count)
  })

  it('rejects a stale expected_updated_at with 409 and reports the current timestamp', async () => {
    const before = body(await handleMockRequest(`/api/knowledge_cards/${CARD_ID}`))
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
    assert.equal(body(conflict).error.details.current_updated_at, before.updated_at)

    const ownerConflict = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'owner' },
      body: JSON.stringify({
        expected_updated_at: '1970-01-01T00:00:00.000000Z',
        data: { title: 'Stale owner revision' },
      }),
    })
    assert.equal(ownerConflict.status, 409)
    assert.equal(body(ownerConflict).error.details.current_updated_at, before.updated_at)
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
    assert.equal(result.applied, 0)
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
    const before = body(await handleMockRequest(`/api/knowledge_cards/${CARD_ID}`))
    const forbidden = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'member' },
      body: JSON.stringify({
        expected_updated_at: before.updated_at,
        data: { title: 'Member revision' },
      }),
    })
    assert.equal(forbidden.status, 403)

    const invalid = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'contributor' },
      body: JSON.stringify({ expected_updated_at: before.updated_at, data: { title: '' } }),
    })
    assert.equal(invalid.status, 422)
    assert.equal(body(invalid).error.code, 'validation_failed')
    assert.ok(
      body(invalid).error.details.errors.some(
        (error: { field_path: string }) => error.field_path === 'title',
      ),
    )
  })

  it('requires expected_updated_at for versioned kinds and rejects it for unversioned kinds', async () => {
    const noteId = body(await handleMockRequest('/api/notes'))[0].id
    const questionId = body(await handleMockRequest('/api/questions'))[0].id
    for (const [kind, id] of [
      ['knowledge_card', CARD_ID],
      ['question_card', questionId],
      ['note', noteId],
    ] as const) {
      const missing = await handleMockRequest(`/api/entities/${kind}/${id}/revise`, {
        method: 'POST',
        body: JSON.stringify({ data: { title: 'Unversioned revision' } }),
      })
      assert.equal(missing.status, 400, kind)
      assert.equal(body(missing).error.code, 'invalid_request')
    }

    const examSetId = body(await handleMockRequest('/api/exam_sets'))[0].id
    const questionGroupId = body(await handleMockRequest('/api/question_groups'))[0].id
    for (const [kind, id] of [
      ['exam_set', examSetId],
      ['question_group', questionGroupId],
    ] as const) {
      const unsupported = await handleMockRequest(`/api/entities/${kind}/${id}/revise`, {
        method: 'POST',
        body: JSON.stringify({
          expected_updated_at: '2026-01-01T00:00:00.000000Z',
          data: { title: 'Versioned revision' },
        }),
      })
      assert.equal(unsupported.status, 400, kind)
      assert.equal(body(unsupported).error.code, 'invalid_request')
    }
  })

  it('rejects unknown entity kinds with 400 and non-object data with 422', async () => {
    const unknownKind = await handleMockRequest('/api/entities/unknown_kind/some-id/revise', {
      method: 'POST',
      body: JSON.stringify({ data: { title: 'Unknown' } }),
    })
    assert.equal(unknownKind.status, 400)
    assert.equal(body(unknownKind).error.code, 'invalid_request')

    const before = body(await handleMockRequest(`/api/knowledge_cards/${CARD_ID}`))
    for (const data of [[], 'not-an-object', 42]) {
      const invalid = await handleMockRequest(reviseUrl, {
        method: 'POST',
        headers: { 'x-mock-role': 'owner' },
        body: JSON.stringify({ expected_updated_at: before.updated_at, data }),
      })
      assert.equal(invalid.status, 422)
      assert.equal(body(invalid).error.code, 'validation_failed')
      assert.deepEqual(body(invalid).error.details.errors, [
        {
          op_index: null,
          temp_ref: null,
          field_path: 'data',
          rule: 'operation_shape',
          message: 'data must be an object',
        },
      ])
    }
  })

  it('checks shape and existence before permission, and hides conflicts from members', async () => {
    const badShape = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'member' },
      body: JSON.stringify({ data: { title: 'No version' } }),
    })
    assert.equal(badShape.status, 400)

    const missingEntity = await handleMockRequest(
      '/api/entities/knowledge_card/missing-card/revise',
      {
        method: 'POST',
        headers: { 'x-mock-role': 'member' },
        body: JSON.stringify({
          expected_updated_at: '2026-01-01T00:00:00.000000Z',
          data: { title: 'Missing' },
        }),
      },
    )
    assert.equal(missingEntity.status, 404)
    assert.equal(body(missingEntity).error.code, 'not_found')

    const memberStale = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'member' },
      body: JSON.stringify({
        expected_updated_at: '1970-01-01T00:00:00.000000Z',
        data: { title: 'Stale' },
      }),
    })
    assert.equal(memberStale.status, 403)
    assert.equal(body(memberStale).error.code, 'forbidden')

    const ownerStale = await handleMockRequest(reviseUrl, {
      method: 'POST',
      headers: { 'x-mock-role': 'owner' },
      body: JSON.stringify({
        expected_updated_at: '1970-01-01T00:00:00.000000Z',
        data: { title: 'Stale' },
      }),
    })
    assert.equal(ownerStale.status, 409)
    assert.equal(body(ownerStale).error.code, 'conflict')
    assert.ok(body(ownerStale).error.details.current_updated_at)
  })

  it('counts one applied entity when publishing without field changes', async () => {
    const noteId = '01a21714-c98d-769f-be7a-f92b11e5cc60'
    const before = body(await handleMockRequest(`/api/notes/${noteId}`))
    const published = await handleMockRequest(`/api/entities/note/${noteId}/revise`, {
      method: 'POST',
      headers: { 'x-mock-role': 'reviewer' },
      body: JSON.stringify({
        expected_updated_at: before.updated_at,
        publish_now: true,
        data: {},
      }),
    })
    assert.equal(published.status, 200)
    assert.equal(body(published).published, true)
    assert.equal(body(published).applied, 1)
  })
})
