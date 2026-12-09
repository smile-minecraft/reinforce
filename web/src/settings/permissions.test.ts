import type { CapabilityId } from '../api/types.ts'
import {
  AGENT_PERMISSIONS,
  canGrantPermission,
  constrainPermissions,
  effectiveCapabilities,
  grantablePermissions,
  isFullPermissionSet,
  togglePermission,
} from './permissions.ts'
import assert from 'node:assert/strict'
import { describe, test } from 'node:test'

describe('agent permissions (eight server permissions)', () => {
  test('declares the eight server permissions in order', () => {
    assert.deepEqual(AGENT_PERMISSIONS, ['read', 'write', 'upload', 'publish', 'comment', 'study', 'review', 'admin'])
  })
  test('user caps cannot grant review or admin', () => {
    const caps: CapabilityId[] = ['read_public']
    assert.equal(canGrantPermission(caps, 'review'), false)
    assert.equal(canGrantPermission(caps, 'admin'), false)
    assert.equal(canGrantPermission(caps, 'read'), true)
  })
  test('contributor caps grant the contributor set', () => {
    const caps: CapabilityId[] = ['read_public', 'write_own', 'publish', 'comment', 'study', 'upload', 'review', 'verify']
    assert.deepEqual(grantablePermissions(caps), ['read', 'write', 'upload', 'publish', 'comment', 'study', 'review'])
    assert.equal(canGrantPermission(caps, 'admin'), false)
  })
  test('admin caps grant everything', () => {
    const caps: CapabilityId[] = ['read_public', 'write_own', 'upload', 'publish', 'comment', 'study', 'review', 'admin']
    assert.equal(grantablePermissions(caps).length, 8)
  })
  test('full set detection for select-all equals own permissions', () => {
    const caps: CapabilityId[] = ['read_public']
    assert.equal(isFullPermissionSet(caps, ['read']), true)
    assert.equal(isFullPermissionSet(caps, []), false)
    const adminCaps: CapabilityId[] = ['read_public', 'write_own', 'upload', 'publish', 'comment', 'study', 'review', 'admin']
    assert.equal(isFullPermissionSet(adminCaps, AGENT_PERMISSIONS), true)
  })
  test('effective capabilities intersect owner caps with permissions', () => {
    const caps: CapabilityId[] = ['read_public', 'read_own', 'write_own', 'edit_public_own']
    assert.deepEqual(effectiveCapabilities(caps, ['read', 'write', 'review']).sort(), ['edit_public_own', 'read_own', 'read_public', 'write_own'])
    assert.deepEqual(effectiveCapabilities(caps, ['read']).sort(), ['read_own', 'read_public'])
  })
  test('constrain drops ungrantable permissions', () => {
    assert.deepEqual(constrainPermissions(['read_public'], ['read', 'review', 'admin']), ['read'])
  })
  test('toggle keeps the sets the server validate_permissions accepts', () => {
    const caps: CapabilityId[] = ['read_public', 'read_own', 'write_own', 'publish', 'withdraw', 'upload']
    assert.deepEqual(togglePermission(caps, ['read', 'upload'], 'read'), ['read', 'upload'])
    assert.deepEqual(togglePermission(caps, [], 'upload'), ['read', 'upload'])
    assert.deepEqual(togglePermission(caps, ['read'], 'publish'), ['read', 'write', 'publish'])
    assert.deepEqual(togglePermission(caps, ['read', 'write', 'publish'], 'write'), ['read'])
    assert.deepEqual(togglePermission(caps, ['read', 'write', 'publish'], 'publish'), ['read', 'write'])
  })
})
