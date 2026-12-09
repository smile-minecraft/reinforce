import assert from 'node:assert/strict'
import { after, describe, it } from 'node:test'
import { handleMockRequest } from './handler.ts'

function body(res: { body: unknown }): any {
  return res.body as any
}

describe('mock subject group handler', () => {
  let createdId = ''

  it('creates, patches and deletes groups against the mock state', async () => {
    const created = await handleMockRequest('/api/subject_groups', {
      method: 'POST',
      body: JSON.stringify({ name: 'Mock fail probe', subjects: [] }),
    })
    assert.equal(created.status, 200)
    createdId = String(body(created).id)
    assert.ok(createdId)

    const patched = await handleMockRequest(`/api/subject_groups/${createdId}`, {
      method: 'PATCH',
      body: JSON.stringify({ name: 'Mock fail probe renamed' }),
    })
    assert.equal(patched.status, 200)
    assert.equal(body(patched).name, 'Mock fail probe renamed')
  })

  it('answers 403 for subject-group writes when mockFail=subject_groups is on the request', async () => {
    for (const method of ['POST', 'PATCH', 'DELETE'] as const) {
      const path =
        method === 'POST'
          ? '/api/subject_groups?mockFail=subject_groups'
          : `/api/subject_groups/${createdId}?mockFail=subject_groups`
      const res = await handleMockRequest(path, {
        method,
        body: method === 'GET' ? undefined : JSON.stringify({ name: 'should not stick' }),
      })
      assert.equal(res.status, 403, method)
      assert.equal(body(res).error.code, 'forbidden')
    }
    // The failed writes must not have changed the stored group.
    const list = await handleMockRequest('/api/subject_groups')
    assert.equal(list.status, 200)
    const kept = (body(list) as Array<{ id: string; name: string }>).find((g) => g.id === createdId)
    assert.equal(kept?.name, 'Mock fail probe renamed')
  })

  after(async () => {
    if (!createdId) return
    const removed = await handleMockRequest(`/api/subject_groups/${createdId}`, { method: 'DELETE' })
    assert.equal(removed.status, 200)
  })
})
