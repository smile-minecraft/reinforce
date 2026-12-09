import {
  buildResetUrl,
  canChangeRole,
  countAdmins,
  deriveManageAccess,
  hasCapability,
  parseResetToken,
  resolveUnauthenticatedRoute,
} from './authLogic.ts'
import assert from 'node:assert/strict'
import { describe, test } from 'node:test'

const inviteAuth = { auth_mode: 'invite' as const, needs_owner_setup: false, authenticated: true, role: 'contributor' as const }

describe('hasCapability', () => {
  test('checks caps membership', () => {
    assert.equal(hasCapability(['read_public', 'review'], 'review'), true)
    assert.equal(hasCapability(['read_public'], 'review'), false)
    assert.equal(hasCapability(null, 'review'), false)
    assert.equal(hasCapability(undefined, 'admin'), false)
  })
})

describe('deriveManageAccess', () => {
  test('contributor caps show review after refresh', () => {
    const access = deriveManageAccess(inviteAuth, ['read_public', 'publish', 'review'])
    assert.equal(access.review, true)
  })
  test('publish without review does not show review', () => {
    const access = deriveManageAccess(inviteAuth, ['read_public', 'publish'])
    assert.equal(access.review, false)
  })
  test('user caps hide review but keep their own AI assistants', () => {
    const access = deriveManageAccess(inviteAuth, ['read_public'])
    assert.equal(access.review, false)
    assert.equal(access.agents, true)
    assert.equal(access.access, false)
    assert.equal(access.subjects, false)
  })
  test('edit_public_any (contributor and up) shows subjects in invite mode', () => {
    const access = deriveManageAccess(inviteAuth, ['read_public', 'publish', 'edit_public_any', 'review'])
    assert.equal(access.subjects, true)
  })
  test('invite mode without edit_public_any hides subjects', () => {
    const access = deriveManageAccess(inviteAuth, ['read_public', 'write_own', 'publish', 'upload', 'study'])
    assert.equal(access.subjects, false)
  })
  test('admin cap shows access', () => {
    const access = deriveManageAccess(inviteAuth, ['read_public', 'publish', 'review', 'admin'])
    assert.equal(access.access, true)
    assert.equal(access.agents, true)
  })
  test('site settings and version need the admin cap', () => {
    const plain = deriveManageAccess(inviteAuth, ['read_public', 'publish'])
    assert.equal(plain.site, false)
    assert.equal(plain.showVersion, false)
    const admin = deriveManageAccess(inviteAuth, ['read_public', 'admin'])
    assert.equal(admin.site, true)
    assert.equal(admin.showVersion, true)
  })
  test('single mode keeps legacy open entries', () => {
    const access = deriveManageAccess({ auth_mode: 'single', needs_owner_setup: false, authenticated: true, role: null }, [])
    assert.equal(access.review, true)
    assert.equal(access.agents, true)
    assert.equal(access.access, false)
    assert.equal(access.subjects, true)
    assert.equal(access.site, true)
    assert.equal(access.showVersion, true)
  })
  test('unauthenticated hides everything', () => {
    const access = deriveManageAccess({ ...inviteAuth, authenticated: false }, ['read_public', 'review'])
    assert.deepEqual(access, {
      review: false,
      agents: false,
      access: false,
      subjects: false,
      site: false,
      showVersion: false,
    })
  })
})

describe('resolveUnauthenticatedRoute', () => {
  test('invite mode redirects unknown pages to login', () => {
    const d = resolveUnauthenticatedRoute({ pathname: '/', authMode: 'invite', authenticated: false, needsSetup: false })
    assert.equal(d.kind, 'redirect-login')
    assert.equal(d.to, '/login')
  })
  test('invite mode keeps login, register and reset pages reachable', () => {
    for (const p of ['/login', '/register', '/reset-password', '/setup']) {
      const d = resolveUnauthenticatedRoute({ pathname: p, authMode: 'invite', authenticated: false, needsSetup: false })
      assert.equal(d.kind, 'allow', p)
    }
  })
  test('needs setup redirects to /setup except setup itself', () => {
    assert.equal(resolveUnauthenticatedRoute({ pathname: '/', authMode: 'invite', authenticated: false, needsSetup: true }).kind, 'redirect-setup')
    assert.equal(resolveUnauthenticatedRoute({ pathname: '/setup', authMode: 'invite', authenticated: false, needsSetup: true }).kind, 'allow')
  })
  test('single mode never redirects', () => {
    assert.equal(resolveUnauthenticatedRoute({ pathname: '/', authMode: 'single', authenticated: false, needsSetup: false }).kind, 'allow')
  })
})

describe('role change guard', () => {
  test('counts admins', () => {
    assert.equal(countAdmins([{ role: 'admin' }, { role: 'user' }, { role: 'admin' }]), 2)
  })
  test('blocks demoting the last admin', () => {
    const r = canChangeRole({ actorUserId: 'a1', target: { user_id: 'a1', role: 'admin' }, nextRole: 'user', users: [{ user_id: 'a1', role: 'admin' }] })
    assert.equal(r.ok, false)
    assert.equal(r.reason, 'lastAdmin')
  })
  test('allows demoting when another admin remains', () => {
    const r = canChangeRole({ actorUserId: 'a1', target: { user_id: 'a1', role: 'admin' }, nextRole: 'contributor', users: [{ user_id: 'a1', role: 'admin' }, { user_id: 'a2', role: 'admin' }] })
    assert.equal(r.ok, true)
  })
  test('allows promoting a user', () => {
    const r = canChangeRole({ actorUserId: 'a1', target: { user_id: 'u1', role: 'user' }, nextRole: 'contributor', users: [{ user_id: 'a1', role: 'admin' }] })
    assert.equal(r.ok, true)
  })
})

describe('reset token helpers', () => {
  test('parses token params', () => {
    assert.equal(parseResetToken('?token=abc'), 'abc')
    assert.equal(parseResetToken('token=abc'), 'abc')
    assert.equal(parseResetToken('?reset_token=xyz'), 'xyz')
    assert.equal(parseResetToken(''), null)
  })
  test('builds reset urls', () => {
    assert.equal(buildResetUrl('https://app.example/', 'a b'), 'https://app.example/reset-password?token=a%20b')
  })
})
