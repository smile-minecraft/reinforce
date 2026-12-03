import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { KnowledgeCard, Note } from '../api/types.ts'
import { buildOperationWrite } from './inlineDraftSave.ts'

function draftCard(): KnowledgeCard {
  return {
    id: '01a21714-d100-7000-8000-000000000201',
    subject: 'physics',
    topics: ['thermodynamics'],
    title: '相圖關鍵特徵點',
    blocks: [{ type: 'markdown', text: '三相點與臨界點。\n' }],
    anchor_ids: ['01a21714-c98d-7814-a2c2-b8efc8433c2c'],
    status: 'staging',
    verification: 'unchecked',
    unsure_count: 1,
    metadata: {},
    created_at: '2026-11-26T09:10:00.000000Z',
    updated_at: '2026-11-26T09:10:00.000000Z',
  }
}

function draftNote(): Note {
  return {
    id: '01a21714-d100-7000-8000-000000000204',
    subject: 'physics',
    title: '熱力學相變總複習',
    outline: [
      {
        type: 'section',
        heading: '核心概念',
        intro_markdown: '潛熱與克拉珀龍方程。',
        children: [{ type: 'card_ref', card_id: '01a21714-c98d-716e-9b53-ead7c8ee810f' }],
      },
    ],
    view_settings: {},
    status: 'staging',
    created_at: '2026-11-26T09:30:00.000000Z',
    updated_at: '2026-11-26T09:30:00.000000Z',
  }
}

describe('proposal draft writes', () => {
  it('loads an operation and saves it untouched without any write', () => {
    const original = draftCard()
    const untouched = structuredClone(original)
    assert.equal(buildOperationWrite(original, untouched), null)

    const note = draftNote()
    assert.equal(buildOperationWrite(note, structuredClone(note)), null)
  })

  it('writes the whole operation once an editable field changes', () => {
    const original = draftCard()
    const edited = { ...structuredClone(original), title: '相圖關鍵特徵點（校正）' }
    const write = buildOperationWrite(original, edited)
    assert.ok(write)
    assert.equal(write.data.title, '相圖關鍵特徵點（校正）')
    // The API replaces `data`, so immutable fields must survive the round trip.
    assert.equal(write.data.id, original.id)
    assert.deepEqual(write.data.anchor_ids, original.anchor_ids)
    assert.equal(write.data.created_at, original.created_at)
    assert.equal(write.data.verification, original.verification)
  })

  it('treats a changed outline as an editable change', () => {
    const original = draftNote()
    const edited = structuredClone(original)
    const section = edited.outline[0]
    assert.equal(section.type, 'section')
    if (section.type === 'section') section.heading = '核心概念與方程式'
    const write = buildOperationWrite(original, edited)
    assert.ok(write)
    assert.deepEqual(write.data.outline, edited.outline)
  })
})
