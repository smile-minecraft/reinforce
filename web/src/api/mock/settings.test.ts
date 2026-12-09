import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { handleMockRequest } from './handler.ts'

function body(res: { body: unknown }): any {
  return res.body as any
}

describe('mock server settings', () => {
  it('defaults site_name to null in meta and settings', async () => {
    const meta = await handleMockRequest('/api/meta')
    assert.equal(meta.status, 200)
    assert.equal(body(meta).site_name, null)
    const settings = await handleMockRequest('/api/settings')
    assert.equal(body(settings).site_name, null)
    assert.equal(body(settings).review_required, true)
  })

  it('sets, trims and clears site_name through PUT', async () => {
    const set = await handleMockRequest('/api/settings', {
      method: 'PUT',
      body: JSON.stringify({ site_name: '  CMU 學習站 ' }),
    })
    assert.equal(set.status, 200)
    assert.equal(body(set).site_name, 'CMU 學習站')
    assert.equal(body(set).review_required, true)

    const meta = await handleMockRequest('/api/meta')
    assert.equal(body(meta).site_name, 'CMU 學習站')

    const cleared = await handleMockRequest('/api/settings', {
      method: 'PUT',
      body: JSON.stringify({ site_name: null }),
    })
    assert.equal(body(cleared).site_name, null)
    const metaAfter = await handleMockRequest('/api/meta')
    assert.equal(body(metaAfter).site_name, null)

    const blank = await handleMockRequest('/api/settings', {
      method: 'PUT',
      body: JSON.stringify({ site_name: '   ' }),
    })
    assert.equal(body(blank).site_name, null)
  })

  it('keeps site_name when PUT omits it and updates review_required', async () => {
    await handleMockRequest('/api/settings', {
      method: 'PUT',
      body: JSON.stringify({ site_name: 'Keep Me' }),
    })
    const res = await handleMockRequest('/api/settings', {
      method: 'PUT',
      body: JSON.stringify({ review_required: false }),
    })
    assert.equal(body(res).site_name, 'Keep Me')
    assert.equal(body(res).review_required, false)
    await handleMockRequest('/api/settings', {
      method: 'PUT',
      body: JSON.stringify({ site_name: null, review_required: true }),
    })
  })

  it('rejects a site name over 60 characters', async () => {
    const res = await handleMockRequest('/api/settings', {
      method: 'PUT',
      body: JSON.stringify({ site_name: 'x'.repeat(61) }),
    })
    assert.equal(res.status, 400)
  })
})
