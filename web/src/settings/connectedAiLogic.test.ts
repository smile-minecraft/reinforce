import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { AgentTokenSummary, CapabilityId, OAuthGrant } from '../api/types.ts'
import { mergeConnectedAi } from './connectedAiLogic.ts'

const ADMIN_CAPS: CapabilityId[] = [
  'read_public',
  'read_own',
  'write_own',
  'publish',
  'withdraw',
  'edit_public_own',
  'edit_public_any',
  'review',
  'verify',
  'comment',
  'resolve_comment_any',
  'delete_public',
  'revert_revision',
  'admin',
  'upload',
  'study',
]

function token(overrides: Partial<AgentTokenSummary>): AgentTokenSummary {
  return {
    id: 'tok-1',
    name: 'Claude',
    permissions: ['read'],
    created_at: '2026-01-01T00:00:00.000Z',
    last_used_at: null,
    ...overrides,
  }
}

function grant(overrides: Partial<OAuthGrant>): OAuthGrant {
  return {
    id: 'grant-1',
    client_id: 'client-1',
    client_name: 'ChatGPT',
    is_dynamic: false,
    permissions: ['read', 'write', 'upload', 'publish'],
    subject_group_id: null,
    created_at: '2026-01-02T00:00:00.000Z',
    last_used_at: null,
    revoked_at: null,
    ...overrides,
  }
}

const labels = { unnamedTokenName: 'Unnamed', unnamedGrantName: 'Connected app' }

describe('mergeConnectedAi', () => {
  it('merges tokens and grants into one freshest-first list', () => {
    const entries = mergeConnectedAi({
      tokens: [token({ last_used_at: '2026-02-01T00:00:00.000Z' })],
      grants: [grant({ last_used_at: '2026-03-01T00:00:00.000Z' })],
      caps: ADMIN_CAPS,
      ...labels,
    })
    assert.deepEqual(entries.map((entry) => entry.id), ['grant:grant-1', 'token:tok-1'])
    assert.deepEqual(entries.map((entry) => entry.kind), ['oauth', 'token'])
    assert.deepEqual(entries.map((entry) => entry.plan), ['propose', 'readonly'])
  })

  it('falls back to created time, then name, when never used', () => {
    const entries = mergeConnectedAi({
      tokens: [
        token({ id: 'tok-b', name: 'Beta', created_at: '2026-01-03T00:00:00.000Z' }),
        token({ id: 'tok-a', name: 'Alpha', created_at: '2026-01-03T00:00:00.000Z' }),
        token({ id: 'tok-c', name: 'Gamma', created_at: '2026-01-05T00:00:00.000Z' }),
      ],
      grants: [],
      caps: ADMIN_CAPS,
      ...labels,
    })
    assert.deepEqual(entries.map((entry) => entry.id), ['token:tok-c', 'token:tok-a', 'token:tok-b'])
  })

  it('uses the fallback names for unnamed tokens and grants', () => {
    const entries = mergeConnectedAi({
      tokens: [token({ name: null })],
      grants: [grant({ client_name: null })],
      caps: ADMIN_CAPS,
      ...labels,
    })
    const byId = new Map(entries.map((entry) => [entry.id, entry]))
    assert.equal(byId.get('token:tok-1')?.name, 'Unnamed')
    assert.equal(byId.get('grant:grant-1')?.name, 'Connected app')
    assert.equal(byId.get('token:tok-1')?.revokedAt, null)
  })

  it('drops disconnected grants so only live connections are listed', () => {
    const entries = mergeConnectedAi({
      tokens: [token({})],
      grants: [
        grant({ id: 'grant-live' }),
        grant({ id: 'grant-gone', revoked_at: '2026-04-01T00:00:00.000Z' }),
      ],
      caps: ADMIN_CAPS,
      ...labels,
    })
    assert.deepEqual(entries.map((entry) => entry.id).sort(), ['grant:grant-live', 'token:tok-1'])
  })

  it('copies effective caps from tokens and detects the full-access set', () => {
    const entries = mergeConnectedAi({
      tokens: [
        token({ id: 'tok-full', permissions: ['read', 'write'], effective_caps: ['read_public', 'write_own'] }),
      ],
      grants: [grant({ permissions: ['read', 'write', 'upload', 'publish', 'comment', 'study', 'review', 'admin'] })],
      caps: ADMIN_CAPS,
      ...labels,
    })
    const byId = new Map(entries.map((entry) => [entry.id, entry]))
    assert.deepEqual(byId.get('token:tok-full')?.effectiveCaps, ['read_public', 'write_own'])
    assert.equal(byId.get('grant:grant-1')?.fullAccess, true)
    assert.equal(byId.get('grant:grant-1')?.plan, 'full')
  })

  it('drops scope names the UI cannot explain from oauth grants', () => {
    const entries = mergeConnectedAi({
      tokens: [],
      grants: [grant({ permissions: ['read', 'offline_access', 'mcp:tools'] })],
      caps: ADMIN_CAPS,
      ...labels,
    })
    assert.deepEqual(entries[0]?.permissions, ['read'])
    assert.equal(entries[0]?.plan, 'readonly')
  })
})
