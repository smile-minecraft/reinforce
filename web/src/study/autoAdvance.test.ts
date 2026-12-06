import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { GradingOutcome } from '../api/types.ts'
import { AUTO_ADVANCE_DELAY_MS, decideAfterSubmit, type SubmittedItem } from './autoAdvance.ts'

const grading = (patch: Partial<GradingOutcome>): GradingOutcome => ({
  is_correct: true,
  scoreable: true,
  voided: false,
  affects_scheduling: true,
  note: '',
  ...patch,
})

const right: SubmittedItem = { answered: true, grading: grading({}) }
const wrong: SubmittedItem = { answered: true, grading: grading({ is_correct: false }) }
const voided: SubmittedItem = {
  answered: true,
  grading: grading({ is_correct: false, voided: true, scoreable: false }),
}
const recorded: SubmittedItem = { answered: true, grading: null }
const open: SubmittedItem = { answered: false, grading: null }

describe('decideAfterSubmit', () => {
  it('moves on after a short pause when the answer was right', () => {
    assert.deepEqual(
      decideAfterSubmit({ items: [right], deferredGrading: false, hasNextUnit: true }),
      { kind: 'advance_after_delay', delayMs: AUTO_ADVANCE_DELAY_MS },
    )
    assert.equal(AUTO_ADVANCE_DELAY_MS, 1000)
  })

  it('treats a voided question as nothing to dwell on', () => {
    assert.equal(
      decideAfterSubmit({ items: [voided, right], deferredGrading: false, hasNextUnit: true }).kind,
      'advance_after_delay',
    )
  })

  it('stays and points at the next question when the answer was wrong', () => {
    assert.deepEqual(
      decideAfterSubmit({ items: [wrong], deferredGrading: false, hasNextUnit: true }),
      { kind: 'focus_next' },
    )
  })

  it('stays when only part of a question group was right', () => {
    assert.equal(
      decideAfterSubmit({ items: [right, wrong], deferredGrading: false, hasNextUnit: true }).kind,
      'focus_next',
    )
  })

  it('moves on at once when grading waits for the end of the exam', () => {
    assert.deepEqual(
      decideAfterSubmit({ items: [recorded], deferredGrading: true, hasNextUnit: true }),
      { kind: 'advance_now' },
    )
  })

  it('offers finishing after the last unit instead of moving on', () => {
    for (const items of [[right], [wrong], [recorded]]) {
      for (const deferredGrading of [false, true]) {
        assert.deepEqual(decideAfterSubmit({ items, deferredGrading, hasNextUnit: false }), {
          kind: 'focus_finish',
        })
      }
    }
  })

  it('keeps the learner on a group that still has unanswered questions', () => {
    assert.equal(
      decideAfterSubmit({ items: [right, open], deferredGrading: false, hasNextUnit: true }).kind,
      'stay',
    )
    assert.equal(
      decideAfterSubmit({ items: [recorded, open], deferredGrading: true, hasNextUnit: false })
        .kind,
      'stay',
    )
  })

  it('does not move on when a graded session returns no grading', () => {
    assert.equal(
      decideAfterSubmit({ items: [recorded], deferredGrading: false, hasNextUnit: true }).kind,
      'focus_next',
    )
  })

  it('stays when there was nothing to submit', () => {
    assert.equal(
      decideAfterSubmit({ items: [], deferredGrading: false, hasNextUnit: true }).kind,
      'stay',
    )
  })
})
