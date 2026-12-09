import { Pencil } from 'lucide-react'
import { useEffect, useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { useParams } from 'react-router'
import { useExamSet, useQuestionGroup, useQuestionsBySubject } from '../api/hooks/useQuestions'
import type { QuestionCard, QuestionGroup } from '../api/types'
import { ErrorNotice, ListSkeleton } from '../components/Notice'
import { PillRow } from '../components/Pill'
import { QuestionTypePill } from '../components/QuestionTypePill'
import { InlineQuestionGroupEditor } from '../editor/InlineQuestionGroupEditor.tsx'
import { SharedStemSection } from './readers/QuestionGroupReading'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { canLeaveCurrentPage } from '../workspace/unsavedGuard.ts'
import { questionTitle } from '../workspace/workspaceLogic'
import { useEditingMode } from '../workspace/editQuery.ts'
import { canOf } from '../api/access'
import { AccessPills } from '../library/AccessPills'
import { PublishAction } from '../library/PublishAction'
import { useDirectWriteAdapter } from '../library/directWrite'
import { ReadingPanels } from '../comments/ReadingPanels.tsx'
import { groupCommentableBlocks } from '../comments/commentableBlocks.ts'

export function QuestionGroupPage() {
  const { id } = useParams()
  return <QuestionGroupPageContent key={id ?? ''} id={id} />
}

function QuestionGroupPageContent({ id }: { id: string | undefined }) {
  const { t } = useTranslation()
  const { openTab, setTabTitle } = useWorkspace()
  const { data: group, isLoading, error, refetch } = useQuestionGroup(id)
  const { data: examSet } = useExamSet(group?.exam_set_id ?? undefined)
  const [editing, setEditing] = useEditingMode()
  const saveAdapter = useDirectWriteAdapter<QuestionGroup>('question_group', id ?? '')

  // The question list only filters by subject, so a group's own questions are
  // narrowed from its exam's subject; a group outside an exam reads the first page.
  const subject = group?.exam_set_id ? examSet?.subject : undefined
  const questionsQuery = useQuestionsBySubject(
    subject,
    Boolean(group) && (group?.exam_set_id ? Boolean(examSet) : true),
  )
  const questions = useMemo(
    () => (questionsQuery.data ?? []).filter((question) => question.question_group_id === id),
    [questionsQuery.data, id],
  )

  const tabTitle = group?.title ?? null

  useEffect(() => {
    if (id && tabTitle) setTabTitle(`questionGroup:${id}`, tabTitle)
  }, [id, tabTitle, setTabTitle])

  if (isLoading) {
    return (
      <div className="flex flex-1 items-center justify-center text-sm text-ink-muted">
        {t('common.loading')}
      </div>
    )
  }

  if (error || !group) {
    return (
      <div className="p-6">
        <ErrorNotice error={error} onRetry={() => void refetch()} backTo="/" />
      </div>
    )
  }

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="mx-auto max-w-3xl space-y-8 px-5 py-6 sm:px-8">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 space-y-1">
            {examSet && (
              <button
                type="button"
                onClick={() =>
                  openTab({
                    id: `examSet:${examSet.id}`,
                    kind: 'examSet',
                    path: `/exam-sets/${encodeURIComponent(examSet.id)}`,
                    title: examSet.title,
                  })
                }
                className="inline-flex min-h-11 items-center text-xs font-medium text-accent hover:underline"
              >
                {examSet.title}
              </button>
            )}
            <h1 className="text-2xl font-semibold tracking-tight text-ink">
              {group.title ?? t('questionPages.group.untitled')}
            </h1>
            <p className="text-sm text-ink-muted tabular-nums">
              {t('questionPages.group.questionCount', { count: questions.length })}
            </p>
            {(group.visibility || group.owner) && (
              <PillRow>
                <AccessPills entity={group} />
              </PillRow>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {!editing && <PublishAction root={{ kind: 'question_group', data: group }} />}
            {!editing && canOf(group).edit && (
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
        </div>

        {editing ? (
          <InlineQuestionGroupEditor
            group={group}
            saveAdapter={saveAdapter}
            onDone={() => {
              if (canLeaveCurrentPage()) setEditing(false)
            }}
          />
        ) : group.visibility === 'public' && canOf(group).comment ? (
          <ReadingPanels
            kind="question_group"
            entity={group}
            blockTexts={groupCommentableBlocks(group).map((block) => block.text)}
            blocks={groupCommentableBlocks(group)}
          >
            <SharedStemSection blocks={group.shared_stem_blocks} />

            <section>
              <h2 className="mb-2 text-base font-semibold text-ink">
                {t('questionPages.group.questionsHeading')}
              </h2>
              {questionsQuery.isLoading ? (
                <ListSkeleton label={t('common.loading')} />
              ) : questions.length === 0 ? (
                <p className="rounded-block bg-canvas px-5 py-6 text-sm text-ink-muted">
                  {t('questionPages.group.emptyQuestions')}
                </p>
              ) : (
                <ul className="rf-list">
                  {questions.map((question) => (
                    <li key={question.id}>
                      <QuestionRow question={question} />
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </ReadingPanels>
        ) : (
          <>
            <SharedStemSection blocks={group.shared_stem_blocks} />

            <section>
              <h2 className="mb-2 text-base font-semibold text-ink">
                {t('questionPages.group.questionsHeading')}
              </h2>
              {questionsQuery.isLoading ? (
                <ListSkeleton label={t('common.loading')} />
              ) : questions.length === 0 ? (
                <p className="rounded-block bg-canvas px-5 py-6 text-sm text-ink-muted">
                  {t('questionPages.group.emptyQuestions')}
                </p>
              ) : (
                <ul className="rf-list">
                  {questions.map((question) => (
                    <li key={question.id}>
                      <QuestionRow question={question} />
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </>
        )}
      </div>
    </div>
  )
}

/** One question as a row that opens its reading page. */
export function QuestionRow({ question }: { question: QuestionCard }) {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  return (
    <button
      type="button"
      onClick={() =>
        openTab({
          id: `question:${question.id}`,
          kind: 'question',
          path: `/questions/${encodeURIComponent(question.id)}`,
          title: questionTitle(question),
        })
      }
      className="rf-row"
    >
      <span className="min-w-0 space-y-1.5">
        <span className="block font-medium text-ink">{questionTitle(question)}</span>
        <PillRow>
          {question.question_no !== null && (
            <span className="text-sm text-ink-muted tabular-nums">
              {t('workspace.sidebar.questionNumber', { no: question.question_no })}
            </span>
          )}
          <QuestionTypePill questionType={question.question_type} />
        </PillRow>
      </span>
    </button>
  )
}
