import { Pencil } from 'lucide-react'
import { useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useParams } from 'react-router'
import { useGraphNeighbors, useKnowledgeCardsByIds } from '../api/hooks/useKnowledgeCards'
import { useExamSet, useQuestion, useQuestionGroup } from '../api/hooks/useQuestions'
import type { ContentBlock, QuestionCard } from '../api/types'
import { BlockRenderer } from '../blocks/BlockRenderer'
import { AnchorDrawer } from '../components/AnchorDrawer'
import { ErrorNotice } from '../components/Notice'
import { InlineQuestionEditor } from '../editor/InlineQuestionEditor.tsx'
import { OptionLinkedCards } from '../study/OptionLinkedCards'
import { answerPinNos, stemMedia } from '../study/pinLogic'
import { PracticalCanvas } from '../study/PracticalCanvas'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { canLeaveCurrentPage } from '../workspace/unsavedGuard.ts'
import { questionTitle } from '../workspace/workspaceLogic'

export function QuestionPage() {
  const { id } = useParams()
  return <QuestionPageContent key={id ?? ''} id={id} />
}

function QuestionPageContent({ id }: { id: string | undefined }) {
  const { t } = useTranslation()
  const { openTab, setTabTitle } = useWorkspace()
  const { data: question, isLoading, error, refetch } = useQuestion(id)
  const { data: examSet } = useExamSet(question?.exam_set_id ?? undefined)
  const { data: group } = useQuestionGroup(question?.question_group_id ?? undefined)
  const [editing, setEditing] = useState(false)
  const [activeAnchorId, setActiveAnchorId] = useState<string | null>(null)

  const tabTitle = question ? questionTitle(question) : null

  useEffect(() => {
    if (id && tabTitle) setTabTitle(`question:${id}`, tabTitle)
  }, [id, tabTitle, setTabTitle])

  if (isLoading) {
    return (
      <div className="flex flex-1 items-center justify-center text-sm text-ink-muted">
        {t('common.loading')}
      </div>
    )
  }

  if (error || !question) {
    return (
      <div className="p-6">
        <ErrorNotice error={error} onRetry={() => void refetch()} backTo="/" />
      </div>
    )
  }

  const breadcrumb = [question.subject]
  if (examSet?.exam_year) breadcrumb.push(String(examSet.exam_year))
  else if (examSet?.title) breadcrumb.push(examSet.title)
  if (question.question_no !== null) {
    breadcrumb.push(t('workspace.sidebar.questionNumber', { no: question.question_no }))
  }

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="mx-auto max-w-3xl space-y-6 px-5 py-6 sm:px-8">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 space-y-1">
            <h1 className="truncate text-sm font-semibold text-ink">
              {breadcrumb.join(' / ')}
            </h1>
            <p className="text-xs text-ink-muted">
              {t(`study.runner.questionTypes.${question.question_type}`)}
            </p>
          </div>
          {!editing && (
            <button
              type="button"
              onClick={() => setEditing(true)}
              className="rf-btn rf-btn-quiet rf-btn-sm"
            >
              <Pencil className="h-4 w-4" />
              {t('editor.inline.editButton')}
            </button>
          )}
        </div>

        {editing ? (
          <InlineQuestionEditor
            question={question}
            onDone={() => {
              if (canLeaveCurrentPage()) setEditing(false)
            }}
          />
        ) : (
          <>
            <QuestionReader
              question={question}
              group={
                group
                  ? {
                      title: group.title,
                      blocks: group.shared_stem_blocks,
                      onOpen: () =>
                        openTab({
                          id: `questionGroup:${group.id}`,
                          kind: 'questionGroup',
                          path: `/question-groups/${encodeURIComponent(group.id)}`,
                          title: group.title ?? t('questionPages.group.untitled'),
                        }),
                    }
                  : null
              }
              examSetLabel={examSet?.title ?? null}
              onOpenExamSet={
                examSet
                  ? () =>
                      openTab({
                        id: `examSet:${examSet.id}`,
                        kind: 'examSet',
                        path: `/exam-sets/${encodeURIComponent(examSet.id)}`,
                        title: examSet.title,
                      })
                  : null
              }
              onOpenAnchor={setActiveAnchorId}
            />
            <LinkedKnowledgePoints question={question} />
          </>
        )}

        <AnchorDrawer anchorId={activeAnchorId} onClose={() => setActiveAnchorId(null)} />
      </div>
    </div>
  )
}

