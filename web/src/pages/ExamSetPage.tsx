import { Pencil } from 'lucide-react'
import { useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useParams } from 'react-router'
import { useExamSet, useQuestionGroups, useQuestionsBySubject } from '../api/hooks/useQuestions'
import { ErrorNotice, ListSkeleton } from '../components/Notice'
import { InlineExamSetEditor } from '../editor/InlineExamSetEditor.tsx'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { canLeaveCurrentPage } from '../workspace/unsavedGuard.ts'
import { QuestionRow } from './QuestionGroupPage'

export function ExamSetPage() {
  const { id } = useParams()
  return <ExamSetPageContent key={id ?? ''} id={id} />
}

function ExamSetPageContent({ id }: { id: string | undefined }) {
  const { t } = useTranslation()
  const { openTab, setTabTitle } = useWorkspace()
  const { data: examSet, isLoading, error, refetch } = useExamSet(id)
  const groupsQuery = useQuestionGroups(examSet?.id)
  const questionsQuery = useQuestionsBySubject(examSet?.subject, Boolean(examSet))
  const [editing, setEditing] = useState(false)

  const groups = useMemo(() => groupsQuery.data ?? [], [groupsQuery.data])
  const questions = useMemo(
    () => (questionsQuery.data ?? []).filter((question) => question.exam_set_id === id),
    [questionsQuery.data, id],
  )
  const questionCountByGroup = useMemo(() => {
    const counts = new Map<string, number>()
    for (const question of questions) {
      if (!question.question_group_id) continue
      counts.set(question.question_group_id, (counts.get(question.question_group_id) ?? 0) + 1)
    }
    return counts
  }, [questions])

  useEffect(() => {
    if (id && examSet?.title) setTabTitle(`examSet:${id}`, examSet.title)
  }, [id, examSet?.title, setTabTitle])

  if (isLoading) {
    return (
      <div className="flex flex-1 items-center justify-center text-sm text-ink-muted">
        {t('common.loading')}
      </div>
    )
  }

  if (error || !examSet) {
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
            <p className="text-xs font-medium text-ink-muted">{examSet.subject}</p>
            <h1 className="text-2xl font-semibold tracking-tight text-ink">{examSet.title}</h1>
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
          <InlineExamSetEditor
            examSet={examSet}
            onDone={() => {
              if (canLeaveCurrentPage()) setEditing(false)
            }}
          />
        ) : (
          <section aria-label={t('questionPages.examSet.infoHeading')}>
            <h2 className="mb-2 text-base font-semibold text-ink">
              {t('questionPages.examSet.infoHeading')}
            </h2>
            <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 rounded-xl bg-canvas p-5 text-sm">
              <dt className="text-ink-muted">{t('editor.examSourceKind')}</dt>
              <dd className="text-ink">
                {t(`questionPages.examSet.sourceKinds.${examSet.source_kind}`)}
              </dd>
              <dt className="text-ink-muted">{t('editor.examYear')}</dt>
              <dd className="text-ink tabular-nums">{examSet.exam_year ?? '—'}</dd>
              <dt className="text-ink-muted">{t('editor.expectedQuestions')}</dt>
              <dd className="text-ink tabular-nums">{examSet.expected_questions ?? '—'}</dd>
              <dt className="text-ink-muted">{t('questionPages.examSet.questionsHeading')}</dt>
              <dd className="text-ink tabular-nums">
                {t('questionPages.examSet.questionCount', { count: questions.length })}
              </dd>
              <dt className="text-ink-muted">{t('questionPages.examSet.groupsHeading')}</dt>
              <dd className="text-ink tabular-nums">
                {t('questionPages.examSet.groupCount', { count: groups.length })}
              </dd>
              <dt className="text-ink-muted">{t('questionPages.examSet.stateLabel')}</dt>
              <dd className={examSet.is_complete ? 'text-ok' : 'text-warn'}>
                {examSet.is_complete
                  ? t('questionPages.examSet.complete')
                  : t('questionPages.examSet.incomplete')}
              </dd>
            </dl>
          </section>
        )}

        <section>
          <h2 className="mb-2 text-base font-semibold text-ink">
            {t('questionPages.examSet.groupsHeading')}
          </h2>
          {groupsQuery.isLoading ? (
            <ListSkeleton rows={2} label={t('common.loading')} />
          ) : groups.length === 0 ? (
            <p className="rounded-xl bg-canvas px-5 py-6 text-sm text-ink-muted">
              {t('questionPages.examSet.emptyGroups')}
            </p>
          ) : (
            <ul className="rf-list">
              {groups.map((group) => (
                <li key={group.id}>
                  <button
                    type="button"
                    onClick={() =>
                      openTab({
                        id: `questionGroup:${group.id}`,
                        kind: 'questionGroup',
                        path: `/question-groups/${encodeURIComponent(group.id)}`,
                        title: group.title ?? t('questionPages.group.untitled'),
                      })
                    }
                    className="rf-row"
                  >
                    <span className="min-w-0 space-y-0.5">
                      <span className="block font-medium text-ink">
                        {group.title ?? t('questionPages.group.untitled')}
                      </span>
                      <span className="text-sm text-ink-muted tabular-nums">
                        {t('questionPages.group.questionCount', {
                          count: questionCountByGroup.get(group.id) ?? 0,
                        })}
                      </span>
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section>
          <h2 className="mb-2 text-base font-semibold text-ink">
            {t('questionPages.examSet.questionsHeading')}
          </h2>
          {questionsQuery.isLoading ? (
            <ListSkeleton label={t('common.loading')} />
          ) : questions.length === 0 ? (
            <p className="rounded-xl bg-canvas px-5 py-6 text-sm text-ink-muted">
              {t('questionPages.examSet.emptyQuestions')}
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
      </div>
    </div>
  )
}
