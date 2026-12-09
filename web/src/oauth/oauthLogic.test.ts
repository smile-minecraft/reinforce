import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { OAuthAuthorizeContext } from '../api/types.ts'
import {
  buildOAuthAuthorizationRequest,
  consentScopes,
  isOAuthReturnTo,
  parseConsentScopes,
  resolveLoginRedirect,
  safeReturnTo,
  toggleConsentScope,
} from './oauthLogic.ts'

const context: OAuthAuthorizeContext = {
  client: {
    client_id: 'client-1',
    name: 'Desktop agent',
    is_dynamic: true,
    redirect_uri: 'http://localhost:3000/callback',
    redirect_origin: 'http://localhost:3000',
  },
  requested_scopes: ['read', 'write', 'upload'],
  allowed_scopes: ['read', 'write', 'upload', 'publish', 'review', 'admin'], 
  default_scopes: ['read', 'write', 'upload'],
  subject_groups: [{ id: 'group-1', name: 'Medicine' }],
  resource: 'http://127.0.0.1:3000/mcp',
  state: 'state-1',
  code_challenge: 'challenge-1',
}

describe('OAuth consent scopes', () => {
  it('defaults to read, write and upload when they are allowed', () => {
    assert.deepEqual(consentScopes(context), ['read', 'write', 'upload'])
  })

  it('never selects a default scope the client is not allowed to request', () => {
    assert.deepEqual(
      consentScopes({
        allowed_scopes: ['read', 'comment'],
        default_scopes: ['read', 'write', 'upload'],
      }),
      ['read'],
    )
  })

  it('ignores unknown scopes and keeps review out when it is not offered', () => {
    assert.deepEqual(parseConsentScopes(['read', 'write', 'review']), ['read', 'write', 'review'])
    assert.deepEqual(parseConsentScopes(['read', 'bogus']), ['read'])
  })

  it('toggles only scopes on the allowed list', () => {
    const allowed = parseConsentScopes(context.allowed_scopes)
    assert.deepEqual(toggleConsentScope(['read'], 'publish', allowed), ['read', 'write', 'publish'])
    assert.deepEqual(toggleConsentScope(['read', 'write', 'publish'], 'publish', allowed), ['read', 'write'])
    assert.deepEqual(toggleConsentScope(['read'], 'review', ['read', 'comment']), ['read'])
  })

  it('keeps consent sets within the server permission rules', () => {
    const allowed = parseConsentScopes(context.allowed_scopes)
    assert.deepEqual(toggleConsentScope(['read', 'write'], 'read', allowed), ['read', 'write'])
    assert.deepEqual(toggleConsentScope(['read', 'write', 'publish'], 'write', allowed), ['read'])
    assert.deepEqual(toggleConsentScope(['read'], 'publish', ['read', 'publish']), ['read'])
  })
})

describe('OAuth authorization request', () => {
  it('sends the exact contract fields with PKCE S256', () => {
    assert.deepEqual(
      buildOAuthAuthorizationRequest({
        context,
        decision: 'approve',
        permissions: ['publish', 'read'],
        subjectGroupId: 'group-1',
      }),
      {
        decision: 'approve',
        client_id: 'client-1',
        redirect_uri: 'http://localhost:3000/callback',
        state: 'state-1',
        code_challenge: 'challenge-1',
        code_challenge_method: 'S256',
        resource: 'http://127.0.0.1:3000/mcp',
        permissions: ['read', 'publish'],
        subject_group_id: 'group-1',
      },
    )
  })

  it('normalizes an empty subject group to null', () => {
    const request = buildOAuthAuthorizationRequest({
      context,
      decision: 'deny',
      permissions: [],
      subjectGroupId: '',
    })
    assert.equal(request.decision, 'deny')
    assert.equal(request.subject_group_id, null)
    assert.deepEqual(request.permissions, [])
  })
})

describe('login return_to', () => {
  it('keeps safe relative paths, including OAuth consent URLs', () => {
    assert.equal(safeReturnTo('/oauth/consent?client_id=x'), '/oauth/consent?client_id=x')
    assert.equal(safeReturnTo('/study/session/1#answer'), '/study/session/1#answer')
    assert.equal(isOAuthReturnTo('/oauth/consent?client_id=x'), true)
    assert.equal(isOAuthReturnTo('/settings'), false)
  })

  it('rejects absolute, protocol-relative and backslash paths', () => {
    assert.equal(safeReturnTo(null), null)
    assert.equal(safeReturnTo(''), null)
    assert.equal(safeReturnTo('https://example.com'), null)
    assert.equal(safeReturnTo('//example.com'), null)
    assert.equal(safeReturnTo('/\\example.com'), null)
    assert.equal(safeReturnTo('/login\nSet-Cookie: x'), null)
  })

  it('resolves the redirect kind used after login', () => {
    assert.deepEqual(resolveLoginRedirect('/oauth/consent?client_id=x'), {
      kind: 'full_page',
      path: '/oauth/consent?client_id=x',
    })
    assert.deepEqual(resolveLoginRedirect('/study/session/1'), {
      kind: 'route',
      path: '/study/session/1',
    })
    assert.deepEqual(resolveLoginRedirect('//example.com'), { kind: 'route', path: '/' })
  })
})
