import type { GradingOutcome } from '../api/types.ts'

/** A submitted answer as the runner keeps it until the session moves on. */
export interface QuestionReviewFeedback {
  grading: GradingOutcome | null
}

/** Reading page of one question, the page the runner links to. */
export function questionPagePath(questionId: string): string {
  return `/questions/${encodeURIComponent(questionId)}`
}

/**
 * The question page prints the official answer, so the runner offers it only
 * once the answer was submitted and graded. Before that there is no link at
 * all, which is what keeps the answer out of reach while the question is open.
 */
export function canReviewQuestion(
  feedback: QuestionReviewFeedback | null | undefined,
): boolean {
  return Boolean(feedback?.grading)
}
