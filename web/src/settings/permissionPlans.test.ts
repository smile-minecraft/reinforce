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
  'read',
  'submit',
  'review',
  'export',
  'manage_topics',
  'edit_note_views',
  'admin',
  'manage_users',
]
const CONTRIBUTOR_CAPS: CapabilityId[] = ['read', 'submit', 'export', 'manage_topics', 'edit_note_views']
const USER_CAPS: CapabilityId[] = ['read']

const sorted = (values: readonly string[]) => [...values].sort()

describe('permission plan presets', () => {
  it('readonly is read only', () => {
    assert.deepEqual(planPermissions('readonly'), ['read'])
    assert.deepEqual(resolvePlanPermissions(ADMIN_CAPS, 'readonly'), ['read'])
    assert.deepEqual(planCapabilities(ADMIN_CAPS, 'readonly'), ['read'])
  })

  it('propose is read plus submit proposals and upload', () => {
    assert.deepEqual(planPermissions('propose'), ['read', 'write', 'upload'])
    assert.deepEqual(resolvePlanPermissions(ADMIN_CAPS, 'propose'), ['read', 'write', 'upload'])
    assert.deepEqual(sorted(planCapabilities(ADMIN_CAPS, 'propose')), ['read', 'submit'])
  })

  it('same as me asks for every permission before the account cap', () => {
    assert.deepEqual(planPermissions('full'), AGENT_PERMISSIONS)
    assert.deepEqual(resolvePlanPermissions(ADMIN_CAPS, 'full'), AGENT_PERMISSIONS)
  })

  it('never grants a capability the account does not hold', () => {
    // A plain user holds only read, so every preset collapses to read.
    assert.deepEqual(resolvePlanPermissions(USER_CAPS, 'propose'), ['read'])
    assert.deepEqual(resolvePlanPermissions(USER_CAPS, 'full'), ['read'])
    assert.deepEqual(planCapabilities(USER_CAPS, 'full'), ['read'])
    // A contributor can submit and upload, but never review or administer.
    assert.deepEqual(resolvePlanPermissions(CONTRIBUTOR_CAPS, 'propose'), ['read', 'write', 'upload'])
    assert.deepEqual(sorted(resolvePlanPermissions(CONTRIBUTOR_CAPS, 'full')), [
      'edit_note_view_settings',
      'export',
      'manage_topics',
      'read',
      'upload',
      'write',
    ])
    assert.equal(resolvePlanPermissions(CONTRIBUTOR_CAPS, 'full').includes('review'), false)
    assert.equal(resolvePlanPermissions(CONTRIBUTOR_CAPS, 'full').includes('admin'), false)
  })

  it('same as me equals the full grantable set for every role', () => {
    assert.deepEqual(sameAsMePermissions(ADMIN_CAPS), AGENT_PERMISSIONS)
    assert.deepEqual(sorted(sameAsMePermissions(CONTRIBUTOR_CAPS)), [
      'edit_note_view_settings',
      'export',
      'manage_topics',
      'read',
      'upload',
      'write',
    ])
    assert.deepEqual(sameAsMePermissions(USER_CAPS), ['read'])
    assert.deepEqual(sameAsMePermissions([]), [])
    assert.deepEqual(sameAsMePermissions(undefined), [])
    // And its effective capabilities are exactly the account capabilities.
    assert.deepEqual(sorted(planCapabilities(ADMIN_CAPS, 'full')), sorted(ADMIN_CAPS.filter((cap) => cap !== 'manage_users')))
    assert.deepEqual(sorted(planCapabilities(CONTRIBUTOR_CAPS, 'full')), sorted(CONTRIBUTOR_CAPS))
  })

  it('custom resolves to no preset permissions and constrains explicit picks', () => {
    assert.deepEqual(resolvePlanPermissions(ADMIN_CAPS, 'custom'), [])
    assert.deepEqual(sorted(customCapabilities(USER_CAPS, ['read', 'review', 'admin'])), ['read'])
    assert.deepEqual(sorted(customCapabilities(CONTRIBUTOR_CAPS, ['read', 'write', 'review'])), ['read', 'submit'])
  })

  it('detects which preset a stored permission set matches', () => {
    assert.equal(detectPlan(ADMIN_CAPS, ['read']), 'readonly')
    assert.equal(detectPlan(ADMIN_CAPS, ['read', 'write', 'upload']), 'propose')
    assert.equal(detectPlan(ADMIN_CAPS, AGENT_PERMISSIONS), 'full')
    assert.equal(detectPlan(ADMIN_CAPS, ['read', 'export']), 'custom')
    assert.equal(matchesPlan(ADMIN_CAPS, ['read'], 'custom'), false)
    // For a plain user every preset is just read, so readonly wins the tie.
    assert.equal(detectPlan(USER_CAPS, ['read']), 'readonly')
  })
})
