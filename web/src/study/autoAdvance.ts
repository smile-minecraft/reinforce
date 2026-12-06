import type { GradingOutcome } from '../api/types.ts'

/** How long a fully correct answer stays on screen before the runner moves on. */
export const AUTO_ADVANCE_DELAY_MS = 1000

/** One question of the unit the learner just submitted, after the submit landed. */
export interface SubmittedItem {
  /** The question has an answer on record, graded or not. */
  answered: boolean
  /** Null while grading is deferred to the end of the session. */
  grading: GradingOutcome | null
}

export interface AdvanceInput {
  items: SubmittedItem[]
  /** The session grades every answer only when the learner finishes. */
  deferredGrading: boolean
  /** Another unit follows the current one. */
  hasNextUnit: boolean
}

export type AdvanceDecision =
  /** Every answer was right: show the verdict briefly, then move on. */
  | { kind: 'advance_after_delay'; delayMs: number }
  /** Nothing to read yet, so move on at once. */
  | { kind: 'advance_now' }
  /** Something was wrong: keep the explanation up and put the next step in reach. */
  | { kind: 'focus_next' }
  /** The last unit was answered: offer finishing instead of moving on. */
  | { kind: 'focus_finish' }
  /** Part of the unit is still unanswered, so the learner keeps working on it. */
  | { kind: 'stay' }

function isRight(grading: GradingOutcome): boolean {
  return grading.voided || grading.is_correct
}

/** Decides what the runner does once the current unit's answers were submitted. */
export function decideAfterSubmit({
  items,
  deferredGrading,
  hasNextUnit,
}: AdvanceInput): AdvanceDecision {
  if (items.length === 0 || items.some((item) => !item.answered)) return { kind: 'stay' }
  if (!hasNextUnit) return { kind: 'focus_finish' }
  if (deferredGrading) return { kind: 'advance_now' }
  const gradings = items.map((item) => item.grading)
  if (gradings.every((g): g is GradingOutcome => g !== null && isRight(g))) {
    return { kind: 'advance_after_delay', delayMs: AUTO_ADVANCE_DELAY_MS }
  }
  return { kind: 'focus_next' }
}
