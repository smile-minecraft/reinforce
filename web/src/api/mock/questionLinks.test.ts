import assert from 'node:assert/strict'
import { afterEach, describe, it } from 'node:test'
import { searchHitTarget } from '../../workspace/searchTargets.ts'
import { handleMockRequest } from './handler.ts'
import { setMockPersonaOverride } from './library.ts'

/** The page size the reading pages ask a subject list for. */
const PAGE_SIZE = 200

function body(res: { body: unknown }): any {
  return res.body as any
}

afterEach(() => setMockPersonaOverride(null))

/** Adds one more single-choice question to a filled-up test subject. */
async function createQuestion(subject: string, no: number): Promise<string> {
  const res = await handleMockRequest('/api/entities', {
    method: 'POST',
    body: JSON.stringify({
      kind: 'question_card',
      data: {
        subject,
        stem_blocks: [{ type: 'markdown', text: `清單外第 ${no} 題` }],
        options: [
          { key: 'A', content: '甲', linked_card_ids: [] },
          { key: 'B', content: '乙', linked_card_ids: [] },
        ],
        answer: ['A'],
      },
    }),
  })
  assert.equal(res.status, 200)
  return body(res).id
}

describe('questions past the subject list page', () => {
  it('stay openable by link while the subject list stops at one page', async () => {
    setMockPersonaOverride('user-a')
    const subject = 'overflow-subject'
    const ids: string[] = []
    for (let no = 1; no <= PAGE_SIZE + 1; no += 1) {
      ids.push(await createQuestion(subject, no))
    }

    const listed = body(
      await handleMockRequest(`/api/questions?subject=${subject}&limit=${PAGE_SIZE}`),
    )
    assert.equal(listed.length, PAGE_SIZE)

    const lastQuestionId = ids[PAGE_SIZE]
    assert.equal(
      listed.some((question: { id: string }) => question.id === lastQuestionId),
      false,
    )

    const linked = await handleMockRequest(`/api/questions/${lastQuestionId}`)
    assert.equal(linked.status, 200)
    assert.equal(body(linked).id, lastQuestionId)

    const target = searchHitTarget({
      kind: 'question_card',
      id: lastQuestionId,
      title: body(linked).stem_blocks,
    })
    assert.equal(target.path, `/questions/${lastQuestionId}`)
    assert.equal(target.title, `清單外第 ${PAGE_SIZE + 1} 題`)
  })
})

describe('mock search', () => {
  it('answers an exam set and its question group so both links can be opened', async () => {
    setMockPersonaOverride('user-a')
    const hits = body(await handleMockRequest(`/api/search?q=${encodeURIComponent('相變')}`))

    const group = hits.find((hit: { kind: string }) => hit.kind === 'question_group')
    assert.ok(group, 'the search should find the seeded question group')
    assert.equal(group.title, '相變與潛熱情境題組（第 1–2 題）')
    const groupTarget = searchHitTarget(group)
    assert.equal(groupTarget.kind, 'questionGroup')
    assert.equal(groupTarget.path, `/question-groups/${group.id}`)
    assert.equal(groupTarget.title, group.title)

    const exam = body(await handleMockRequest(`/api/search?q=${encodeURIComponent('相位變化')}`)).find(
      (hit: { kind: string }) => hit.kind === 'exam_set',
    )
    assert.ok(exam, 'the search should find the seeded exam set')
    assert.equal(exam.title, '相位變化小測')
    const examTarget = searchHitTarget(exam)
    assert.equal(examTarget.kind, 'examSet')
    assert.equal(examTarget.path, `/exam-sets/${exam.id}`)
    assert.equal(examTarget.title, '相位變化小測')
  })
})
