import type { CapabilityId } from '../api/types.ts'
import {
  AGENT_PERMISSIONS,
  canGrantPermission,
  constrainPermissions,
  effectiveCapabilities,
  grantablePermissions,
  isFullPermissionSet,
} from './permissions.ts'
import assert from 'node:assert/strict'
import { describe, test } from 'node:test'

describe('agent permissions (eight server permissions)', () => {
  test('declares the eight server permissions in order', () => {
    assert.deepEqual(AGENT_PERMISSIONS, ['read', 'write', 'upload', 'export', 'edit_note_view_settings', 'review', 'manage_topics', 'admin'])
  })
  test('user caps cannot grant review or admin', () => {
    const caps: CapabilityId[] = ['read']
    assert.equal(canGrantPermission(caps, 'review'), false)
    assert.equal(canGrantPermission(caps, 'admin'), false)
    assert.equal(canGrantPermission(caps, 'read'), true)
  })
  test('contributor caps grant the contributor set', () => {
    const caps: CapabilityId[] = ['read', 'submit', 'export', 'edit_note_views', 'manage_topics']
    assert.deepEqual(grantablePermissions(caps), ['read', 'write', 'upload', 'export', 'edit_note_view_settings', 'manage_topics'])
    assert.equal(canGrantPermission(caps, 'review'), false)
  })
  test('admin caps grant everything', () => {
    const caps: CapabilityId[] = ['read', 'submit', 'review', 'export', 'manage_topics', 'edit_note_views', 'admin', 'manage_users']
    assert.equal(grantablePermissions(caps).length, 8)
  })
  test('full set detection for select-all equals own permissions', () => {
    const caps: CapabilityId[] = ['read']
    assert.equal(isFullPermissionSet(caps, ['read']), true)
    assert.equal(isFullPermissionSet(caps, []), false)
    const adminCaps: CapabilityId[] = ['read', 'submit', 'review', 'export', 'manage_topics', 'edit_note_views', 'admin']
    assert.equal(isFullPermissionSet(adminCaps, AGENT_PERMISSIONS), true)
  })
  test('effective capabilities intersect owner caps with permissions', () => {
    const caps: CapabilityId[] = ['read', 'submit']
    assert.deepEqual(effectiveCapabilities(caps, ['read', 'write', 'review']).sort(), ['read', 'submit'])
    assert.deepEqual(effectiveCapabilities(caps, ['read']).sort(), ['read'])
  })
  test('constrain drops ungrantable permissions', () => {
    assert.deepEqual(constrainPermissions(['read'], ['read', 'review', 'admin']), ['read'])
  })
})
