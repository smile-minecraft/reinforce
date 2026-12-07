import assert from 'node:assert/strict'
import { after, describe, it } from 'node:test'
import { handleMockRequest } from './handler.ts'
import { setMockPersonaOverride, type MockPersonaId } from './library.ts'
import { REVIEW_SEED_IDS } from './reviewSeed.ts'

function body(res: { body: unknown }): any {
  return res.body as any
}

async function as(persona: MockPersonaId, path: string, init?: RequestInit) {
  setMockPersonaOverride(persona)
  return handleMockRequest(path, init)
}

const post = (data: unknown = {}): RequestInit => ({ method: 'POST', body: JSON.stringify(data) })
const NOTE = REVIEW_SEED_IDS.averyNote

describe('mock publish requests', () => {
  after(() => setMockPersonaOverride(null))

  it('runs send → pending → no self review → contributor approves → public', async () => {
    const sent = await as('user-a', `/api/entities/note/${NOTE}/publish`, post())
    assert.equal(sent.status, 200)
    const request = body(sent)
    assert.equal(request.status, 'pending')
    assert.equal(request.outdated, false)
    assert.deepEqual(request.submitted_by, {
      id: '01a21714-0000-7000-8000-0000000000a1',
      display_name: 'Avery',
      via_token: false,
    })
    // The two private cards travel with the note; Blake's public card does not.
    assert.deepEqual(
      request.payload.operations.map((op: { op: string; id: string }) => `${op.op}:${op.id}`),
      [
        `knowledge_card:${REVIEW_SEED_IDS.averyRuleCard}`,
        `knowledge_card:${REVIEW_SEED_IDS.averyFreedomCard}`,
        `note:${NOTE}`,
      ],
    )

    const mine = body(await as('user-a', '/api/proposals?status=pending&mine=true'))
    assert.ok(mine.some((p: { id: string }) => p.id === request.id))
    assert.equal((await as('user-a', '/api/proposals?status=pending')).status, 403)

    const self = await as(
      'user-a',
      `/api/proposals/${request.id}/approve`,
      post({ expected_updated_at: request.updated_at, verify: false }),
    )
    assert.equal(self.status, 403)

    const stale = await as(
      'contributor',
      `/api/proposals/${request.id}/approve`,
      post({ expected_updated_at: '2000-01-01T00:00:00.000Z', verify: false }),
    )
    assert.equal(stale.status, 409)
    assert.equal(body(stale).error.code, 'conflict')

    const approved = await as(
      'contributor',
      `/api/proposals/${request.id}/approve`,
      post({ expected_updated_at: request.updated_at, verify: false }),
    )
    assert.equal(approved.status, 200)
    assert.equal(body(approved).status, 'approved')

    const note = body(await as('user-b', `/api/notes/${NOTE}`))
    assert.equal(note.visibility, 'public')
    assert.equal(note.owner.display_name, 'Avery')
    const card = body(await as('user-b', `/api/knowledge_cards/${REVIEW_SEED_IDS.averyRuleCard}`))
    assert.equal(card.visibility, 'public')
  })

  it('refuses an outdated request and lets its sender withdraw a pending one', async () => {
    const outdated = body(
      await as('contributor', `/api/proposals/${REVIEW_SEED_IDS.outdatedRequest}`),
    )
    assert.equal(outdated.outdated, true)
    const refused = await as(
      'contributor',
      `/api/proposals/${REVIEW_SEED_IDS.outdatedRequest}/approve`,
      post({ expected_updated_at: outdated.updated_at, verify: false }),
    )
    assert.equal(refused.status, 409)
    assert.equal(body(refused).error.code, 'outdated')

    assert.equal(
      (await as('user-a', `/api/proposals/${REVIEW_SEED_IDS.changeRequest}/withdraw`, post())).status,
      404,
    )
    const withdrawn = await as('user-b', `/api/proposals/${REVIEW_SEED_IDS.outdatedRequest}/withdraw`, post())
    assert.equal(withdrawn.status, 200)
    assert.equal(body(withdrawn).status, 'withdrawn')
  })

  it('needs a reason to reject, and the sender reads it', async () => {
    const change = body(await as('admin', `/api/proposals/${REVIEW_SEED_IDS.changeRequest}`))
    assert.equal(change.submitted_by.via_token, true)
    assert.equal(change.base_payload.operations.length, 1)
    const blank = await as(
      'admin',
      `/api/proposals/${REVIEW_SEED_IDS.changeRequest}/reject`,
      post({ review_note: '  ' }),
    )
    assert.equal(blank.status, 400)
    const rejected = await as(
      'admin',
      `/api/proposals/${REVIEW_SEED_IDS.changeRequest}/reject`,
      post({ review_note: 'Keep the original tip wording.' }),
    )
    assert.equal(rejected.status, 200)
    const blakes = body(await as('user-b', '/api/proposals?status=rejected&mine=true'))
    const mineRejected = blakes.find((p: { id: string }) => p.id === REVIEW_SEED_IDS.changeRequest)
    assert.equal(mineRejected.review_note, 'Keep the original tip wording.')
    assert.equal(mineRejected.reviewed_by_name, 'Site admin')
  })
})
