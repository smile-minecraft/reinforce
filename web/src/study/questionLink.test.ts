import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { GradingOutcome } from '../api/types.ts'
import { canReviewQuestion, questionPagePath } from './questionLink.ts'

const grading = (patch: Partial<GradingOutcome> = {}): GradingOutcome => ({
  is_correct: true,
  scoreable: true,
  voided: false,
  affects_scheduling: true,
  note: '',
  ...patch,
})

describe('canReviewQuestion', () => {
  it('offers no question page before the answer is submitted', () => {
    assert.equal(canReviewQuestion(null), false)
    assert.equal(canReviewQuestion(undefined), false)
  })

  it('offers no question page while the answer waits for its grading', () => {
    assert.equal(canReviewQuestion({ grading: null }), false)
  })

  it('offers the question page once the answer is graded', () => {
    assert.equal(canReviewQuestion({ grading: grading() }), true)
    assert.equal(canReviewQuestion({ grading: grading({ is_correct: false }) }), true)
  })

  it('offers the question page for an answer that timed out or was voided', () => {
    assert.equal(canReviewQuestion({ grading: grading({ scoreable: false }) }), true)
    assert.equal(
      canReviewQuestion({ grading: grading({ is_correct: false, voided: true, scoreable: false }) }),
      true,
    )
  })
})

describe('questionPagePath', () => {
  it('names the reading page of one question', () => {
    assert.equal(
      questionPagePath('01a21714-c98d-70f7-90ba-1bced11dd072'),
      '/questions/01a21714-c98d-70f7-90ba-1bced11dd072',
    )
  })

  it('encodes an id that is not url safe', () => {
    assert.equal(questionPagePath('q/1 #2'), '/questions/q%2F1%20%232')
  })
})
