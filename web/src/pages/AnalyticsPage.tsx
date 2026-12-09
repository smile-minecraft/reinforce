import { Play } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useSearchParams } from 'react-router'
import { asApiErrorTranslator, isNotFoundApiError, localizedErrorMessage } from '../api/errors'
import { useKnowledgeCards } from '../api/hooks/useKnowledgeCards'
import { useQuestionTitles } from '../api/hooks/useQuestions'
import { useCreateSession, useWeaknessReport } from '../api/hooks/useStudySession'
import { useSubjectGroups } from '../api/hooks/useSubjectGroups'
import type { CreateSessionRequest } from '../api/types'
import { EmptyState, ListSkeleton, Notice } from '../components/Notice'
import { PageHeader } from '../components/PageHeader'
import { Pill, PillRow, PillToggle } from '../components/Pill'
import { saveSessionConfig } from '../study/sessionConfig'
import {
  applyAnalyticsFilter,
  parseAnalyticsFilter,
  type AnalyticsFilter,
} from '../workspace/analyticsFilter'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { resolveGroupSubjects } from '../workspace/workspaceLogic'

export function AnalyticsPage() {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const [searchParams, setSearchParams] = useSearchParams()
  const filter = parseAnalyticsFilter(searchParams)
  const { data: subjectGroups = [], isLoading: loadingGroups } = useSubjectGroups()
  const { data: cards = [], isLoading: loadingCards } = useKnowledgeCards()
  const catalogSubjects = useMemo(() => {
    const seen = new Set<string>()
    for (const c of cards) seen.add(c.subject)
    for (const g of subjectGroups) {
      for (const s of g.subjects) seen.add(s)
    }
    return Array.from(seen).sort((a, b) => a.localeCompare(b))
  }, [cards, subjectGroups])
  const groupSubjects = useMemo(
    () => (filter.kind === 'group' ? resolveGroupSubjects(subjectGroups, filter.groupId) : null),
    [filter, subjectGroups],
  )
  const selectedGroup =
    filter.kind === 'group'
      ? (subjectGroups.find((group) => group.id === filter.groupId) ?? null)
      : null
  const querySubjects =
    filter.kind === 'all'
      ? undefined
      : filter.kind === 'group'
        ? (groupSubjects ?? [])
        : [filter.subject]
  const { data: report, isLoading, error, refetch } = useWeaknessReport(20, querySubjects)
  const createSession = useCreateSession()
  const [launchError, setLaunchError] = useState<string | null>(null)

  function sameFilter(a: AnalyticsFilter, b: AnalyticsFilter): boolean {
    if (a.kind !== b.kind) return false
    if (a.kind === 'group' && b.kind === 'group') return a.groupId === b.groupId
    if (a.kind === 'subject' && b.kind === 'subject') return a.subject === b.subject
    return true
  }

  function isActive(option: AnalyticsFilter): boolean {
    if (sameFilter(filter, option)) return true
    if (option.kind === 'all' && filter.kind === 'group' && selectedGroup === null) return true
    if (
      option.kind === 'all' &&
      filter.kind === 'subject' &&
      !catalogSubjects.includes(filter.subject)
    )
      return true
    return false
  }

  function select(next: AnalyticsFilter) {
    setLaunchError(null)
    setSearchParams(applyAnalyticsFilter(searchParams, next), { replace: true })
  }

  const filterBar = (
    <div className="min-w-0 space-y-2">
      <p className="text-sm font-semibold text-ink">{t('workspace.analytics.filterLabel')}</p>
      <PillRow
        className="max-w-full flex-nowrap overflow-x-auto pb-1 sm:flex-wrap sm:overflow-visible sm:pb-0"
        label={t('workspace.analytics.filterLabel')}
      >
        <PillToggle
          pressed={isActive({ kind: 'all' })}
          onClick={() => select({ kind: 'all' })}
          className="shrink-0"
        >
          {t('common.allSubjects')}
        </PillToggle>
        {subjectGroups.map((group) => (
          <PillToggle
            key={group.id}
            pressed={sameFilter(filter, { kind: 'group', groupId: group.id })}
            onClick={() => select({ kind: 'group', groupId: group.id })}
            className="shrink-0"
            title={group.name}
          >
            {group.name}
          </PillToggle>
        ))}
        {catalogSubjects.map((subject) => (
          <PillToggle
            key={subject}
            pressed={sameFilter(filter, { kind: 'subject', subject })}
            onClick={() => select({ kind: 'subject', subject })}
            className="shrink-0"
            title={subject}
          >
            {subject}
          </PillToggle>
        ))}
      </PillRow>
      {filter.kind === 'group' &&
        !loadingGroups &&
        groupSubjects !== null &&
        groupSubjects.length === 0 && (
        <p className="text-sm text-ink-muted">{t('workspace.groups.groupHasNoSubjects')}</p>
      )}
    </div>
  )

  async function launchWeaknessDrill() {
    setLaunchError(null)
    try {
      const request: CreateSessionRequest =
        filter.kind === 'group'
          ? { mode: 'weakness_drill', subject_group_id: filter.groupId }
          : filter.kind === 'subject'
            ? { mode: 'weakness_drill', subject: filter.subject }
            : { mode: 'weakness_drill' }
      const res = await createSession.mutateAsync(request)
      if (res.question_count === 0) {
        setLaunchError(t('study.options.emptySessionError'))
        return
      }
      const cfg = { mode: 'weakness_drill' as const, secondsPerQuestion: null, totalTimeSecs: null }
      saveSessionConfig(res.session_id, cfg)
      openTab({
        id: `session:${res.session_id}`,
        kind: 'session',
        path: `/study/session/${encodeURIComponent(res.session_id)}`,
        titleKey: 'workspace.tabs.reviewWithTitle',
        navOptions: { titleKey: 'study.modes.weakness_drill.name' },
        navState: cfg,
      })
    } catch (err) {
      setLaunchError(localizedErrorMessage(err, asApiErrorTranslator(t)))
    }
  }

  const questionIds = report
    ? [
        ...new Set([
          ...report.questions.map((entry) => entry.question_id),
          ...report.confusable_pairs.map((pair) => pair.question_id),
        ]),
      ]
    : []
  const questionTitles = useQuestionTitles(questionIds)
  const questionLabel = (id: string) => {
    const title = questionTitles.get(id)
    if (!title || title.state === 'loading') return t('common.loading')
    if (title.state === 'missing') return t('reading.missingTitle')
    return title.text || t(`study.runner.questionTypes.${title.type}`)
  }
  const missingCard = loadingCards ? t('common.loading') : t('reading.missingTitle')

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="rf-page min-w-0 space-y-10">
        <PageHeader
          title={t('workspace.analytics.title')}
          description={t('workspace.analytics.subtitle')}
          actions={
            <button
              type="button"
              onClick={() => void launchWeaknessDrill()}
              disabled={createSession.isPending}
              className="rf-btn rf-btn-primary"
            >
              <Play className="h-4 w-4 fill-current" />
              {t('workspace.analytics.startWeaknessTab')}
            </button>
          }
        />

        {filterBar}

        {launchError && <Notice tone="warn">{launchError}</Notice>}

        {isLoading ? (
          <ListSkeleton label={t('common.loading')} />
        ) : error ? (
          <Notice
            tone="bad"
            action={
              !isNotFoundApiError(error) ? (
                <button type="button" onClick={() => void refetch()} className="rf-btn rf-btn-quiet">
                  {t('common.retry')}
                </button>
              ) : undefined
            }
          >
            {localizedErrorMessage(error, asApiErrorTranslator(t))}
          </Notice>
        ) : !report ||
          (report.knowledge_cards.length === 0 &&
            report.questions.length === 0 &&
            report.confusable_pairs.length === 0) ? (
          <EmptyState
            action={
              <Link to="/study" className="rf-btn rf-btn-quiet">
                {t('workspace.analytics.goStudy')}
              </Link>
            }
          >
            {t('study.weaknessPreview.empty')}
          </EmptyState>
        ) : (
          <>
            {report.knowledge_cards.length > 0 && (
              <WeakTable
                title={t('workspace.analytics.weakCards')}
                nameLabel={t('workspace.analytics.columns.card')}
                rows={report.knowledge_cards.map((entry) => {
                  const title =
                    cards.find((c) => c.id === entry.card_id)?.title ?? missingCard
                  return {
                    id: entry.card_id,
                    title,
                    onOpen: () =>
                      openTab({
                        id: `card:${entry.card_id}`,
                        kind: 'card',
                        path: `/cards/${encodeURIComponent(entry.card_id)}`,
                        title,
                      }),
                    attempts: entry.attempts,
                    errorRate: entry.error_rate,
                    hesitantRate: entry.hesitant_rate,
                    durationMs: entry.average_duration_ms,
                  }
                })}
              />
            )}

            {report.questions.length > 0 && (
              <WeakTable
                title={t('workspace.analytics.weakQuestions')}
                nameLabel={t('workspace.analytics.columns.question')}
                rows={report.questions.map((entry) => ({
                  id: entry.question_id,
                  title: questionLabel(entry.question_id),
                  attempts: entry.attempts,
                  errorRate: entry.error_rate,
                  durationMs: entry.average_duration_ms,
                }))}
              />
            )}

            {report.confusable_pairs.length > 0 && (
              <section>
                <h2 className="mb-2 text-base font-semibold text-ink">
                  {t('workspace.analytics.confusablePairs')}
                </h2>
                <ul className="rf-list">
                  {report.confusable_pairs.map((pair, idx) => (
                    <li key={`${pair.question_id}-${idx}`} className="py-3">
                      <p className="line-clamp-2 text-ink">{questionLabel(pair.question_id)}</p>
                      <PillRow
                        className="mt-1.5"
                        label={t('workspace.analytics.wrongVsCorrect', {
                          wrong: pair.wrong_option,
                          correct: pair.correct_option,
                          count: pair.count,
                        })}
                      >
                        <Pill tone="bad">
                          {t('workspace.analytics.pickedOption', { key: pair.wrong_option })}
                        </Pill>
                        <Pill tone="ok">
                          {t('workspace.analytics.correctOptionKey', { key: pair.correct_option })}
                        </Pill>
                        <span className="text-sm text-ink-muted tabular-nums">
                          {t('workspace.analytics.pairCount', { count: pair.count })}
                        </span>
                      </PillRow>
                    </li>
                  ))}
                </ul>
              </section>
            )}
          </>
        )}
      </div>
    </div>
  )
}

