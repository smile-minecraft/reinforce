import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { BatchOperation, Proposal } from '../api/types'
import {
  applyVisibleEntityPatch,
  buildRevisePatch,
  entityKindGroup,
  formatAcceptedAnswersInput,
  formatTopicsInput,
  getVisibleOpCounts,
  getVisibleProposalOperations,
  groupWorkbenchEntries,
  mergeLatestPinCoords,
  parseAcceptedAnswersInput,
  parseTopicsInput,
  proposalWorkbenchEntries,
} from './workbenchModel.ts'

function proposalWith(operations: BatchOperation[]): Proposal {
  return {
    id: 'p1',
    target: { knowledge_card: 'p1' },
    payload: { format: 'batch', operations },
    submitted_by: 'agent',
    status: 'pending',
    review_note: null,
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
    sync_cursor: 1,
  }
}

const cardOp: BatchOperation = {
  op: 'knowledge_card',
  index: 0,
  temp_ref: null,
  id: 'c1',
  data: {
    id: 'c1',
    title: 'Card one',
    subject: 'Math',
    topics: [],
    blocks: [{ type: 'markdown', text: 'Body' }],
    anchor_ids: ['a1'],
  },
} as unknown as BatchOperation

const questionOp: BatchOperation = {
  op: 'question_card',
  index: 0,
  temp_ref: null,
  id: 'q1',
  data: {
    id: 'q1',
    subject: 'Math',
    topics: [],
    question_type: 'single_choice',
    grading_mode: 'exact',
    stem_blocks: [{ type: 'markdown', text: 'Stem' }],
    options: [],
    anchor_ids: ['a2'],
  },
} as unknown as BatchOperation

describe('workbenchModel: visible proposal operations', () => {
  it('hides anchor and edge operations without changing the original payload', () => {
    const proposal = proposalWith([
      { op: 'anchor', data: { id: 'a1' } },
      cardOp,
      { op: 'edge', data: { edge_type: 'related' } },
      questionOp,
    ] as BatchOperation[])

    assert.deepEqual(
      getVisibleProposalOperations(proposal).map(({ index }) => index),
      [1, 3],
    )
    assert.equal(proposal.payload.operations.length, 4)
    assert.equal(proposal.payload.operations[0].op, 'anchor')
    assert.equal(proposal.payload.operations[2].op, 'edge')
  })

  it('excludes anchor and edge from triage summary counts', () => {
    const proposal = proposalWith([
      { op: 'anchor', data: { id: 'a1' } },
      cardOp,
      cardOp,
      { op: 'edge', data: { edge_type: 'related' } },
      questionOp,
    ] as BatchOperation[])

    assert.deepEqual(getVisibleOpCounts(proposal), [
      { op: 'knowledge_card', count: 2 },
      { op: 'question_card', count: 1 },
    ])
  })

  it('groups knowledge and question workbench entries separately', () => {
    const entries = proposalWorkbenchEntries(
      proposalWith([{ op: 'anchor', data: { id: 'a1' } }, cardOp, questionOp] as BatchOperation[]),
    )
    const groups = groupWorkbenchEntries(entries)

    assert.deepEqual(
      groups.cards.map((entry) => entry.operationIndex),
      [1],
    )
    assert.deepEqual(
      groups.questions.map((entry) => entry.operationIndex),
      [2],
    )
    assert.equal(entries[0].hiddenAnchorCount, 1)
    assert.equal(entityKindGroup('note'), 'cards')
    assert.equal(entityKindGroup('question_group'), 'questions')
  })

  it('keeps anchor_ids when applying a visible entity patch', () => {
    const original = { id: 'c1', title: 'Before', anchor_ids: ['a1'], metadata: { x: 1 } }
    const next = applyVisibleEntityPatch(original, { title: 'After' })

    assert.equal(next.title, 'After')
    assert.deepEqual(next.anchor_ids, ['a1'])
    assert.deepEqual(next.metadata, { x: 1 })
    assert.notEqual(next, original)
  })

  it('omits frozen and hidden fields from a revise request', () => {
    const patch = buildRevisePatch({
      id: 'c1',
      title: 'After',
      anchor_ids: ['a1'],
      verification: 'verified',
      updated_at: '2026-01-01T00:00:00Z',
    })

    assert.deepEqual(patch, { title: 'After' })
  })

  it('merges updated server pin coordinates onto draft terms without clobbering edits', () => {
    const draft = {
      id: 'c1',
      title: 'Edited title',
      anchor_ids: ['a1'],
      blocks: [
        {
          type: 'interactive_pins',
          resource_id: 'r1',
          overlay_resource_id: null,
          pins: [
            {
              no: 1,
              term_primary: 'Edited term',
              term_secondary: null,
              detail: 'Edited detail',
              x: 0.1,
              y: 0.1,
              label_x: 0.2,
              label_y: 0.2,
            },
          ],
        },
      ],
    } as unknown as BatchOperation['data']

    const latest = {
      id: 'c1',
      title: 'Original title',
      anchor_ids: ['a1'],
      blocks: [
        {
          type: 'interactive_pins',
          resource_id: 'r1',
          overlay_resource_id: null,
          pins: [
            {
              no: 1,
              term_primary: 'Old term',
              term_secondary: null,
              detail: 'Old detail',
              x: 0.75,
              y: 0.42,
              label_x: 0.85,
              label_y: 0.52,
            },
          ],
        },
      ],
    } as unknown as BatchOperation['data']

    const merged = mergeLatestPinCoords(draft, latest) as unknown as {
      title: string
      anchor_ids: string[]
      blocks: Array<{ pins: Array<Record<string, unknown>> }>
    }

    assert.equal(merged.title, 'Edited title')
    assert.deepEqual(merged.anchor_ids, ['a1'])
    assert.equal(merged.blocks[0].pins[0].term_primary, 'Edited term')
    assert.equal(merged.blocks[0].pins[0].detail, 'Edited detail')
    assert.equal(merged.blocks[0].pins[0].x, 0.75)
    assert.equal(merged.blocks[0].pins[0].y, 0.42)
    assert.equal(merged.blocks[0].pins[0].label_x, 0.85)
    assert.equal(merged.blocks[0].pins[0].label_y, 0.52)
  })

  it('round-trips delimited topics and accepted answers without dropping items', () => {
    assert.deepEqual(parseTopicsInput('anatomy,  cell biology , '), ['anatomy', 'cell biology'])
    assert.equal(formatTopicsInput(['anatomy', 'cell biology']), 'anatomy, cell biology')

    assert.deepEqual(parseAcceptedAnswersInput('A / B+C / '), [['A'], ['B', 'C']])
    assert.equal(formatAcceptedAnswersInput([['A'], ['B', 'C']]), 'A / B+C')
  })
})
