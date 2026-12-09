import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { handleMockRequest } from './handler.ts'

function body(res: { body: unknown }): any {
  return res.body as any
}

describe('mock agent token endpoints', () => {
  it('creates a token with a one-time plaintext and lists summaries only', async () => {
    const created = await handleMockRequest('/api/auth/agent-tokens', {
      method: 'POST',
      body: JSON.stringify({ name: 'Claude custom name', permissions: ['read', 'write', 'upload', 'bogus'] }),
    })
    assert.equal(created.status, 200)
    assert.ok(body(created).token)
    assert.deepEqual(body(created).permissions, ['read', 'write', 'upload'])

    const listed = await handleMockRequest('/api/auth/agent-tokens')
    assert.equal(listed.status, 200)
    const tokens = body(listed).tokens as any[]
    const found = tokens.find((token) => token.id === body(created).id)
    assert.ok(found)
    assert.equal(found.token, undefined)
  })

  it('updates and revokes a token', async () => {
    const created = await handleMockRequest('/api/auth/agent-tokens', {
      method: 'POST',
      body: JSON.stringify({ name: 'Temp', permissions: ['read'] }),
    })
    const id = body(created).id
    const updated = await handleMockRequest('/api/auth/agent-tokens/' + encodeURIComponent(id), {
      method: 'PATCH',
      body: JSON.stringify({ permissions: ['read', 'export'] }),
    })
    assert.equal(updated.status, 200)
    assert.deepEqual(body(updated).permissions, ['read', 'export'])

    const revoked = await handleMockRequest('/api/auth/agent-tokens/' + encodeURIComponent(id), {
      method: 'DELETE',
    })
    assert.equal(revoked.status, 200)
    assert.equal(body(revoked).revoked, true)

    const listed = await handleMockRequest('/api/auth/agent-tokens')
    assert.equal(body(listed).tokens.some((token: any) => token.id === id), false)
  })

  it('answers 404 for unknown tokens', async () => {
    const res = await handleMockRequest('/api/auth/agent-tokens/nope', { method: 'DELETE' })
    assert.equal(res.status, 404)
  })
})

describe('mock oauth endpoints', () => {
  it('serves meta, grants and clients', async () => {
    const meta = await handleMockRequest('/api/oauth/meta')
    assert.equal(meta.status, 200)
    assert.equal(body(meta).dcr_enabled, true)
    assert.match(String(body(meta).mcp_url), /\/mcp$/)

    const grants = await handleMockRequest('/api/oauth/grants')
    assert.equal(grants.status, 200)
    assert.ok(Array.isArray(body(grants).grants))
    assert.ok(body(grants).grants.length > 0)

    const clients = await handleMockRequest('/api/oauth/clients')
    assert.equal(clients.status, 200)
    assert.ok(Array.isArray(body(clients).clients))
  })

  it('revokes a grant by stamping revoked_at', async () => {
    const before = await handleMockRequest('/api/oauth/grants')
    const grant = (body(before).grants as any[]).find((item) => !item.revoked_at)
    assert.ok(grant)
    const revoked = await handleMockRequest('/api/oauth/grants/' + encodeURIComponent(grant.id), {
      method: 'DELETE',
    })
    assert.equal(revoked.status, 200)
    const after = await handleMockRequest('/api/oauth/grants')
    const found = (body(after).grants as any[]).find((item) => item.id === grant.id)
    assert.ok(found.revoked_at)
  })

  it('creates and deletes a pre-registered client', async () => {
    const created = await handleMockRequest('/api/oauth/clients', {
      method: 'POST',
      body: JSON.stringify({
        name: 'Cursor',
        redirect_uris: ['https://cursor.example/oauth/callback'],
        is_confidential: true,
      }),
    })
    assert.equal(created.status, 200)
    assert.ok(body(created).client_id)
    assert.ok(body(created).client_secret)
    assert.equal(body(created).is_dynamic, false)

    const removed = await handleMockRequest(
      '/api/oauth/clients/' + encodeURIComponent(body(created).client_id),
      { method: 'DELETE' },
    )
    assert.equal(removed.status, 200)
    const listed = await handleMockRequest('/api/oauth/clients')
    assert.equal(body(listed).clients.some((client: any) => client.client_id === body(created).client_id), false)
  })

  it('rejects clients without a name or redirect URI', async () => {
    const res = await handleMockRequest('/api/oauth/clients', {
      method: 'POST',
      body: JSON.stringify({ name: '', redirect_uris: [], is_confidential: false }),
    })
    assert.equal(res.status, 400)
  })
})