interface WeakRow {
  id: string
  title: string
  onOpen?: () => void
  attempts: number
  errorRate: number
  hesitantRate?: number
  durationMs: number
}

function WeakTable({ title, nameLabel, rows }: { title: string; nameLabel: string; rows: WeakRow[] }) {
  const { t } = useTranslation()
  const withHesitant = rows.some((row) => row.hesitantRate !== undefined)
  const pct = (value: number) => `${Math.round(value * 100)}%`
  const num = 'py-3 pl-3 text-right whitespace-nowrap tabular-nums'
  return (
    <section>
      <h2 className="mb-2 text-base font-semibold text-ink">{title}</h2>
      <table className="w-full table-fixed text-sm">
        <thead className="text-ink-muted">
          <tr className="border-b border-border">
            <th scope="col" className="py-2 text-left font-medium">
              {nameLabel}
            </th>
            <th scope="col" className="hidden py-2 w-20 pl-3 text-right font-medium sm:w-28 sm:table-cell">
              {t('workspace.analytics.columns.attempts')}
            </th>
            <th scope="col" className="py-2 w-20 pl-3 text-right font-medium sm:w-28">
              {t('workspace.analytics.columns.errorRate')}
            </th>
            {withHesitant && (
              <th scope="col" className="py-2 w-20 pl-3 text-right font-medium sm:w-28">
                {t('workspace.analytics.columns.hesitantRate')}
              </th>
            )}
            <th scope="col" className="hidden py-2 w-20 pl-3 text-right font-medium sm:w-28 sm:table-cell">
              {t('workspace.analytics.columns.duration')}
            </th>
          </tr>
        </thead>
        <tbody className="divide-y divide-border">
          {rows.map((row) => (
            <tr key={row.id}>
              <th scope="row" className="py-1 text-left font-normal">
                {row.onOpen ? (
                  <button
                    type="button"
                    onClick={row.onOpen}
                    className="min-h-11 py-1 text-left font-medium text-ink underline decoration-border underline-offset-4 hover:text-accent hover:decoration-accent"
                  >
                    {row.title}
                  </button>
                ) : (
                  <span className="line-clamp-2 py-2 text-ink">{row.title}</span>
                )}
              </th>
              <td className={`${num} hidden text-ink-muted sm:table-cell`}>{row.attempts}</td>
              <td className={`${num} font-semibold text-ink`}>{pct(row.errorRate)}</td>
              {withHesitant && (
                <td className={`${num} text-ink`}>
                  {row.hesitantRate === undefined ? '' : pct(row.hesitantRate)}
                </td>
              )}
              <td className={`${num} hidden text-ink-muted sm:table-cell`}>
                {t('study.options.seconds', { count: Number((row.durationMs / 1000).toFixed(1)) })}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  )
}
