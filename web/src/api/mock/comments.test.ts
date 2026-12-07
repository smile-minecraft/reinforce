import assert from 'node:assert/strict'
import { afterEach, describe, it } from 'node:test'
import { handleMockRequest } from './handler.ts'
import { SEED_IDS, setMockPersonaOverride, type MockPersonaId } from './library.ts'

function body(res: { body: unknown }): any {
  return res.body as any
}

async function as(persona: MockPersonaId, path: string, init?: RequestInit) {
  setMockPersonaOverride(persona)
  return handleMockRequest(path, init)
}

afterEach(() => setMockPersonaOverride(null))

const NOTE = `/api/entities/note/${SEED_IDS.blakePublicNote}/comments`
const ANCHOR = {
  exact: 'triple point',
  prefix: 'The ',
  suffix: ' is the one temperature',
  block_hint: 'The triple point is',
  block_ref: 'knowledge_card:b1:blocks:0',
}

describe('mock comments on a public note', () => {
  it('walks Blake comments, Avery replies, contributor resolves', async () => {
    const created = await as('user-b', NOTE, {
      method: 'POST',
      body: JSON.stringify({ anchor: ANCHOR, body: '這個溫度壓力點要怎麼記？' }),
    })
    assert.equal(created.status, 200)
    const thread = body(created)
    assert.equal(thread.messages[0].body, '這個溫度壓力點要怎麼記？')
    assert.equal(thread.messages[0].author.display_name, 'Blake')

    const replied = await as('user-a', `/api/comment-threads/${thread.id}/messages`, {
      method: 'POST',
      body: JSON.stringify({ body: '三個相態同時存在的唯一點' }),
    })
    assert.equal(replied.status, 200)
    assert.equal(body(replied).messages.length, 2)
    assert.equal(body(replied).messages[1].author.display_name, 'Avery')

    const resolved = await as('contributor', `/api/comment-threads/${thread.id}/resolve`, {
      method: 'POST',
      body: JSON.stringify({ resolved: true }),
    })
    assert.equal(resolved.status, 200)
    assert.equal(body(resolved).resolved, true)
    assert.equal(body(resolved).resolved_by.display_name, 'Casey')

    const reopened = await as('contributor', `/api/comment-threads/${thread.id}/resolve`, {
      method: 'POST',
      body: JSON.stringify({ resolved: false }),
    })
    assert.equal(body(reopened).resolved, false)
  })

  it('lets authors edit and delete only their own words', async () => {
    const created = body(
      await as('user-b', NOTE, {
        method: 'POST',
        body: JSON.stringify({ anchor: ANCHOR, body: '原始問題' }),
      }),
    )
    const mineId = created.messages[0].id
    const forbidden = await as('user-a', `/api/comment-messages/${mineId}`, {
      method: 'PATCH',
      body: JSON.stringify({ body: '不能改別人的' }),
    })
    assert.equal(forbidden.status, 403)

    const edited = await as('user-b', `/api/comment-messages/${mineId}`, {
      method: 'PATCH',
      body: JSON.stringify({ body: '修改後的問題' }),
    })
    assert.equal(edited.status, 200)
    assert.equal(body(edited).messages[0].body, '修改後的問題')

    const deleted = await as('user-b', `/api/comment-messages/${mineId}`, { method: 'DELETE' })
    assert.equal(deleted.status, 200)
    const list = body(await as('user-a', NOTE))
    assert.equal(list.some((entry: { id: string }) => entry.id === created.id), false)
  })

  it('gives private content no comment entry point', async () => {
    const path = `/api/entities/note/${SEED_IDS.blakePrivateNote}/comments`
    assert.equal((await as('user-b', path)).status, 403)
    const posted = await as('user-b', path, {
      method: 'POST',
      body: JSON.stringify({ anchor: ANCHOR, body: '在私人筆記上留註解' }),
    })
    assert.equal(posted.status, 403)
    assert.equal((await as('user-a', path)).status, 404)
  })

  it('rejects an empty anchor or body', async () => {
    const noAnchor = await as('user-b', NOTE, {
      method: 'POST',
      body: JSON.stringify({ anchor: { exact: '' }, body: '沒有錨點' }),
    })
    assert.equal(noAnchor.status, 400)
    const noBody = await as('user-b', NOTE, {
      method: 'POST',
      body: JSON.stringify({ anchor: ANCHOR, body: '  ' }),
    })
    assert.equal(noBody.status, 400)
  })
})

describe('mock version history', () => {
  const CARD = SEED_IDS.blakePublicCard
  const VERSIONS = `/api/entities/knowledge_card/${CARD}/versions`

  it('records a direct write and restores it for an admin only', async () => {
    const before = body(await as('user-b', `/api/knowledge_cards/${CARD}`))
    const saved = await as('user-b', `/api/entities/knowledge_card/${CARD}`, {
      method: 'PUT',
      body: JSON.stringify({
        expected_updated_at: before.updated_at,
        data: { title: 'Triple point, revised' },
      }),
    })
    assert.equal(saved.status, 200)

    const trail = body(await as('user-a', VERSIONS))
    assert.ok(trail.length >= 2)
    assert.equal(trail[0].actor.display_name, 'Blake')
    assert.equal(trail[0].data.title, 'Triple point, revised')

    const denied = await as('contributor', `${VERSIONS}/1/restore`, {
      method: 'POST',
      body: JSON.stringify({ expected_updated_at: body(saved).updated_at }),
    })
    assert.equal(denied.status, 403)

    const current = body(await as('admin', `/api/knowledge_cards/${CARD}`))
    const restored = await as('admin', `${VERSIONS}/1/restore`, {
      method: 'POST',
      body: JSON.stringify({ expected_updated_at: current.updated_at }),
    })
    assert.equal(restored.status, 200)
    assert.equal(body(restored).can.restore, true)
    assert.equal(body(restored).title, 'Triple point')

    const afterTrail = body(await as('admin', VERSIONS))
    assert.equal(afterTrail.length, trail.length + 1)
    assert.equal(afterTrail[0].source, 'restore')
    assert.equal(afterTrail[0].restored_from, 1)
  })

  it('answers 404 for a version that does not exist', async () => {
    const current = body(await as('admin', `/api/knowledge_cards/${CARD}`))
    const missing = await as('admin', `${VERSIONS}/9999/restore`, {
      method: 'POST',
      body: JSON.stringify({ expected_updated_at: current.updated_at }),
    })
    assert.equal(missing.status, 404)
  })
})
