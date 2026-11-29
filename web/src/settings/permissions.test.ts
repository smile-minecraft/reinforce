import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { canGrant, deriveManageAccess, parseLimit, togglePermission } from './permissions.ts'

describe('agent permissions', () => {
  it('keeps read on and lets publish bring propose with it', () => {
    assert.deepEqual(togglePermission(['read'], 'read'), ['read'])
    assert.deepEqual(togglePermission(['read'], 'publish'), ['read', 'propose', 'publish'])
  })

  it('drops publish when propose is removed', () => {
    assert.deepEqual(togglePermission(['read', 'propose', 'publish'], 'propose'), ['read'])
  })

  it('reserves review and plugin runs for the owner', () => {
    assert.equal(canGrant('review', false), false)
    assert.equal(canGrant('run_plugins', false), false)
    assert.equal(canGrant('publish', false), true)
    assert.equal(canGrant('review', true), true)
  })
})

describe('management navigation', () => {
  const status = {
    auth_mode: 'invite' as const,
    needs_owner_setup: false,
    authenticated: true,
    role: 'member' as const,
  }

  it('hides every management page from a plain member', () => {
    assert.deepEqual(deriveManageAccess(status, { user_id: 'u', role: 'member' }), {
      review: false,
      agents: false,
      plugins: false,
    })
  })

  it('follows per-subject grants, not only the account role', () => {
    const access = deriveManageAccess(status, {
      user_id: 'u',
      role: 'member',
      can_review: true,
      can_manage_tokens: true,
    })
    assert.deepEqual(access, { review: true, agents: true, plugins: false })
  })
})

describe('plugin limits', () => {
  it('treats an empty field as the manifest value and rejects out of range', () => {
    assert.deepEqual(parseLimit('', 1, 5), { ok: true, value: null })
    assert.deepEqual(parseLimit('3', 1, 5), { ok: true, value: 3 })
    assert.deepEqual(parseLimit('6', 1, 5), { ok: false })
    assert.deepEqual(parseLimit('1.5', 1, 5), { ok: false })
  })
})
