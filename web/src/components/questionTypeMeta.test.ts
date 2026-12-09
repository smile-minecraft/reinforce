import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { QuestionType } from '../api/types.ts'
import { getQuestionTypeMeta, questionTypeMeta, type QuestionTypeFamily } from './questionTypeMeta.ts'

const expected: Record<QuestionType, { family: QuestionTypeFamily; iconName: string }> = {
  single_choice: { family: 'choice', iconName: 'CircleDot' },
  multiple_choice: { family: 'choice', iconName: 'ListChecks' },
  short_answer: { family: 'text', iconName: 'PenLine' },
  vocab: { family: 'text', iconName: 'Languages' },
  image_qa: { family: 'image', iconName: 'Image' },
  image_occlusion: { family: 'image', iconName: 'SquareDashed' },
  pin_identify: { family: 'pin', iconName: 'MapPin' },
  pin_locate: { family: 'pin', iconName: 'LocateFixed' },
}

describe('question type meta', () => {
  it('covers every question type exactly once', () => {
    assert.deepEqual(Object.keys(questionTypeMeta).sort(), Object.keys(expected).sort())
  })

  it('maps each type to its family and icon', () => {
    for (const [questionType, want] of Object.entries(expected) as [
      QuestionType,
      { family: QuestionTypeFamily; iconName: string },
    ][]) {
      const meta = getQuestionTypeMeta(questionType)
      assert.equal(meta.family, want.family, questionType)
      assert.equal(meta.iconName, want.iconName, questionType)
      assert.ok(meta.Icon != null && (typeof meta.Icon === 'function' || typeof meta.Icon === 'object'), questionType)
      assert.ok(meta.textClass.startsWith('text-qtype-'), questionType)
      assert.ok(meta.bgClass.startsWith('bg-qtype-'), questionType)
    }
  })

  it('gives each family one colour pair', () => {
    const byFamily = new Map<string, string>()
    for (const meta of Object.values(questionTypeMeta)) {
      const pair = `${meta.textClass} ${meta.bgClass}`
      assert.equal(byFamily.get(meta.family) ?? pair, pair, meta.family)
      byFamily.set(meta.family, pair)
    }
    assert.deepEqual([...byFamily.keys()].sort(), ['choice', 'image', 'pin', 'text'])
  })

  it('uses a distinct icon per type within a family', () => {
    const names = Object.values(questionTypeMeta).map((meta) => meta.iconName)
    assert.equal(new Set(names).size, names.length)
  })
})
