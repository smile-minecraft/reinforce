import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { ContentBlock, Pin, QuestionCard } from '../api/types.ts'
import { answerPinNos, nextPinNo, panLimit, placePin, stemMedia } from './pinLogic.ts'

const pin = (no: number): Pin => ({
  no,
  x: 0.5,
  y: 0.5,
  label_x: 0.6,
  label_y: 0.6,
  term_primary: `term ${no}`,
  term_secondary: null,
  detail: null,
  hint: null,
  linked_card_id: null,
})

const stem = (resource: string, ...nos: number[]): ContentBlock => ({
  type: 'interactive_pins',
  resource_id: resource,
  overlay_resource_id: null,
  pins: nos.map(pin),
})

const question = (patch: Partial<QuestionCard>) =>
  ({
    question_type: 'pin_locate',
    stem_blocks: [stem('r', 1, 2, 3)],
    ...patch,
  }) as QuestionCard

describe('pin targets', () => {
  it('asks only for the pins the question grades', () => {
    assert.deepEqual(answerPinNos(question({ answer: ['3'] })), [3])
  })

  it('uses the server target list while the answer is hidden', () => {
    assert.deepEqual(answerPinNos(question({ pin_targets: [3] })), [3])
  })

  it('asks for every pin when the question names none', () => {
    assert.deepEqual(answerPinNos(question({ answer: [] })), [1, 2, 3])
  })

  it('does not turn literal identify answers into pin numbers', () => {
    assert.deepEqual(
      answerPinNos(question({ question_type: 'pin_identify', answer: ['aorta'] })),
      [],
    )
  })
})

describe('placing pins', () => {
  it('submits the asked number and lets a placed pin be moved', () => {
    const first = placePin([], [3], null, { x: 0.1, y: 0.2 })
    assert.deepEqual(first, [{ no: 3, point: { x: 0.1, y: 0.2 } }])
    assert.deepEqual(placePin(first, [3], null, { x: 0.4, y: 0.4 }), [
      { no: 3, point: { x: 0.4, y: 0.4 } },
    ])
  })

  it('moves the pin the learner picked instead of the last one', () => {
    const placed = [
      { no: 1, point: { x: 0.1, y: 0.1 } },
      { no: 2, point: { x: 0.2, y: 0.2 } },
    ]
    const moved = placePin(placed, [1, 2], 1, { x: 0.9, y: 0.9 })
    assert.deepEqual(moved.find((click) => click.no === 1)?.point, { x: 0.9, y: 0.9 })
    assert.deepEqual(moved.find((click) => click.no === 2)?.point, { x: 0.2, y: 0.2 })
    assert.equal(nextPinNo(placed, [1, 2, 3], null), 3)
  })
})

describe('stem media', () => {
  it('uses the image that holds the asked pin and keeps the other images', () => {
    const blocks = [stem('first', 1), stem('second', 3)]
    const result = stemMedia(question({ stem_blocks: blocks, answer: ['3'] }))
    assert.equal(result.media?.resourceId, 'second')
    assert.deepEqual(result.rest, [blocks[0]])
  })
})

describe('edge cases', () => {
  it('asks for no pin on voided or unanswered identify questions', () => {
    assert.deepEqual(answerPinNos(question({ grading_mode: 'voided', answer: [] })), [])
    assert.deepEqual(answerPinNos(question({ question_type: 'pin_identify', answer: [] })), [])
  })

  it('asks for a repeated pin once', () => {
    assert.deepEqual(answerPinNos(question({ answer: ['1', '1'] })), [1])
  })

  it('keeps narrow pictures centred until they outgrow the stage', () => {
    assert.equal(panLimit(125, 800, 4), 0)
    assert.equal(panLimit(800, 800, 4), 1200)
    assert.equal(panLimit(800, 800, 1.5), 200)
  })
})
