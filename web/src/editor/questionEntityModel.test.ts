import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { ExamSet, QuestionCard, QuestionGroup, ReviseEntityKind } from '../api/types.ts'
import { buildRevisePatch } from '../workspace/workbenchModel.ts'
import { buildInlineReviseRequest, isEntityDirty } from './inlineEntityModel.ts'
import {
  formatAnswerList,
  formatNumberField,
  parseAnswerList,
  parseNumberField,
  setAnswerList,
  setExamSetField,
  setOptionAt,
  setQuestionBlocks,
  setQuestionGroupTitle,
  setSharedStemBlocks,
  toggleAnswerKey,
} from './questionEntityModel.ts'

function question(): QuestionCard {
  return {
    id: '01a21714-c98d-70f7-90ba-1bced11dd072',
    exam_set_id: '01a21714-c98d-7931-a48a-6a1d5cd348bd',
    question_group_id: '01a21714-c98d-7931-a48a-6a1d5cd39901',
    question_no: 1,
    subject: 'physics',
    topics: ['phase changes'],
    stem_blocks: [
      { type: 'markdown', text: '冰變成液態水時，系統吸收還是放出熱量？' },
      {
        type: 'interactive_pins',
        resource_id: 'img',
        overlay_resource_id: null,
        pins: [
          {
            no: 1,
            x: 0.4,
            y: 0.41,
            label_x: 0.54,
            label_y: 0.25,
            term_primary: '三相點',
            term_secondary: 'triple point',
            detail: null,
            hint: null,
            linked_card_id: '01a21714-c98d-716e-9b53-ead7c8ee810f',
          },
        ],
      },
    ],
    explanation_blocks: [{ type: 'markdown', text: '熔化過程吸收熔化潛熱。' }],
    anchor_ids: ['01a21714-c98d-7814-a2c2-b8efc8433c2c'],
    question_type: 'single_choice',
    grading_mode: 'exact',
    options: [
      {
        key: 'A',
        content: '吸收熱量',
        explanation: '固態轉液態屬於吸熱相變。',
        linked_card_ids: ['01a21714-c98d-716e-9b53-ead7c8ee810f'],
      },
      { key: 'B', content: '放出熱量', explanation: null, linked_card_ids: [] },
    ],
    answer: ['A'],
    accepted_answers: [],
    answer_source_kind: 'official',
    answer_basis: '教科書 p.12 熔化潛熱。',
    duplicate_question_id: null,
    status: 'published',
    verification: 'verified',
    unsure_count: 0,
    metadata: { source: 'unit-test' },
    created_at: '2026-01-01T00:00:00.000000Z',
    updated_at: '2026-01-02T03:04:05.000000Z',
  }
}

function group(): QuestionGroup {
  return {
    id: '01a21714-c98d-7931-a48a-6a1d5cd39901',
    exam_set_id: '01a21714-c98d-7931-a48a-6a1d5cd348bd',
    title: '相變與潛熱情境題組',
    shared_stem_blocks: [{ type: 'markdown', text: '將 100 g 零度冰塊置於量熱計中加熱。' }],
  }
}

function examSet(): ExamSet {
  return {
    id: '01a21714-c98d-7931-a48a-6a1d5cd348bd',
    subject: 'physics',
    title: '相位變化小測',
    source_kind: 'original',
    exam_year: 2025,
    source_resource_id: '01a21714-c98c-7bfe-8cf8-a60b8537f56',
    expected_questions: 4,
    metadata: {},
    is_complete: true,
  }
}

/** Every field the reader loaded is sent back untouched, and nothing else is sent. */
function assertBytePreservingRoundTrip(
  entity: QuestionCard | QuestionGroup | ExamSet,
  kind: ReviseEntityKind,
) {
  const request = buildInlineReviseRequest(entity, structuredClone(entity), false, kind)
  assert.deepStrictEqual(request.data, buildRevisePatch(entity))
  const source = entity as unknown as Record<string, unknown>
  for (const [key, value] of Object.entries(request.data)) {
    assert.deepStrictEqual(value, source[key], `${kind}.${key} changed on the way out`)
  }
  for (const hidden of ['id', 'updated_at', 'created_at', 'anchor_ids', 'verification']) {
    assert.equal(Object.hasOwn(request.data, hidden), false, `${kind} sends ${hidden}`)
  }
  assert.equal(request.publish_now, false)
  assert.equal(isEntityDirty(entity, structuredClone(entity)), false)
}

