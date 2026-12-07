import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { EntityVersion, KnowledgeCard } from '../api/types.ts'
import { isCurrentVersion, sortedVersions, versionDiff } from './versionHistory.ts'

function card(title: string, updatedAt: string): KnowledgeCard {
  return {
    id: 'c1',
    subject: 'physics',
    topics: [],
    title,
    blocks: [{ type: 'markdown', text: 'Solid, liquid and gas coexist.' }],
    anchor_ids: [],
    status: 'published',
    verification: 'unchecked',
    unsure_count: 0,
    metadata: {},
    created_at: '2026-01-01T00:00:00.000Z',
    updated_at: updatedAt,
  }
}

function version(
  no: number,
  title: string,
  actor: string,
  viaToken: boolean,
): EntityVersion {
  return {
    version: no,
    kind: 'knowledge_card',
    id: 'c1',
    data: card(title, `2026-01-0${no}T00:00:00.000Z`),
    actor: { id: actor, display_name: actor },
    via_token: viaToken,
    source: 'direct',
    restored_from: null,
    created_at: `2026-01-0${no}T00:00:00.000Z`,
  }
}

const TRAIL = [
  version(1, 'Triple point', 'Blake', false),
  version(2, 'Triple point of water', 'Avery', true),
]

describe('versionDiff', () => {
  it('compares a version against the one before it', () => {
    const fields = versionDiff(TRAIL, 2)
    const title = fields.find((field) => field.key === 'title')
    assert.equal(title?.status, 'changed')
  })

  it('reads the first version against an empty record', () => {
    const fields = versionDiff(TRAIL, 1)
    const title = fields.find((field) => field.key === 'title')
    assert.equal(title?.status, 'added')
  })
})

describe('version trail helpers', () => {
  it('marks only the newest version as current', () => {
    assert.equal(isCurrentVersion(TRAIL, 2), true)
    assert.equal(isCurrentVersion(TRAIL, 1), false)
  })

  it('keeps who changed what and whether an agent was used', () => {
    assert.equal(TRAIL[1].actor.display_name, 'Avery')
    assert.equal(TRAIL[1].via_token, true)
    assert.deepEqual(
      sortedVersions(TRAIL).map((entry) => entry.version),
      [2, 1],
    )
  })
})
