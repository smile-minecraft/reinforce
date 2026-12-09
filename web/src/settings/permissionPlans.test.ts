import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { CapabilityId } from '../api/types.ts'
import { AGENT_PERMISSIONS } from './permissions.ts'
import {
  customCapabilities,
  detectPlan,
  matchesPlan,
  planCapabilities,
  planPermissions,
  resolvePlanPermissions,
  sameAsMePermissions,
} from './permissionPlans.ts'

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
const CONTRIBUTOR_CAPS: CapabilityId[] = [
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
]
const USER_CAPS: CapabilityId[] = [
  'read_public',
  'read_own',
  'write_own',
  'publish',
  'withdraw',
  'edit_public_own',
  'comment',
  'upload',
  'study',
]

const sorted = (values: readonly string[]) => [...values].sort()

describe('permission plan presets', () => {
  it('readonly is read only', () => {
    assert.deepEqual(planPermissions('readonly'), ['read'])
    assert.deepEqual(resolvePlanPermissions(ADMIN_CAPS, 'readonly'), ['read'])
    assert.deepEqual(sorted(planCapabilities(ADMIN_CAPS, 'readonly')), ['read_own', 'read_public'])
  })

  it('propose is read plus write, upload and publish', () => {
    assert.deepEqual(planPermissions('propose'), ['read', 'write', 'upload', 'publish'])
    assert.deepEqual(resolvePlanPermissions(ADMIN_CAPS, 'propose'), ['read', 'write', 'upload', 'publish'])
    assert.deepEqual(sorted(planCapabilities(ADMIN_CAPS, 'propose')), [
      'edit_public_any',
      'edit_public_own',
      'publish',
      'read_own',
      'read_public',
      'upload',
      'withdraw',
      'write_own',
    ])
  })

  it('same as me asks for every permission before the account cap', () => {
    assert.deepEqual(planPermissions('full'), AGENT_PERMISSIONS)
    assert.deepEqual(resolvePlanPermissions(ADMIN_CAPS, 'full'), AGENT_PERMISSIONS)
  })

  it('never grants a capability the account does not hold', () => {
    // A plain user may grant the base set, but never review or administer.
    assert.deepEqual(resolvePlanPermissions(USER_CAPS, 'propose'), ['read', 'write', 'upload', 'publish'])
    assert.deepEqual(sorted(resolvePlanPermissions(USER_CAPS, 'full')), [
      'comment',
      'publish',
      'read',
      'study',
      'upload',
      'write',
    ])
    assert.deepEqual(sorted(planCapabilities(USER_CAPS, 'full')), sorted(USER_CAPS))
    // A contributor may also grant review, but never admin.
    assert.deepEqual(resolvePlanPermissions(CONTRIBUTOR_CAPS, 'propose'), ['read', 'write', 'upload', 'publish'])
    assert.deepEqual(sorted(resolvePlanPermissions(CONTRIBUTOR_CAPS, 'full')), [
      'comment',
      'publish',
      'read',
      'review',
      'study',
      'upload',
      'write',
    ])
    assert.equal(resolvePlanPermissions(CONTRIBUTOR_CAPS, 'full').includes('admin'), false)
  })

  it('same as me equals the full grantable set for every role', () => {
    assert.deepEqual(sameAsMePermissions(ADMIN_CAPS), AGENT_PERMISSIONS)
    assert.deepEqual(sorted(sameAsMePermissions(CONTRIBUTOR_CAPS)), [
      'comment',
      'publish',
      'read',
      'review',
      'study',
      'upload',
      'write',
    ])
    assert.deepEqual(sorted(sameAsMePermissions(USER_CAPS)), [
      'comment',
      'publish',
      'read',
      'study',
      'upload',
      'write',
    ])
    assert.deepEqual(sameAsMePermissions([]), [])
    assert.deepEqual(sameAsMePermissions(undefined), [])
    // And its effective capabilities are exactly the account capabilities.
    assert.deepEqual(sorted(planCapabilities(ADMIN_CAPS, 'full')), sorted(ADMIN_CAPS))
    assert.deepEqual(sorted(planCapabilities(CONTRIBUTOR_CAPS, 'full')), sorted(CONTRIBUTOR_CAPS))
    assert.deepEqual(sorted(planCapabilities(USER_CAPS, 'full')), sorted(USER_CAPS))
  })

  it('custom resolves to no preset permissions and constrains explicit picks', () => {
    assert.deepEqual(resolvePlanPermissions(ADMIN_CAPS, 'custom'), [])
    assert.deepEqual(sorted(customCapabilities(USER_CAPS, ['read', 'review', 'admin'])), ['read_own', 'read_public'])
    assert.deepEqual(sorted(customCapabilities(CONTRIBUTOR_CAPS, ['read', 'write', 'review'])), [
      'edit_public_any',
      'edit_public_own',
      'read_own',
      'read_public',
      'review',
      'verify',
      'write_own',
    ])
  })

  it('detects which preset a stored permission set matches', () => {
    assert.equal(detectPlan(ADMIN_CAPS, ['read']), 'readonly')
    assert.equal(detectPlan(ADMIN_CAPS, ['read', 'write', 'upload', 'publish']), 'propose')
    assert.equal(detectPlan(ADMIN_CAPS, AGENT_PERMISSIONS), 'full')
    assert.equal(detectPlan(ADMIN_CAPS, ['read', 'comment']), 'custom')
    assert.equal(matchesPlan(ADMIN_CAPS, ['read'], 'custom'), false)
    assert.equal(detectPlan(USER_CAPS, ['read']), 'readonly')
    assert.equal(detectPlan(USER_CAPS, ['read', 'write', 'upload', 'publish']), 'propose')
    assert.equal(detectPlan(USER_CAPS, ['comment', 'publish', 'read', 'study', 'upload', 'write']), 'full')
  })
})
