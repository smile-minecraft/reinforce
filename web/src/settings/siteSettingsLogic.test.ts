import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  SITE_NAME_MAX_LENGTH,
  deriveSiteSettingsAccess,
  siteNameRequestValue,
} from './siteSettingsLogic.ts'

const inviteAuthed = { auth_mode: 'invite' as const, authenticated: true }
const inviteAnon = { auth_mode: 'invite' as const, authenticated: false }
const single = { auth_mode: 'single' as const, authenticated: false }

describe('deriveSiteSettingsAccess', () => {
  it('shows the page only with the admin cap in invite mode', () => {
    assert.equal(deriveSiteSettingsAccess(inviteAuthed, ['read_public', 'publish']).isAdmin, false)
    assert.equal(deriveSiteSettingsAccess(inviteAuthed, ['read_public', 'admin']).isAdmin, true)
    assert.equal(deriveSiteSettingsAccess(inviteAnon, ['admin']).isAdmin, false)
    assert.equal(deriveSiteSettingsAccess(undefined, ['admin']).isAdmin, false)
  })
  it('keeps single mode open like the server does', () => {
    assert.equal(deriveSiteSettingsAccess(single, []).isAdmin, true)
    assert.equal(deriveSiteSettingsAccess(single, null).isAdmin, true)
  })
})

describe('siteNameRequestValue', () => {
  it('clears to null for a blank draft', () => {
    assert.equal(siteNameRequestValue(''), null)
    assert.equal(siteNameRequestValue('   '), null)
  })
  it('sends the trimmed name otherwise', () => {
    assert.equal(siteNameRequestValue('  CMU 學習站 '), 'CMU 學習站')
  })
  it('caps the name at 60 characters', () => {
    assert.equal(SITE_NAME_MAX_LENGTH, 60)
  })
})
