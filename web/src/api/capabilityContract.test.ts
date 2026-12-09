import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'
import type { CapabilityId, UserRole } from './types.ts'
import { AGENT_PERMISSIONS } from '../settings/permissions.ts'
import { handleMockRequest } from './mock/handler.ts'

// Server contract, pinned here so the web client cannot drift again.
// Capabilities: crates/reinforce-server/src/auth.rs capability_name
// (mirrors the Capability enum in crates/reinforce-core/src/db/access.rs).
export const SERVER_CAPABILITIES: CapabilityId[] = [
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

// Agent permissions: AgentPermission in crates/reinforce-core/src/db/auth.rs
// (ALL in declaration order, parsed by its FromStr impl).
export const SERVER_AGENT_PERMISSIONS = [
  'read',
  'write',
  'upload',
  'publish',
  'comment',
  'study',
  'review',
  'admin',
] as const

// Role ceilings: role_caps in crates/reinforce-core/src/db/access.rs.
export const SERVER_ROLE_CAPS: Record<UserRole, CapabilityId[]> = {
  user: [
    'read_public',
    'read_own',
    'write_own',
    'publish',
    'withdraw',
    'edit_public_own',
    'comment',
    'upload',
    'study',
  ],
  contributor: [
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
    'upload',
    'study',
  ],
  admin: [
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
  ],
}

const sorted = (values: readonly string[]) => [...values].sort()

function typeLiterals(file: string, typeName: string): string[] {
  const source = readFileSync(new URL(file, import.meta.url), 'utf8')
  const start = source.indexOf('export type ' + typeName + ' =')
  assert.ok(start >= 0, typeName + ' declaration not found in ' + file)
  const block = source.slice(start).split('\n\n')[0]
  return [...block.matchAll(/'([a-z_]+)'/g)].map((item) => item[1])
}

describe('server capability contract', () => {
  it('CapabilityId is exactly the server capability set', () => {
    assert.deepEqual(sorted(typeLiterals('./types.ts', 'CapabilityId')), sorted(SERVER_CAPABILITIES))
  })

  it('AGENT_PERMISSIONS is exactly the server permission set in server order', () => {
    assert.deepEqual(AGENT_PERMISSIONS, [...SERVER_AGENT_PERMISSIONS])
  })

  it('api AgentPermission type is exactly the server permission set', () => {
    assert.deepEqual(sorted(typeLiterals('./types.ts', 'AgentPermission')), sorted(SERVER_AGENT_PERMISSIONS))
    const source = readFileSync(new URL('./types.ts', import.meta.url), 'utf8')
    const start = source.indexOf('export type AgentPermission =')
    assert.ok(start >= 0, 'AgentPermission declaration missing')
    const declared = source.slice(start).split('\n').slice(0, 9).map((line) => line.trim())
    assert.deepEqual(declared, [
      'export type AgentPermission =',
      "| 'read'",
      "| 'write'",
      "| 'upload'",
      "| 'publish'",
      "| 'comment'",
      "| 'study'",
      "| 'review'",
      "| 'admin'",
    ])
  })

  it('mock session caps match role_caps for every role', async () => {
    const roles: UserRole[] = ['user', 'contributor', 'admin']
    for (const role of roles) {
      const session = await handleMockRequest('/api/auth/session', {
        headers: { 'x-mock-role': role },
      })
      assert.equal(session.status, 200, role)
      const body = session.body as { caps: string[]; can_submit_proposals: boolean; can_review: boolean; can_manage_tokens: boolean }
      assert.deepEqual(sorted(body.caps), sorted(SERVER_ROLE_CAPS[role]), role)
      // Server flags: contributor-and-up for submit/upload, review cap for review,
      // interactive session (no token restriction) for managing own tokens.
      assert.equal(body.can_submit_proposals, role !== 'user', role)
      assert.equal(body.can_review, role !== 'user', role)
      assert.equal(body.can_manage_tokens, true, role)
    }
  })

  it('mocked setup session also reports the full admin caps', async () => {
    const session = await handleMockRequest('/api/auth/session')
    const body = session.body as { caps: string[] }
    assert.deepEqual(sorted(body.caps), sorted(SERVER_ROLE_CAPS.admin))
  })

  it('mock rejects agent permission names outside the server set', async () => {
    const invalid = await handleMockRequest('/api/auth/agent-tokens', {
      method: 'POST',
      body: JSON.stringify({ name: 'Bad', permissions: ['read', 'export'] }),
    })
    assert.equal(invalid.status, 400)
    assert.equal((invalid.body as { error: { code: string } }).error.code, 'invalid_request')

    const unknown = await handleMockRequest('/api/auth/agent-tokens', {
      method: 'POST',
      body: JSON.stringify({ name: 'Bad', permissions: ['read', 'bogus'] }),
    })
    assert.equal(unknown.status, 400)

    const valid = await handleMockRequest('/api/auth/agent-tokens', {
      method: 'POST',
      body: JSON.stringify({ name: 'Good', permissions: ['read', 'publish', 'write', 'comment', 'study'] }),
    })
    assert.equal(valid.status, 200)
    assert.deepEqual((valid.body as { permissions: string[] }).permissions, ['read', 'write', 'publish', 'comment', 'study'])
  })

  it('mock rejects updating a token to an unknown permission name', async () => {
    const created = await handleMockRequest('/api/auth/agent-tokens', {
      method: 'POST',
      body: JSON.stringify({ name: 'Updatable', permissions: ['read'] }),
    })
    assert.equal(created.status, 200)
    const id = (created.body as { id: string }).id
    const updated = await handleMockRequest('/api/auth/agent-tokens/' + encodeURIComponent(id), {
      method: 'PATCH',
      body: JSON.stringify({ permissions: ['read', 'manage_topics'] }),
    })
    assert.equal(updated.status, 400)
  })
})
