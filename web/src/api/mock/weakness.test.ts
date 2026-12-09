import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { handleMockRequest } from './handler.ts'
import { MOCK_KNOWLEDGE_CARDS, MOCK_QUESTIONS, MOCK_SUBJECT_GROUPS, MOCK_WEAKNESS } from './data.ts'
import { resolveGroupSubjects } from '../../workspace/workspaceLogic.ts'
import { weaknessPath } from '../../workspace/analyticsFilter.ts'

const SCIENCE_GROUP_ID = '01a21714-c98d-7000-8000-000000001001'
const PHYSICS_GROUP_ID = '01a21714-c98d-7000-8000-000000001002'
const CHEMISTRY_GROUP_ID = '01a21714-c98d-7000-8000-000000001003'

function body(res: { body: unknown }): any {
  return res.body as any
}

const cardSubjects = new Map(MOCK_KNOWLEDGE_CARDS.map((card) => [card.id, card.subject]))
const questionSubjects = new Map(MOCK_QUESTIONS.map((question) => [question.id, question.subject]))

function assertReportSubjects(report: any, allowed: ReadonlySet<string>) {
  for (const entry of report.knowledge_cards) {
    assert.ok(allowed.has(cardSubjects.get(entry.card_id) ?? ''), entry.card_id)
  }
  for (const entry of report.questions) {
    assert.ok(allowed.has(questionSubjects.get(entry.question_id) ?? ''), entry.question_id)
  }
  for (const entry of report.confusable_pairs) {
    assert.ok(allowed.has(questionSubjects.get(entry.question_id) ?? ''), entry.question_id)
  }
}

describe('mock weakness report subjects', () => {
  it('returns the whole report without a subject filter', async () => {
    const res = await handleMockRequest('/api/study/weakness?limit=20')
    assert.equal(res.status, 200)
    assert.deepEqual(body(res), MOCK_WEAKNESS)
  })

  it('keeps only physics entries for a single subject', async () => {
    const res = await handleMockRequest('/api/study/weakness?limit=20&subject=physics')
    assert.equal(res.status, 200)
    const report = body(res)
    assertReportSubjects(report, new Set(['physics']))
    assert.deepEqual(
      report.knowledge_cards.map((entry: { card_id: string }) => entry.card_id).sort(),
      ['01a21714-c98d-716e-9b53-ead7c8ee810f', '01a21714-c98d-7b1d-92e4-b2d361f54d7f'].sort(),
    )
    assert.deepEqual(
      report.questions.map((entry: { question_id: string }) => entry.question_id),
      ['01a21714-c98d-7dae-9885-d1852753b72a'],
    )
    assert.deepEqual(
      report.confusable_pairs.map((entry: { question_id: string }) => entry.question_id),
      ['01a21714-c98d-70f7-90ba-1bced11dd072'],
    )
    assert.equal(JSON.stringify(report).includes('chemistry'), false)
  })

  it('keeps only chemistry entries for the chemistry subject', async () => {
    const report = body(await handleMockRequest(weaknessPath(20, ['chemistry'])))
    assertReportSubjects(report, new Set(['chemistry']))
    assert.deepEqual(
      report.knowledge_cards.map((entry: { card_id: string }) => entry.card_id),
      ['01a21714-c98d-7c8f-800b-0200f1cba301'],
    )
    assert.deepEqual(
      report.questions.map((entry: { question_id: string }) => entry.question_id),
      ['01a21714-c98d-7c8f-800b-0200f1cba302'],
    )
    assert.equal(report.confusable_pairs.length, 1)
  })

  it('includes every subject a group resolves to', async () => {
    const scienceSubjects = resolveGroupSubjects(MOCK_SUBJECT_GROUPS, SCIENCE_GROUP_ID)
    assert.deepEqual(scienceSubjects, ['chemistry', 'physics'])
    const science = body(await handleMockRequest(weaknessPath(20, scienceSubjects)))
    assertReportSubjects(science, new Set(scienceSubjects))
    assert.deepEqual(science, MOCK_WEAKNESS)

    const physicsGroupSubjects = resolveGroupSubjects(MOCK_SUBJECT_GROUPS, PHYSICS_GROUP_ID)
    assert.deepEqual(physicsGroupSubjects, ['physics'])
    const physics = body(await handleMockRequest(weaknessPath(20, physicsGroupSubjects)))
    assertReportSubjects(physics, new Set(physicsGroupSubjects))

    const chemistryGroupSubjects = resolveGroupSubjects(MOCK_SUBJECT_GROUPS, CHEMISTRY_GROUP_ID)
    assert.deepEqual(chemistryGroupSubjects, ['chemistry'])
    const chemistry = body(await handleMockRequest(weaknessPath(20, chemistryGroupSubjects)))
    assertReportSubjects(chemistry, new Set(chemistryGroupSubjects))
  })

  it('accepts repeated subject parameters in any order', async () => {
    const forward = body(await handleMockRequest('/api/study/weakness?limit=20&subject=physics&subject=chemistry'))
    const reversed = body(await handleMockRequest('/api/study/weakness?limit=20&subject=chemistry&subject=physics'))
    assert.deepEqual(forward, reversed)
    assert.deepEqual(forward, MOCK_WEAKNESS)
  })

  it('returns nothing for an unknown subject', async () => {
    const report = body(await handleMockRequest('/api/study/weakness?subject=biology'))
    assert.deepEqual(report, { knowledge_cards: [], questions: [], confusable_pairs: [] })
  })
})
