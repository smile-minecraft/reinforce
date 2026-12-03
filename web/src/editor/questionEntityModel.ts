/** Pure transforms behind the in-place question, question group and exam editors. */
import type {
  ContentBlock,
  ExamSet,
  QuestionCard,
  QuestionGroup,
  QuestionOption,
  SourceKind,
} from '../api/types.ts'
import { applyVisibleEntityPatch } from '../workspace/workbenchModel.ts'

type QuestionBlockField = 'stem_blocks' | 'explanation_blocks'

/** Fields a reader may edit without touching the answer's provenance. */
function patchFields<T extends object>(value: T, fields: Partial<T>): T {
  return applyVisibleEntityPatch(
    value as unknown as Record<string, unknown>,
    fields as Record<string, unknown>,
  ) as unknown as T
}

// ---------------------------------------------------------------------------
// 1. Question card
// ---------------------------------------------------------------------------

/** Replaces one block list; every other field stays byte-identical. */
export function setQuestionBlocks(
  question: QuestionCard,
  field: QuestionBlockField,
  blocks: ContentBlock[],
): QuestionCard {
  return field === 'stem_blocks'
    ? patchFields(question, { stem_blocks: blocks })
    : patchFields(question, { explanation_blocks: blocks })
}

export function setQuestionField(
  question: QuestionCard,
  fields: Partial<QuestionCard>,
): QuestionCard {
  return patchFields(question, fields)
}

export function setOptionAt(
  question: QuestionCard,
  index: number,
  fields: Partial<QuestionOption>,
): QuestionCard {
  if (index < 0 || index >= question.options.length) return question
  return {
    ...question,
    options: question.options.map((option, i) =>
      i === index ? { ...option, ...fields } : option,
    ),
  }
}

/**
 * Adds or removes one correct key. Order follows the existing keys so a reader
 * who toggles a key off and back on sends the same answer list as before.
 */
export function toggleAnswerKey(question: QuestionCard, key: string): QuestionCard {
  const answer = question.answer ?? []
  const next = answer.includes(key)
    ? answer.filter((item) => item !== key)
    : [...answer, key].sort()
  return { ...question, answer: next }
}

/** Text answers and pin numbers are one list of values, typed as `a, b`. */
export function parseAnswerList(raw: string): string[] {
  return raw
    .split(',')
    .map((value) => value.trim())
    .filter(Boolean)
}

export function formatAnswerList(answer: string[] | undefined): string {
  return (answer ?? []).join(', ')
}

export function setAnswerList(question: QuestionCard, raw: string): QuestionCard {
  return { ...question, answer: parseAnswerList(raw) }
}

// ---------------------------------------------------------------------------
// 2. Question group
// ---------------------------------------------------------------------------

export function setQuestionGroupField(
  group: QuestionGroup,
  fields: Partial<QuestionGroup>,
): QuestionGroup {
  return { ...group, ...fields }
}

/** An empty title is the absence of a title, not an empty string. */
export function setQuestionGroupTitle(group: QuestionGroup, title: string): QuestionGroup {
  const trimmed = title.trim()
  return { ...group, title: trimmed ? title : null }
}

export function setSharedStemBlocks(
  group: QuestionGroup,
  blocks: ContentBlock[],
): QuestionGroup {
  return { ...group, shared_stem_blocks: blocks }
}

// ---------------------------------------------------------------------------
// 3. Exam set
// ---------------------------------------------------------------------------

export function setExamSetField(examSet: ExamSet, fields: Partial<ExamSet>): ExamSet {
  return { ...examSet, ...fields }
}

/** A cleared number field means "not recorded", never `0`. */
export function parseNumberField(raw: string): number | null {
  const trimmed = raw.trim()
  if (!trimmed) return null
  const value = Number(trimmed)
  return Number.isFinite(value) ? value : null
}

export function formatNumberField(value: number | null): string {
  return value === null ? '' : String(value)
}

/** Only these source kinds are offered; an unknown stored value is kept. */
export const EXAM_SOURCE_KINDS: SourceKind[] = [
  'past_exam',
  'question_bank',
  'original',
  'custom',
]
