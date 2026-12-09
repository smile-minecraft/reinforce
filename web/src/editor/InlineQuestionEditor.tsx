import { useTranslation } from 'react-i18next'
import type { QuestionCard } from '../api/types.ts'
import { useUnsavedGuard } from '../workspace/unsavedGuard.ts'
import { InlineContentEditor } from './InlineContentEditor.tsx'
import { InlineRevisionBar } from './InlineRevision.tsx'
import { useInlineRevision, type InlineSaveAdapter } from './inlineRevisionState.ts'
import {
  formatAnswerList,
  setAnswerList,
  setOptionAt,
  setQuestionBlocks,
  setQuestionField,
  toggleAnswerKey,
} from './questionEntityModel.ts'

const FIELD_CLASS =
  'mt-1 min-h-10 w-full rounded-block border border-border bg-canvas px-2.5 py-2 text-sm text-ink'

/**
 * Edits one question in place. The answer keys stay option-ordered so the same
 * question always sends the same answer list.
 */
export function InlineQuestionEditor({
  question,
  onDone,
  saveAdapter,
}: {
  question: QuestionCard
  onDone: () => void
  /** Writes into a proposal draft instead of the question itself. */
  saveAdapter?: InlineSaveAdapter<QuestionCard>
}) {
  const { t } = useTranslation()
  const revision = useInlineRevision(question, 'question_card', saveAdapter)
  useUnsavedGuard(true, revision.dirty)
  const draft = revision.draft
  const answer = draft.answer ?? []
  const explanationBlocks = draft.explanation_blocks ?? []

  return (
    <div className="space-y-5">
      <div className="text-xs font-medium text-accent">{t('editor.inline.badge')}</div>

      <section className="space-y-2">
        <h2 className="text-sm font-semibold text-ink">{t('questionPages.question.stemHeading')}</h2>
        <InlineContentEditor
          blocks={draft.stem_blocks}
          label={t('questionPages.question.stemBlockLabel')}
          onChange={(blocks) => revision.setDraft(setQuestionBlocks(draft, 'stem_blocks', blocks))}
        />
      </section>

      {draft.options.length > 0 && (
        <section className="space-y-3">
          <h2 className="text-sm font-semibold text-ink">{t('triage.optionsHeading')}</h2>
          {draft.options.map((option, index) => (
            <div key={`${option.key}-${index}`} className="space-y-2 rounded-block border border-border bg-subtle/40 p-3">
              <label className="inline-flex min-h-11 items-center gap-2 text-sm font-medium text-ink">
                <input
                  type="checkbox"
                  checked={answer.includes(option.key)}
                  onChange={() => revision.setDraft(toggleAnswerKey(draft, option.key))}
                  className="h-4 w-4 accent-accent"
                />
                <span className="font-mono">{option.key}</span>
                <span className="text-xs text-ink-muted">
                  {t('study.runner.grading.correctOption')}
                </span>
              </label>
              <label className="block text-xs font-medium text-ink">
                {t('triage.fieldOptionContent', { key: option.key })}
                <textarea
                  rows={2}
                  value={option.content}
                  onChange={(event) =>
                    revision.setDraft(
                      setOptionAt(draft, index, { content: event.target.value }),
                    )
                  }
                  className={FIELD_CLASS}
                />
              </label>
              <label className="block text-xs font-medium text-ink">
                {t('triage.fieldOptionExplanation', { key: option.key })}
                <textarea
                  rows={2}
                  value={option.explanation ?? ''}
                  onChange={(event) =>
                    revision.setDraft(
                      setOptionAt(draft, index, { explanation: event.target.value || null }),
                    )
                  }
                  className={FIELD_CLASS}
                />
              </label>
              {option.linked_card_ids.length > 0 && (
                <p className="text-xs text-ink-muted">
                  {t('editor.linkedCardsKept', { count: option.linked_card_ids.length })}
                </p>
              )}
            </div>
          ))}
        </section>
      )}

      <section className="space-y-3">
        <h2 className="text-sm font-semibold text-ink">{t('triage.answerKeys')}</h2>
        {draft.options.length > 0 ? (
          <p className="text-sm text-ink-muted">
            {answer.length > 0 ? answer.join(t('common.listSeparator')) : t('questionPages.question.noAnswer')}
          </p>
        ) : (
          <label className="block text-xs font-medium text-ink">
            {t('questionPages.question.answerListLabel')}
            <input
              type="text"
              value={formatAnswerList(answer)}
              onChange={(event) =>
                revision.setDraft(setAnswerList(draft, event.target.value))
              }
              className={FIELD_CLASS}
            />
          </label>
        )}
        <label className="block text-xs font-medium text-ink">
          {t('triage.fieldAnswerBasis')}
          <textarea
            rows={3}
            value={draft.answer_basis ?? ''}
            onChange={(event) =>
              revision.setDraft(setQuestionField(draft, { answer_basis: event.target.value }))
            }
            className={FIELD_CLASS}
          />
        </label>
      </section>

      <section className="space-y-2">
        <h2 className="text-sm font-semibold text-ink">{t('triage.explanationHeading')}</h2>
        <InlineContentEditor
          blocks={explanationBlocks}
          label={t('questionPages.question.explanationBlockLabel')}
          onChange={(blocks) => revision.setDraft(setQuestionBlocks(draft, 'explanation_blocks', blocks))}
        />
      </section>

      <InlineRevisionBar
        dirty={revision.dirty}
        canPublish={revision.canPublish}
        publishNow={revision.publishNow}
        setPublishNow={revision.setPublishNow}
        saving={revision.saving}
        onSave={() => void revision.save()}
        onDone={onDone}
        error={revision.error}
        conflict={revision.conflict}
        onReload={revision.reload}
        saved={revision.saved}
        report={revision.report}
      />
    </div>
  )
}
