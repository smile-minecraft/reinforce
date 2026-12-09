import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  AGENT_TOKEN_PLACEHOLDER,
  buildHttpConfig,
  buildStdioConfig,
  deriveSettingsAccess,
} from './settingsLogic.ts'

describe('deriveSettingsAccess', () => {
  it('denies everything while status is unknown', () => {
    assert.deepEqual(deriveSettingsAccess(undefined), {
      isOwner: false,
      isInviteMode: false,
      canManageTokens: false,
    })
  })

  it('treats single mode as admin without token management', () => {
    const access = deriveSettingsAccess({
      auth_mode: 'single',
      needs_owner_setup: false,
      authenticated: true,
      role: 'admin',
    })
    assert.deepEqual(access, { isOwner: true, isInviteMode: false, canManageTokens: false })
  })

  it('lets only an authenticated invite-mode admin manage tokens', () => {
    const base = { auth_mode: 'invite' as const, needs_owner_setup: false }
    assert.equal(
      deriveSettingsAccess({ ...base, authenticated: true, role: 'admin' }, ['read_public', 'admin']).canManageTokens,
      true,
    )
    const learner = deriveSettingsAccess({ ...base, authenticated: true, role: 'user' }, ['read_public'])
    assert.equal(learner.canManageTokens, false)
    assert.equal(learner.isOwner, false)
    const anonymous = deriveSettingsAccess({ ...base, authenticated: false, role: null })
    assert.equal(anonymous.isOwner, false)
    assert.equal(anonymous.canManageTokens, false)
  })
})

describe('MCP config samples', () => {
  it('stdio config runs the mcp subcommand', () => {
    const parsed = JSON.parse(buildStdioConfig())
    assert.equal(parsed.mcpServers.reinforce.args[0], 'mcp')
  })

  it('http config adds a bearer header only in invite mode', () => {
    const single = JSON.parse(buildHttpConfig('http://127.0.0.1:3000/', false))
    assert.deepEqual(single.mcpServers.reinforce, { url: 'http://127.0.0.1:3000/mcp' })

    const invite = JSON.parse(buildHttpConfig('https://r.example.org', true))
    assert.equal(
      invite.mcpServers.reinforce.headers.Authorization,
      `Bearer ${AGENT_TOKEN_PLACEHOLDER}`,
    )
    const withToken = JSON.parse(buildHttpConfig('https://r.example.org', true, 'abc'))
    assert.equal(withToken.mcpServers.reinforce.headers.Authorization, 'Bearer abc')
  })
})