/** The question as the practice screen lays it out, with the answer already shown. */
function QuestionReader({
  question,
  group,
  examSetLabel,
  onOpenExamSet,
  onOpenAnchor,
}: {
  question: QuestionCard
  group: { title: string | null; blocks: ContentBlock[]; onOpen: () => void } | null
  examSetLabel: string | null
  onOpenExamSet: (() => void) | null
  onOpenAnchor: (anchorId: string) => void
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
        <section className="space-y-2 rounded-xl bg-canvas p-5">
          <div className="flex flex-wrap items-baseline justify-between gap-2">
            <h2 className="text-sm font-semibold text-ink">
              {group.title ?? t('questionPages.question.groupStem')}
            </h2>
            <button type="button" onClick={group.onOpen} className="rf-btn rf-btn-ghost rf-btn-sm">
              {t('questionPages.question.openGroup')}
            </button>
          </div>
          <div className="space-y-3">
            {group.blocks.map((block, index) => (
              <BlockRenderer key={`group-block-${index}`} block={block} />
            ))}
          </div>
        </section>
      )}

      <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        <h2 className="text-base font-semibold text-ink">
          {question.question_no !== null &&
            t('workspace.sidebar.questionNumber', { no: question.question_no })}
        </h2>
        <span className="text-sm text-ink-muted">
          {t(`study.runner.questionTypes.${question.question_type}`)}
        </span>
        {question.grading_mode === 'any_accepted' && (
          <span className="text-sm font-medium text-warn">
            {t('study.runner.grading.anyAccepted')}
          </span>
        )}
        {question.grading_mode === 'voided' && (
          <span className="text-sm text-ink-muted">{t('study.runner.grading.voided')}</span>
        )}
        {examSetLabel && onOpenExamSet && (
          <button type="button" onClick={onOpenExamSet} className="rf-btn rf-btn-ghost rf-btn-sm">
            {examSetLabel}
          </button>
        )}
      </div>

      <div className="space-y-3 text-base leading-relaxed text-ink">
        {stemBlocks.map((block, index) => (
          <BlockRenderer key={`stem-${index}`} block={block} />
        ))}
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
                  className={`rounded-xl border ${isCorrect ? 'border-ok bg-ok-soft' : 'border-border bg-surface'}`}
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
                      <span className="shrink-0 pt-1 text-sm font-medium text-ok">
                        {t('study.runner.grading.correctOption')}
                      </span>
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
                          onOpenAnchor={onOpenAnchor}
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
        className="space-y-3 rounded-xl bg-canvas p-5"
      >
        <h2 className="text-base font-semibold text-ink">
          {t('questionPages.question.answerHeading')}
        </h2>
        <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-sm">
          {answer.length > 0 && (
            <>
              <dt className="text-ink-muted">{t('study.runner.grading.officialAnswer')}</dt>
              <dd className="font-medium text-ink">
                {answer.join(t('common.listSeparator'))}
              </dd>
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
            {explanationBlocks.map((block, index) => (
              <BlockRenderer key={`explanation-${index}`} block={block} />
            ))}
          </div>
        )}

        {question.anchor_ids.length > 0 && (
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

/** Knowledge cards this question points at, from its options, pins and graph edges. */
function LinkedKnowledgePoints({ question }: { question: QuestionCard }) {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const { data: neighbors = [] } = useGraphNeighbors('question', question.id, 1)

  const cardIds = useMemo(() => {
    const ids = new Set<string>()
    for (const option of question.options) {
      for (const cardId of option.linked_card_ids) ids.add(cardId)
    }
    for (const block of [...question.stem_blocks, ...(question.explanation_blocks ?? [])]) {
      if (block.type !== 'interactive_pins') continue
      for (const pin of block.pins) {
        if (pin.linked_card_id) ids.add(pin.linked_card_id)
      }
    }
    for (const node of neighbors) {
      if (node.endpoint.kind === 'card') ids.add(node.endpoint.id)
    }
    return Array.from(ids)
  }, [question, neighbors])

  const queries = useKnowledgeCardsByIds(cardIds)
  const cards = queries.flatMap((query) => (query.data ? [query.data] : []))
  if (cards.length === 0) return null

  return (
    <section>
      <h2 className="mb-2 text-base font-semibold text-ink">
        {t('questionPages.question.knowledgePoints')}
      </h2>
      <ul className="rf-list">
        {cards.map((card) => (
          <li key={card.id}>
            <button
              type="button"
              onClick={() =>
                openTab({
                  id: `card:${card.id}`,
                  kind: 'card',
                  path: `/cards/${encodeURIComponent(card.id)}`,
                  title: card.title,
                })
              }
              className="rf-row"
            >
              <span className="min-w-0 space-y-0.5">
                <span className="block font-medium text-ink">{card.title}</span>
                <span className="line-clamp-1 text-sm text-ink-muted">
                  {[card.subject, ...card.topics].join(t('common.listSeparator'))}
                </span>
              </span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  )
}
