import { useTranslation } from 'react-i18next'
import type { ContentBlock, QuestionCard } from '../../api/types'
import { Pill, PillRow } from '../../components/Pill'
import { QuestionTypePill } from '../../components/QuestionTypePill'
import { OptionLinkedCards } from '../../study/OptionLinkedCards'
import { answerPinNos, stemMedia } from '../../study/pinLogic'
import { PracticalCanvas } from '../../study/PracticalCanvas'
import { ReadingBlocks, type ReadingBlockRenderer } from './ReadingBlocks'

/**
 * The question as the practice screen lays it out, with the answer already
 * shown. Reading pages and proposal drafts share it so a draft looks exactly
 * like the published question.
 */
export function QuestionReading({
  question,
  group,
  examSetLabel,
  onOpenExamSet,
  onOpenAnchor,
  renderBlock,
}: {
  question: QuestionCard
  group: { title: string | null; blocks: ContentBlock[]; onOpen: () => void } | null
  examSetLabel: string | null
  onOpenExamSet: (() => void) | null
  /** Drafts have no live anchors, so the source buttons stay hidden. */
  onOpenAnchor: ((anchorId: string) => void) | null
  renderBlock?: ReadingBlockRenderer
}) {
  const { t } = useTranslation()
  const { media, rest } = stemMedia(question)
  const showCanvas = Boolean(
    media &&
      (question.question_type === 'pin_locate' ||
        question.question_type === 'pin_identify' ||
        question.question_type === 'image_qa'),
  )
  const stemBlocks = showCanvas ? rest : question.stem_blocks
  const answer = question.answer ?? []
  const explanationBlocks = question.explanation_blocks ?? []
  const acceptedKeys = new Set<string>([
    ...answer,
    ...(question.grading_mode === 'any_accepted'
      ? (question.accepted_answers ?? []).flat()
      : []),
  ])

  return (
    <article className="space-y-6">
      {group && (
        <section className="space-y-2 rounded-block bg-canvas p-5">
          <div className="flex flex-wrap items-baseline justify-between gap-2">
            <h2 className="text-sm font-semibold text-ink">
              {group.title ?? t('questionPages.question.groupStem')}
            </h2>
            <button type="button" onClick={group.onOpen} className="rf-btn rf-btn-ghost rf-btn-sm">
              {t('questionPages.question.openGroup')}
            </button>
          </div>
          <div className="space-y-3">
            <ReadingBlocks
              blocks={group.blocks}
              field="shared_stem_blocks"
              renderBlock={renderBlock}
            />
          </div>
        </section>
      )}

      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        {question.question_no !== null && (
          <h2 className="text-base font-semibold text-ink">
            {t('workspace.sidebar.questionNumber', { no: question.question_no })}
          </h2>
        )}
        <PillRow>
          <QuestionTypePill questionType={question.question_type} />
          {question.grading_mode === 'any_accepted' && (
            <Pill tone="warn">{t('study.runner.grading.anyAccepted')}</Pill>
          )}
          {question.grading_mode === 'voided' && (
            <Pill tone="bad">{t('study.runner.grading.voided')}</Pill>
          )}
        </PillRow>
        {examSetLabel && onOpenExamSet && (
          <button type="button" onClick={onOpenExamSet} className="rf-btn rf-btn-ghost rf-btn-sm">
            {examSetLabel}
          </button>
        )}
      </div>

      <div className="space-y-3 text-base leading-relaxed text-ink">
        <ReadingBlocks blocks={stemBlocks} field="stem_blocks" renderBlock={renderBlock} />
      </div>

      {showCanvas && media && (
        <PracticalCanvas
          resourceId={media.resourceId}
          overlayResourceId={media.overlayResourceId}
          pins={media.pins}
          mode="view"
          targetNos={answerPinNos(question)}
          revealPins
        />
      )}

      {question.options.length > 0 &&
        (question.question_type === 'single_choice' ||
          question.question_type === 'multiple_choice') && (
          <div className="space-y-2">
            {question.options.map((option) => {
              const isCorrect = acceptedKeys.has(option.key)
              return (
                <div
                  key={option.key}
                  className={`rounded-block border ${isCorrect ? 'border-ok bg-ok-soft' : 'border-border bg-surface'}`}
                >
                  <div className="flex min-h-13 items-start gap-3 px-4 py-3">
                    <span
                      className={`flex h-7 w-7 shrink-0 items-center justify-center rounded-full border text-sm font-semibold ${
                        isCorrect
                          ? 'border-ok bg-ok text-surface'
                          : 'border-control text-ink-muted'
                      }`}
                    >
                      {option.key}
                    </span>
                    <span className="min-w-0 flex-1 pt-0.5 text-base leading-relaxed text-ink">
                      {option.content}
                    </span>
                    {isCorrect && (
                      <Pill tone="ok" className="mt-0.5">
                        {t('study.runner.grading.correctOption')}
                      </Pill>
                    )}
                  </div>
                  {(option.explanation || option.linked_card_ids.length > 0) && (
                    <div className="px-4 pb-3 pl-14">
                      {option.explanation && (
                        <p className="text-sm leading-relaxed text-ink">{option.explanation}</p>
                      )}
                      {option.linked_card_ids.length > 0 && (
                        <OptionLinkedCards
                          cardIds={option.linked_card_ids}
                          onOpenAnchor={onOpenAnchor ?? undefined}
                        />
                      )}
                    </div>
                  )}
                </div>
              )
            })}
          </div>
        )}

      <section
        aria-label={t('questionPages.question.answerHeading')}
        className="space-y-3 rounded-block bg-canvas p-5"
      >
        <h2 className="text-base font-semibold text-ink">
          {t('questionPages.question.answerHeading')}
        </h2>
        <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-sm">
          {answer.length > 0 && (
            <>
              <dt className="text-ink-muted">{t('study.runner.grading.officialAnswer')}</dt>
              <dd className="font-medium text-ink">{answer.join(t('common.listSeparator'))}</dd>
            </>
          )}
          {question.answer_basis && (
            <>
              <dt className="text-ink-muted">{t('study.runner.grading.answerBasis')}</dt>
              <dd className="text-ink">{question.answer_basis}</dd>
            </>
          )}
        </dl>
        {answer.length === 0 && !question.answer_basis && (
          <p className="text-sm text-ink-muted">{t('questionPages.question.noAnswer')}</p>
        )}

        {explanationBlocks.length > 0 && (
          <div className="space-y-3">
            <h3 className="text-sm font-semibold text-ink">
              {t('study.runner.grading.explanation')}
            </h3>
            <ReadingBlocks
              blocks={explanationBlocks}
              field="explanation_blocks"
              renderBlock={renderBlock}
            />
          </div>
        )}

        {onOpenAnchor && question.anchor_ids.length > 0 && (
          <div className="flex flex-wrap gap-2">
            {question.anchor_ids.map((anchorId, index) => (
              <button
                key={anchorId}
                type="button"
                onClick={() => onOpenAnchor(anchorId)}
                className="rf-btn rf-btn-quiet rf-btn-sm"
              >
                {question.anchor_ids.length > 1
                  ? t('reading.sourceAnchorNo', { no: index + 1 })
                  : t('reading.sourceAnchor')}
              </button>
            ))}
          </div>
        )}
      </section>
    </article>
  )
}
