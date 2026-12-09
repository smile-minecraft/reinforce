import { Play } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { asApiErrorTranslator, isNotFoundApiError, localizedErrorMessage } from '../api/errors'
import { useKnowledgeCards } from '../api/hooks/useKnowledgeCards'
import { useQuestionTitles } from '../api/hooks/useQuestions'
import { useCreateSession, useWeaknessReport } from '../api/hooks/useStudySession'
import { EmptyState, ListSkeleton, Notice } from '../components/Notice'
import { PageHeader } from '../components/PageHeader'
import { Pill, PillRow } from '../components/Pill'
import { saveSessionConfig } from '../study/sessionConfig'
import { useWorkspace } from '../workspace/workspaceContextValue'

export function AnalyticsPage() {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const { data: report, isLoading, error, refetch } = useWeaknessReport(20)
  const { data: cards = [], isLoading: loadingCards } = useKnowledgeCards()
  const createSession = useCreateSession()
  const [launchError, setLaunchError] = useState<string | null>(null)

  async function launchWeaknessDrill() {
    setLaunchError(null)
    try {
      const res = await createSession.mutateAsync({ mode: 'weakness_drill' })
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
      <div className="rf-page space-y-10">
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
                  const cardTitle = cards.find((c) => c.id === entry.card_id)?.title
                  return {
                    id: entry.card_id,
                    title: cardTitle ?? missingCard,
                    onOpen: () =>
                      openTab({
                        id: `card:${entry.card_id}`,
                        kind: 'card',
                        path: `/cards/${encodeURIComponent(entry.card_id)}`,
                        // A missing name is translated when shown; while the
                        // list loads the card page names the tab itself.
                        ...(cardTitle
                          ? { entityTitle: cardTitle }
                          : loadingCards
                            ? {}
                            : { titleKey: 'reading.missingTitle' }),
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
