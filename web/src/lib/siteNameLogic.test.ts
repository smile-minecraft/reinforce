import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { resolveSiteName } from './siteNameLogic.ts'

const DEFAULT = 'Reinforce'

describe('resolveSiteName', () => {
  it('falls back to the default when site_name is null', () => {
    assert.equal(resolveSiteName(null, DEFAULT), DEFAULT)
  })
  it('falls back to the default when site_name is undefined', () => {
    assert.equal(resolveSiteName(undefined, DEFAULT), DEFAULT)
  })
  it('falls back to the default for a blank name', () => {
    assert.equal(resolveSiteName('', DEFAULT), DEFAULT)
    assert.equal(resolveSiteName('   ', DEFAULT), DEFAULT)
  })
  it('uses the configured name when set', () => {
    assert.equal(resolveSiteName('CMU 學習站', DEFAULT), 'CMU 學習站')
  })
})