describe('question pages: load -> no edit -> save', () => {
  it('sends a question back byte-identically', () => {
    const original = question()
    assertBytePreservingRoundTrip(original, 'question_card')
    const request = buildInlineReviseRequest(original, original, false, 'question_card')
    assert.equal(request.expected_updated_at, original.updated_at)
  })

  it('sends a question group back byte-identically', () => {
    const original = group()
    assertBytePreservingRoundTrip(original, 'question_group')
    const request = buildInlineReviseRequest(original, original, false, 'question_group')
    assert.equal(request.expected_updated_at, null)
  })

  it('sends an exam set back byte-identically', () => {
    const original = examSet()
    assertBytePreservingRoundTrip(original, 'exam_set')
    const request = buildInlineReviseRequest(original, original, false, 'exam_set')
    assert.equal(request.expected_updated_at, null)
  })

  it('keeps the answer list out of the request when the question has none', () => {
    const original: QuestionCard = { ...question(), answer: [] }
    const request = buildInlineReviseRequest(original, structuredClone(original), false, 'question_card')
    assert.deepStrictEqual(request.data.answer, [])
    assert.equal(Object.hasOwn(request.data, 'accepted_answers'), true)
  })
})

describe('question pages: editing one field', () => {
  it('edits an option without touching its siblings or the answer', () => {
    const original = question()
    const draft = setOptionAt(original, 1, { content: '放出熱量（凝固）' })
    assert.deepStrictEqual(draft.options[0], original.options[0])
    assert.equal(draft.options[1]?.content, '放出熱量（凝固）')
    assert.deepStrictEqual(draft.answer, original.answer)
    assert.equal(isEntityDirty(original, draft), true)
    const request = buildInlineReviseRequest(original, draft, false, 'question_card')
    assert.deepStrictEqual(request.data.stem_blocks, original.stem_blocks)
    assert.deepStrictEqual(request.data.explanation_blocks, original.explanation_blocks)
  })

  it('toggles one correct key and returns to the same answer list', () => {
    const original = question()
    const withB = toggleAnswerKey(original, 'B')
    assert.deepStrictEqual(withB.answer, ['A', 'B'])
    assert.deepStrictEqual(toggleAnswerKey(withB, 'B').answer, ['A'])
    assert.deepStrictEqual(toggleAnswerKey(toggleAnswerKey(withB, 'B'), 'B').answer, ['A', 'B'])
  })

  it('replaces one block list and leaves the other one alone', () => {
    const original = question()
    const stem = [{ type: 'markdown', text: '新的題幹。' }] as QuestionCard['stem_blocks']
    const draft = setQuestionBlocks(original, 'stem_blocks', stem)
    assert.deepStrictEqual(draft.stem_blocks, stem)
    assert.deepStrictEqual(draft.explanation_blocks, original.explanation_blocks)
    const explanation = setQuestionBlocks(draft, 'explanation_blocks', [])
    assert.deepStrictEqual(explanation.explanation_blocks, [])
    assert.deepStrictEqual(explanation.stem_blocks, stem)
  })

  it('parses a typed answer list back to the stored shape', () => {
    const original = question()
    const draft = setAnswerList(original, 'A, B ,')
    assert.deepStrictEqual(draft.answer, ['A', 'B'])
    assert.equal(formatAnswerList(draft.answer), 'A, B')
    assert.deepStrictEqual(parseAnswerList(''), [])
  })

  it('clears a group title instead of storing an empty one', () => {
    const original = group()
    assert.equal(setQuestionGroupTitle(original, '   ').title, null)
    assert.equal(setQuestionGroupTitle(original, '新題組').title, '新題組')
    const draft = setSharedStemBlocks(original, [])
    assert.deepStrictEqual(draft.shared_stem_blocks, [])
    assert.equal(draft.title, original.title)
  })

  it('edits one exam field and keeps the rest', () => {
    const original = examSet()
    const draft = setExamSetField(original, { exam_year: 2024 })
    assert.equal(draft.exam_year, 2024)
    assert.equal(draft.title, original.title)
    assert.equal(draft.expected_questions, original.expected_questions)
    assert.deepStrictEqual(draft.metadata, original.metadata)
    const request = buildInlineReviseRequest(original, draft, false, 'exam_set')
    assert.equal(request.data.exam_year, 2024)
    assert.equal(request.data.is_complete, true)
  })

  it('treats a cleared number field as missing, not zero', () => {
    assert.equal(parseNumberField(''), null)
    assert.equal(parseNumberField('  '), null)
    assert.equal(parseNumberField('abc'), null)
    assert.equal(parseNumberField('2025'), 2025)
    assert.equal(formatNumberField(null), '')
    assert.equal(formatNumberField(0), '0')
  })
})
