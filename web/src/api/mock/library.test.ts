import assert from 'node:assert/strict'
import { afterEach, describe, it } from 'node:test'
import { handleMockRequest } from './handler.ts'
import { SEED_IDS, setMockPersonaOverride, type MockPersonaId } from './library.ts'
import { REVIEW_SEED_IDS } from './reviewSeed.ts'

function body(res: { body: unknown }): any {
  return res.body as any
}

async function as(persona: MockPersonaId, path: string, init?: RequestInit) {
  setMockPersonaOverride(persona)
  return handleMockRequest(path, init)
}

afterEach(() => setMockPersonaOverride(null))

describe('mock personal library', () => {
  it('starts Avery and Blake with only their own private drafts', async () => {
    const avery = body(await as('user-a', '/api/library/tree'))
    assert.equal(avery.mine.folders.length, 0)
    assert.deepEqual(
      avery.mine.entries.map((e: { id: string }) => e.id).sort(),
      [
        REVIEW_SEED_IDS.averyNote,
        REVIEW_SEED_IDS.averyRuleCard,
        REVIEW_SEED_IDS.averyFreedomCard,
        REVIEW_SEED_IDS.averySlopeCard,
        REVIEW_SEED_IDS.averyVaporCard,
      ].sort(),
    )
    assert.ok(avery.public.entries.some((e: { id: string }) => e.id === SEED_IDS.blakePublicNote))

    const blake = body(await as('user-b', '/api/library/tree'))
    assert.deepEqual(
      blake.mine.entries.map((e: { id: string }) => e.id).sort(),
      [SEED_IDS.blakePrivateCard, SEED_IDS.blakePrivateNote].sort(),
    )
    assert.ok(blake.public.entries.every((e: { visibility: string }) => e.visibility === 'public'))
  })

  it('hides private content from everyone else, administrators included', async () => {
    for (const persona of ['user-a', 'contributor', 'admin'] as const) {
      const res = await as(persona, `/api/notes/${SEED_IDS.blakePrivateNote}`)
      assert.equal(res.status, 404, persona)
      const list = body(await as(persona, '/api/knowledge_cards'))
      assert.equal(list.some((c: { id: string }) => c.id === SEED_IDS.blakePrivateCard), false)
    }
    const own = await as('user-b', `/api/notes/${SEED_IDS.blakePrivateNote}`)
    assert.equal(own.status, 200)
    assert.deepEqual(body(own).can, {
      edit: true,
      delete: true,
      publish: true,
      comment: false,
      review: false,
      restore: false,
    })
  })

  it('lets the owner and curators edit public content, but not other learners', async () => {
    const path = `/api/knowledge_cards/${SEED_IDS.blakePublicCard}`
    assert.equal(body(await as('user-a', path)).can.edit, false)
    assert.equal(body(await as('user-b', path)).can.edit, true)
    assert.equal(body(await as('contributor', path)).can.edit, true)
    assert.equal(body(await as('contributor', path)).can.delete, false)
    assert.equal(body(await as('admin', path)).can.delete, true)
    assert.equal(body(await as('user-a', path)).owner.display_name, 'Blake')
  })

  it('creates private records owned by the caller and writes them with conflict checks', async () => {
    const created = await as('user-a', '/api/entities', {
      method: 'POST',
      body: JSON.stringify({ kind: 'knowledge_card', data: { title: 'Mine', subject: 'biology' } }),
    })
    assert.equal(created.status, 200)
    const card = body(created)
    assert.equal(card.visibility, 'private')
    assert.equal(card.owner.display_name, 'Avery')

    assert.equal((await as('user-b', `/api/knowledge_cards/${card.id}`)).status, 404)
    const forbidden = await as('user-b', `/api/entities/knowledge_card/${card.id}`, {
      method: 'PUT',
      body: JSON.stringify({ expected_updated_at: card.updated_at, data: { title: 'x' } }),
    })
    assert.equal(forbidden.status, 404)

    const saved = await as('user-a', `/api/entities/knowledge_card/${card.id}`, {
      method: 'PUT',
      body: JSON.stringify({
        expected_updated_at: card.updated_at,
        data: { title: 'Mine, edited', visibility: 'public', owner: { id: 'x', display_name: 'x' } },
      }),
    })
    assert.equal(saved.status, 200)
    assert.equal(body(saved).title, 'Mine, edited')
    assert.equal(body(saved).visibility, 'private')
    assert.equal(body(saved).owner.display_name, 'Avery')

    const stale = await as('user-a', `/api/entities/knowledge_card/${card.id}`, {
      method: 'PUT',
      body: JSON.stringify({ expected_updated_at: card.updated_at, data: { title: 'late' } }),
    })
    assert.equal(stale.status, 409)

    const tree = body(await as('user-a', '/api/library/tree'))
    assert.ok(tree.mine.entries.some((e: { id: string }) => e.id === card.id))
  })

  it('refuses a public edit from a learner who does not own it', async () => {
    const current = body(await as('user-a', `/api/knowledge_cards/${SEED_IDS.blakePublicCard}`))
    const res = await as('user-a', `/api/entities/knowledge_card/${SEED_IDS.blakePublicCard}`, {
      method: 'PUT',
      body: JSON.stringify({ expected_updated_at: current.updated_at, data: { title: 'nope' } }),
    })
    assert.equal(res.status, 403)
  })

  it('manages private folders per account', async () => {
    const created = body(
      await as('user-a', '/api/library/folders', {
        method: 'POST',
        body: JSON.stringify({ name: 'Semester 1', subjects: ['biology'] }),
      }),
    )
    assert.equal(created.name, 'Semester 1')
    assert.equal((await as('user-b', `/api/library/folders/${created.id}`, { method: 'DELETE' })).status, 404)
    const renamed = body(
      await as('user-a', `/api/library/folders/${created.id}`, {
        method: 'PATCH',
        body: JSON.stringify({ name: 'Term 1' }),
      }),
    )
    assert.equal(renamed.name, 'Term 1')
    assert.equal((await as('user-a', `/api/library/folders/${created.id}`, { method: 'DELETE' })).status, 200)
    const tree = body(await as('user-a', '/api/library/tree'))
    assert.equal(tree.mine.folders.some((f: { id: string }) => f.id === created.id), false)
  })

  it('creates a single-choice question that a study session can serve', async () => {
    const created = await as('user-a', '/api/entities', {
      method: 'POST',
      body: JSON.stringify({
        kind: 'question_card',
        data: {
          subject: 'biology',
          stem_blocks: [{ type: 'markdown', text: 'Which organelle makes ATP?' }],
          options: [
            { key: 'A', content: 'Mitochondrion', linked_card_ids: [] },
            { key: 'B', content: 'Ribosome', linked_card_ids: [] },
          ],
          answer: ['A'],
        },
      }),
    })
    assert.equal(created.status, 200)
    const question = body(created)
    const session = body(
      await as('user-a', '/api/study/sessions', {
        method: 'POST',
        body: JSON.stringify({ mode: 'topic_drill', question_ids: [question.id] }),
      }),
    )
    assert.equal(session.question_count, 1)
    const other = body(
      await as('user-b', '/api/study/sessions', {
        method: 'POST',
        body: JSON.stringify({ mode: 'topic_drill', question_ids: [question.id] }),
      }),
    )
    assert.equal(other.question_count, 0)
  })
})
