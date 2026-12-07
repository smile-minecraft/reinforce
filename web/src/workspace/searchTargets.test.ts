import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { ContentBlock } from '../api/types.ts'
import { searchHitTarget } from './searchTargets.ts'

const stem = (text: string): ContentBlock[] => [{ type: 'markdown', text }]

describe('searchHitTarget', () => {
  it('opens a searched question on its reading page, named by its stem', () => {
    assert.deepEqual(
      searchHitTarget({
        kind: 'question_card',
        id: '01a21714-c98d-70f7-90ba-1bced11dd072',
        title: stem('冰變成液態水時，系統吸收還是放出熱量？'),
      }),
      {
        tabId: 'question:01a21714-c98d-70f7-90ba-1bced11dd072',
        kind: 'question',
        path: '/questions/01a21714-c98d-70f7-90ba-1bced11dd072',
        title: '冰變成液態水時，系統吸收還是放出熱量？',
        labelKey: 'reading.kindQuestion',
        untitledKey: 'reading.kindQuestion',
      },
    )
  })

  it('opens a searched question group on its reading page', () => {
    const target = searchHitTarget({
      kind: 'question_group',
      id: '01a21714-c98d-7931-a48a-6a1d5cd39901',
      title: '相變與潛熱情境題組',
    })
    assert.equal(target.tabId, 'questionGroup:01a21714-c98d-7931-a48a-6a1d5cd39901')
    assert.equal(target.kind, 'questionGroup')
    assert.equal(target.path, '/question-groups/01a21714-c98d-7931-a48a-6a1d5cd39901')
    assert.equal(target.title, '相變與潛熱情境題組')
    assert.equal(target.labelKey, 'reading.kindGroup')
    assert.equal(target.untitledKey, 'questionPages.group.untitled')
  })

  it('leaves an untitled question group to its placeholder', () => {
    const target = searchHitTarget({ kind: 'question_group', id: 'group-2', title: null })
    assert.equal(target.title, null)
    assert.equal(target.untitledKey, 'questionPages.group.untitled')
  })

  it('opens a searched exam set on its reading page', () => {
    const target = searchHitTarget({
      kind: 'exam_set',
      id: '01a21714-c98d-7931-a48a-6a1d5cd348bd',
      title: '相位變化小測',
    })
    assert.equal(target.tabId, 'examSet:01a21714-c98d-7931-a48a-6a1d5cd348bd')
    assert.equal(target.kind, 'examSet')
    assert.equal(target.path, '/exam-sets/01a21714-c98d-7931-a48a-6a1d5cd348bd')
    assert.equal(target.title, '相位變化小測')
    assert.equal(target.labelKey, 'reading.kindExamSet')
  })

  it('keeps notes and knowledge cards on their own routes', () => {
    const note = searchHitTarget({ kind: 'note', id: 'note-1', title: '熱力學筆記' })
    assert.equal(note.tabId, 'note:note-1')
    assert.equal(note.kind, 'note')
    assert.equal(note.path, '/notes/note-1')
    assert.equal(note.title, '熱力學筆記')
    assert.equal(note.labelKey, 'reading.kindNote')

    const card = searchHitTarget({ kind: 'knowledge_card', id: 'card-1', title: '潛熱' })
    assert.equal(card.tabId, 'card:card-1')
    assert.equal(card.kind, 'card')
    assert.equal(card.path, '/cards/card-1')
    assert.equal(card.labelKey, 'reading.kindCard')
  })

  it('encodes an id that is not url safe', () => {
    const target = searchHitTarget({ kind: 'question_card', id: 'q/1 #2', title: stem('題幹') })
    assert.equal(target.path, '/questions/q%2F1%20%232')
    assert.equal(target.tabId, 'question:q/1 #2')
  })

  it('cuts a long stem to the width of a tab title', () => {
    const target = searchHitTarget({
      kind: 'question_card',
      id: 'q-1',
      title: stem('甲'.repeat(80)),
    })
    assert.equal(target.title, `${'甲'.repeat(72)}…`)
  })

  it('leaves a question without a stem to the question placeholder', () => {
    const target = searchHitTarget({ kind: 'question_card', id: 'q-2', title: [] })
    assert.equal(target.title, null)
    assert.equal(target.untitledKey, 'reading.kindQuestion')
  })
})
