import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type {
  AnswerSourceKind,
  ContentBlock,
  Pin,
  QuestionCard,
} from '../api/types'
import { applyVisibleEntityPatch } from '../workspace/workbenchModel.ts'
import { BlockWysiwygEditor } from './BlockWysiwygEditor.tsx'
import { PinTermFields, type ContentPinField } from './KnowledgeFieldsEditor.tsx'
import { updateContentBlockText } from './markdownEditorState.ts'

const ANSWER_SOURCES: AnswerSourceKind[] = [
  'official',
  'peer_note',
  'duplicate_question',
  'inferred',
  'original_authored',
  'unanswered',
]

function patchFields<T extends object>(value: T, fields: Partial<T>): T {
  return applyVisibleEntityPatch(
    value as unknown as Record<string, unknown>,
    fields as Record<string, unknown>,
  ) as unknown as T
}

function PinFallback({ block }: { block: Extract<ContentBlock, { type: 'interactive_pins' }> }) {
  const { t } = useTranslation()
  return (
    <div className="rounded-lg border border-border bg-subtle/40 p-3 text-xs text-ink-muted">
      {t('editor.pinsStaged')} · {block.pins.map((pin) => `#${pin.no}`).join(', ')}
    </div>
  )
}

export function QuestionFieldsEditor({
  question,
  onChange,
  readOnly = false,
  renderPins,
}: {
  question: QuestionCard
  onChange: (next: QuestionCard) => void
  readOnly?: boolean
  renderPins?: (
    block: Extract<ContentBlock, { type: 'interactive_pins' }>,
    target: { field: ContentPinField; blockIndex: number },
  ) => ReactNode
}) {
  const { t } = useTranslation()
  const inputClass = 'mt-1 min-h-10 w-full rounded-lg border border-border bg-canvas px-2.5 text-sm text-ink'
  const answer = question.answer ?? []
  const explanationBlocks = question.explanation_blocks ?? []

  function patch(fields: Partial<QuestionCard>) {
    onChange(patchFields(question, fields))
  }

  function updatePin(field: 'stem_blocks' | 'explanation_blocks', blockIndex: number, pinIndex: number, pinPatch: Partial<Pin>) {
    const blocks = (field === 'stem_blocks' ? question.stem_blocks : explanationBlocks).map(
      (block, index) => {
        if (index !== blockIndex || block.type !== 'interactive_pins') return block
        return {
          ...block,
          pins: block.pins.map((pin, i) => (i === pinIndex ? { ...pin, ...pinPatch } : pin)),
        }
      },
    )
    patch(field === 'stem_blocks' ? { stem_blocks: blocks } : { explanation_blocks: blocks })
  }

  function renderBlocks(
    field: 'stem_blocks' | 'explanation_blocks',
    blocks: ContentBlock[],
    labelPrefix: 'fieldStemMarkdown' | 'fieldExplanationMarkdown',
  ) {
    return blocks.map((block, index) => {
      if (block.type === 'markdown') {
        return (
          <BlockWysiwygEditor
            key={`${field}-${index}`}
            value={block.text}
            readOnly={readOnly}
            label={t(`triage.${labelPrefix}`, { index: index + 1 })}
            onChange={(text) =>
              onChange(
                updateContentBlockText(
                  question as unknown as Record<string, unknown>,
                  field,
                  index,
                  text,
                ) as unknown as QuestionCard,
              )
            }
          />
        )
      }
      if (block.type === 'interactive_pins') {
        return (
          <div key={`${field}-pins-${index}`} className="space-y-2 rounded-lg border border-border bg-subtle/40 p-3">
            {renderPins ? (
              renderPins(block, { field, blockIndex: index })
            ) : (
              <PinFallback block={block} />
            )}
            {block.pins.map((pin, pinIndex) => (
              <PinTermFields
                key={`${pin.no}-${pinIndex}`}
                pin={pin}
                pinIndex={pinIndex}
                disabled={readOnly}
                onPinChange={(at, pinPatch) => updatePin(field, index, at, pinPatch)}
              />
            ))}
          </div>
        )
      }
      return (
        <div key={`${field}-other-${index}`} className="rounded-lg border border-border bg-subtle/40 p-3 text-xs text-ink-muted">
          {block.type}
        </div>
      )
    })
  }

  return (
    <div className="space-y-4">
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <label className="block text-xs font-medium text-ink">
          {t('triage.fieldSubject')}
          <input
            type="text"
            value={question.subject}
            disabled={readOnly}
            onChange={(e) => patch({ subject: e.target.value })}
            className={inputClass}
          />
        </label>
        <label className="block text-xs font-medium text-ink">
          {t('triage.fieldTopics')}
          <input
            type="text"
            value={question.topics.join(', ')}
            disabled={readOnly}
            onChange={(e) =>
              patch({
                topics: e.target.value
                  .split(',')
                  .map((topic) => topic.trim())
                  .filter(Boolean),
              })
            }
            className={inputClass}
          />
        </label>
      </div>

      {renderBlocks('stem_blocks', question.stem_blocks, 'fieldStemMarkdown')}

      {question.options.length > 0 && (
        <div className="space-y-3">
          <h4 className="text-sm font-semibold text-ink">{t('triage.optionsHeading')}</h4>
          {question.options.map((option, index) => (
            <div key={`${option.key}-${index}`} className="space-y-2 rounded-lg border border-border bg-subtle/40 p-3">
              <div className="flex items-center gap-3">
                <label className="inline-flex min-h-10 items-center gap-2 text-sm text-ink">
                  <input
                    type="checkbox"
                    checked={answer.includes(option.key)}
                    disabled={readOnly}
                    onChange={(e) =>
                      patch({
                        answer: e.target.checked
                          ? [...answer, option.key]
                          : answer.filter((key) => key !== option.key),
                      })
                    }
                    className="h-4 w-4 accent-accent"
                  />
                  <span className="font-mono font-semibold">{option.key}</span>
                </label>
                <span className="text-xs text-ink-muted">
                  {t('study.runner.grading.correctOption')}
                </span>
              </div>
              <label className="block text-xs font-medium text-ink">
                {t('triage.fieldOptionContent', { key: option.key })}
                <input
                  type="text"
                  value={option.content}
                  disabled={readOnly}
                  onChange={(e) =>
                    patch({
                      options: question.options.map((candidate, i) =>
                        i === index ? { ...candidate, content: e.target.value } : candidate,
                      ),
                    })
                  }
                  className={inputClass}
                />
              </label>
              <label className="block text-xs font-medium text-ink">
                {t('triage.fieldOptionExplanation', { key: option.key })}
                <textarea
                  rows={2}
                  value={option.explanation ?? ''}
                  disabled={readOnly}
                  onChange={(e) =>
                    patch({
                      options: question.options.map((candidate, i) =>
                        i === index
                          ? { ...candidate, explanation: e.target.value || null }
                          : candidate,
                      ),
                    })
                  }
                  className={inputClass}
                />
              </label>
              {option.linked_card_ids.length > 0 && (
                <p className="text-xs text-ink-muted">
                  {t('editor.linkedCardsKept', { count: option.linked_card_ids.length })}
                </p>
              )}
            </div>
          ))}
        </div>
      )}

      <div className="space-y-3 rounded-xl bg-canvas p-4">
        <h4 className="text-sm font-semibold text-ink">{t('triage.answerProvenance')}</h4>
        <label className="block text-xs font-medium text-ink">
          {t('triage.answerSourceKind')}
          <select
            value={question.answer_source_kind}
            disabled={readOnly}
            onChange={(e) => patch({ answer_source_kind: e.target.value as AnswerSourceKind })}
            className={inputClass}
          >
            {ANSWER_SOURCES.map((source) => (
              <option key={source} value={source}>
                {t(`triage.answerSource.${source}`)}
              </option>
            ))}
          </select>
        </label>
        <label className="block text-xs font-medium text-ink">
          {t('triage.acceptedAnswers')}
          <input
            type="text"
            value={(question.accepted_answers ?? []).map((group) => group.join('+')).join(' / ')}
            disabled={readOnly}
            onChange={(e) =>
              patch({
                accepted_answers: e.target.value
                  .split('/')
                  .map((group) =>
                    group
                      .split('+')
                      .map((key) => key.trim())
                      .filter(Boolean),
                  )
                  .filter((group) => group.length > 0),
              })
            }
            className={inputClass}
          />
        </label>
        <label className="block text-xs font-medium text-ink">
          {t('triage.fieldAnswerBasis')}
          <textarea
            rows={3}
            value={question.answer_basis ?? ''}
            disabled={readOnly}
            onChange={(e) => patch({ answer_basis: e.target.value })}
            className={inputClass}
          />
        </label>
      </div>

      {explanationBlocks.length > 0 && (
        <div className="space-y-3">
          <h4 className="text-sm font-semibold text-ink">{t('triage.explanationHeading')}</h4>
          {renderBlocks('explanation_blocks', explanationBlocks, 'fieldExplanationMarkdown')}
        </div>
      )}
    </div>
  )
}
