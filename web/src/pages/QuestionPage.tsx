import { Pencil } from 'lucide-react'
import { useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useParams } from 'react-router'
import { useGraphNeighbors, useKnowledgeCardsByIds } from '../api/hooks/useKnowledgeCards'
import { useExamSet, useQuestion, useQuestionGroup } from '../api/hooks/useQuestions'
import type { QuestionCard } from '../api/types'
import { AnchorDrawer } from '../components/AnchorDrawer'
import { ErrorNotice } from '../components/Notice'
import { CardTagRow, Pill, PillRow } from '../components/Pill'
import { InlineQuestionEditor } from '../editor/InlineQuestionEditor.tsx'
import { useEditingMode } from '../workspace/editQuery.ts'
import { canOf } from '../api/access'
import { AccessPills } from '../library/AccessPills'
import { PublishAction } from '../library/PublishAction'
import { useDirectWriteAdapter } from '../library/directWrite'
import { QuestionReading } from './readers/QuestionReading'
import { ReadingPanels } from '../comments/ReadingPanels.tsx'
import { questionCommentableBlocks } from '../comments/commentableBlocks.ts'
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
  // A link carries only an id, and a subject list stops after
  // QUESTION_LIST_LIMIT rows, so this page reads its own question instead of
  // looking it up in that list.
  const { data: question, isLoading, error, refetch } = useQuestion(id)
  const { data: examSet } = useExamSet(question?.exam_set_id ?? undefined)
  const { data: group } = useQuestionGroup(question?.question_group_id ?? undefined)
  const [editing, setEditing] = useEditingMode()
  const saveAdapter = useDirectWriteAdapter<QuestionCard>('question_card', id ?? '')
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
            <PillRow>
              <Pill tone="info">{t(`study.runner.questionTypes.${question.question_type}`)}</Pill>
              <AccessPills entity={question} />
              {!editing && <PublishAction root={{ kind: 'question_card', data: question }} />}
            </PillRow>
          </div>
          {!editing && canOf(question).edit && (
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
            saveAdapter={saveAdapter}
            onDone={() => {
              if (canLeaveCurrentPage()) setEditing(false)
            }}
          />
        ) : question.visibility === 'public' && canOf(question).comment ? (
          <ReadingPanels
            kind="question_card"
            entity={question}
            blockTexts={questionCommentableBlocks(question).map((block) => block.text)}
            blocks={questionCommentableBlocks(question)}
          >
            <QuestionReading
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
                          ...(group.title
                            ? { entityTitle: group.title }
                            : { titleKey: 'questionPages.group.untitled' }),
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
          </ReadingPanels>
        ) : (
          <>
            <QuestionReading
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
                          ...(group.title
                            ? { entityTitle: group.title }
                            : { titleKey: 'questionPages.group.untitled' }),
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
              <span className="min-w-0 space-y-1.5">
                <span className="block font-medium text-ink">{card.title}</span>
                <CardTagRow subject={card.subject} topics={card.topics} />
              </span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  )
}
