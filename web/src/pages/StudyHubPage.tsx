import { CalendarCheck, FileSpreadsheet, Flame, Layers, Play, Timer, X } from 'lucide-react'
import { useMemo, useState, type ComponentType } from 'react'
import { useTranslation } from 'react-i18next'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import { useKnowledgeCards } from '../api/hooks/useKnowledgeCards'
import { useNotes } from '../api/hooks/useNotes'
import { useExamSets } from '../api/hooks/useQuestions'
import { useCreateSession, useWeaknessReport } from '../api/hooks/useStudySession'
import { useSubjectGroups } from '../api/hooks/useSubjectGroups'
import type { CreateSessionRequest, SessionMode } from '../api/types'
import { Notice } from '../components/Notice'
import { PageHeader } from '../components/PageHeader'
import { PillToggle } from '../components/Pill'
import { SubjectGroupTree } from '../components/SubjectGroupTree'
import { saveSessionConfig } from '../study/sessionConfig'
import { RightSidebarSlot } from '../workspace/WorkspaceContext'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { resolveGroupSubjects } from '../workspace/workspaceLogic'

const MODES: Array<{ id: SessionMode; icon: ComponentType<{ className?: string }> }> = [
  { id: 'daily_due', icon: CalendarCheck },
  { id: 'full_exam', icon: FileSpreadsheet },
  { id: 'topic_drill', icon: Layers },
  { id: 'practical_exam', icon: Timer },
  { id: 'weakness_drill', icon: Flame },
]

const PRACTICAL_PRESETS = [15, 30, 45, 60, 120]
const PIN_RADII = [
  { value: 0.04, key: 'strict' },
  { value: 0.06, key: 'normal' },
  { value: 0.08, key: 'loose' },
] as const

export function StudyHubPage({ defaultMode }: { defaultMode?: SessionMode }) {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()

  const [mode, setMode] = useState<SessionMode>(defaultMode ?? 'daily_due')
  const [selectedGroupId, setSelectedGroupId] = useState<string | null>(null)
  const [questionLimit, setQuestionLimit] = useState(20)
  const [newCardLimit, setNewCardLimit] = useState(10)
  const [selectedExamSetId, setSelectedExamSetId] = useState('')
  const [totalTimeMins, setTotalTimeMins] = useState('')
  const [selectedCardIds, setSelectedCardIds] = useState<string[]>([])
  const [secondsPerQuestion, setSecondsPerQuestion] = useState(30)
  const [pinRadius, setPinRadius] = useState<number>(0.06)
  const [affectsScheduling, setAffectsScheduling] = useState(true)
  const [errorMsg, setErrorMsg] = useState<string | null>(null)

  const { data: examSets = [], isLoading: loadingExams } = useExamSets()
  const { data: cards = [], isLoading: loadingCards } = useKnowledgeCards()
  const { data: notes = [] } = useNotes()
  const { data: subjectGroups = [] } = useSubjectGroups()
  const { data: weakness, isLoading: loadingWeakness } = useWeaknessReport(10)
  const createSession = useCreateSession()

  const availableSubjects = useMemo(() => {
    const set = new Set<string>()
    for (const n of notes) set.add(n.subject)
    for (const c of cards) set.add(c.subject)
    for (const e of examSets) set.add(e.subject)
    return Array.from(set).sort()
  }, [notes, cards, examSets])

  const activeGroup = useMemo(
    () => (selectedGroupId ? subjectGroups.find((g) => g.id === selectedGroupId) ?? null : null),
    [subjectGroups, selectedGroupId],
  )

  const groupSubjects = useMemo(
    () => (selectedGroupId ? resolveGroupSubjects(subjectGroups, selectedGroupId) : null),
    [subjectGroups, selectedGroupId],
  )

  const filteredExamSets = useMemo(() => {
    if (!groupSubjects) return examSets
    const allowed = new Set(groupSubjects)
    return examSets.filter((es) => allowed.has(es.subject))
  }, [examSets, groupSubjects])

  const filteredCards = useMemo(() => {
    if (!groupSubjects) return cards
    const allowed = new Set(groupSubjects)
    return cards.filter((c) => allowed.has(c.subject))
  }, [cards, groupSubjects])

  const activeExamSetId = selectedExamSetId || (!selectedGroupId ? filteredExamSets[0]?.id || '' : '')

  function toggleCardSelection(cardId: string) {
    setSelectedCardIds((prev) =>
      prev.includes(cardId) ? prev.filter((id) => id !== cardId) : [...prev, cardId],
    )
  }

  async function handleStart() {
    setErrorMsg(null)
    const clampedSec = Math.min(300, Math.max(1, Math.round(secondsPerQuestion || 30)))
    const parsedMins = Number(totalTimeMins)
    const totalTimeSecs =
      mode === 'full_exam' && Number.isFinite(parsedMins) && parsedMins > 0
        ? Math.round(parsedMins * 60)
        : undefined

    const payload: CreateSessionRequest = {
      mode,
      subject_group_id: selectedGroupId ?? undefined,
      options: {
        question_limit: Math.min(200, Math.max(1, questionLimit)),
        affects_scheduling: affectsScheduling,
      },
    }

    if (mode === 'daily_due') {
      payload.options!.new_card_limit = Math.max(0, newCardLimit)
    } else if (mode === 'full_exam') {
      if (activeExamSetId) {
        payload.exam_set_id = activeExamSetId
      } else if (!selectedGroupId) {
        setErrorMsg(t('study.options.noExamSets'))
        return
      }
      if (totalTimeSecs) payload.options!.total_time_secs = totalTimeSecs
    } else if (mode === 'topic_drill') {
      if (selectedCardIds.length === 0) {
        setErrorMsg(t('study.options.selectCards'))
        return
      }
      payload.knowledge_card_ids = selectedCardIds
    } else if (mode === 'practical_exam') {
      payload.options!.seconds_per_question = clampedSec
      payload.options!.pin_radius = pinRadius
    }

    try {
      const res = await createSession.mutateAsync(payload)
      if (res.question_count === 0) {
        setErrorMsg(t('study.options.emptySessionError'))
        return
      }
      const cfg = {
        mode,
        secondsPerQuestion: mode === 'practical_exam' ? clampedSec : null,
        totalTimeSecs: totalTimeSecs ?? null,
      }
      saveSessionConfig(res.session_id, cfg)
      const tabTitle = activeGroup
        ? t('workspace.tabs.reviewWithTitle', { title: activeGroup.name })
        : t('workspace.tabs.reviewWithTitle', { title: t(`study.modes.${mode}.name`) })
      openTab({
        id: `session:${res.session_id}`,
        kind: 'session',
        path: `/study/session/${encodeURIComponent(res.session_id)}`,
        title: tabTitle,
        navState: cfg,
      })
    } catch (err) {
      setErrorMsg(localizedErrorMessage(err, asApiErrorTranslator(t)))
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {/* Right Sidebar: Pick a single nested Subject Group for the exam */}
      <RightSidebarSlot>
        <div className="rf-pane-scroll flex-1 overflow-y-auto p-3">
          <SubjectGroupTree
            groups={subjectGroups}
            availableSubjects={availableSubjects}
            selectedGroupId={selectedGroupId}
            onSelectGroup={(gid) => {
              setSelectedGroupId(gid)
              setSelectedExamSetId('')
              setErrorMsg(null)
              if (gid) {
                const allowed = new Set(resolveGroupSubjects(subjectGroups, gid))
                setSelectedCardIds((prev) =>
                  prev.filter((cid) => {
                    const card = cards.find((c) => c.id === cid)
                    return card ? allowed.has(card.subject) : false
                  }),
                )
              }
            }}
            editable
          />
        </div>
      </RightSidebarSlot>

      <div className="rf-pane-scroll flex-1 overflow-y-auto">
        <form
          onSubmit={(event) => {
            event.preventDefault()
            void handleStart()
          }}
          className="rf-page space-y-6"
        >
          <PageHeader
            title={t('study.title')}
            description={
              activeGroup
                ? t('study.groupScope', { name: activeGroup.name })
                : t('study.subtitle')
            }
            actions={
              activeGroup && (
                <PillToggle
                  pressed
                  onClick={() => setSelectedGroupId(null)}
                  aria-label={t('workspace.groups.clearNamed', { name: activeGroup.name })}
                >
                  {activeGroup.name}
                  <X className="h-3.5 w-3.5" aria-hidden="true" />
                </PillToggle>
              )
            }
          />

          <fieldset>
            <legend className="pb-2 text-sm font-semibold text-ink">{t('study.modeLabel')}</legend>
            <div className="divide-y divide-border border-y border-border">
              {MODES.map(({ id, icon: Icon }) => {
                const active = mode === id
                return (
                  <div key={id}>
                    <label className="flex cursor-pointer items-start gap-3 py-4">
                      <input
                        type="radio"
                        name="study-mode"
                        value={id}
                        checked={active}
                        onChange={() => {
                          setMode(id)
                          setErrorMsg(null)
                        }}
                        className="mt-1 h-4 w-4 shrink-0 accent-accent"
                      />
                      <span className="min-w-0 flex-1">
                        <span
                          className={`block text-base font-semibold ${active ? 'text-accent' : 'text-ink'}`}
                        >
                          {t(`study.modes.${id}.name`)}
                        </span>
                        <span className="mt-0.5 block max-w-[60ch] text-sm text-ink-muted">
                          {t(`study.modes.${id}.desc`)}
                        </span>
                      </span>
                      <Icon
                        className={`mt-0.5 h-5 w-5 shrink-0 ${active ? 'text-accent' : 'text-ink-muted'}`}
                      />
                    </label>
                    {active && <div className="pb-5 pl-7 empty:hidden">{renderOptions()}</div>}
                  </div>
                )
              })}
            </div>
          </fieldset>

          <label className="flex min-h-11 w-fit cursor-pointer items-start gap-3">
            <input
              type="checkbox"
              checked={affectsScheduling}
              onChange={(e) => setAffectsScheduling(e.target.checked)}
              className="mt-1 h-4 w-4 shrink-0 accent-accent"
            />
            <span>
              <span className="block text-sm font-medium text-ink">
                {t('study.options.affectsScheduling')}
              </span>
              <span className="block text-sm text-ink-muted">
                {t('study.options.affectsSchedulingHint')}
              </span>
            </span>
          </label>

          {errorMsg && <Notice tone="bad">{errorMsg}</Notice>}

          <div>
            <button
              type="submit"
              disabled={createSession.isPending}
              className="rf-btn rf-btn-primary w-full sm:w-auto sm:min-w-44"
            >
              <Play className="h-4 w-4 fill-current" />
              {createSession.isPending
                ? t('study.options.starting')
                : t('study.options.startSession')}
            </button>
          </div>
        </form>
      </div>
    </div>
  )

  function renderOptions() {
    if (mode === 'daily_due') {
      return (
        <div className="grid max-w-md grid-cols-2 gap-4">
          <label className="flex flex-col gap-1.5">
            <span className="text-sm text-ink">{t('study.options.questionLimit')}</span>
            <input
              type="number"
              inputMode="numeric"
              min={1}
              max={200}
              value={questionLimit}
              onChange={(e) => setQuestionLimit(Number(e.target.value))}
              className="rf-field tabular-nums"
            />
          </label>
          <label className="flex flex-col gap-1.5">
            <span className="text-sm text-ink">{t('study.options.newCardLimit')}</span>
            <input
              type="number"
              inputMode="numeric"
              min={0}
              max={100}
              value={newCardLimit}
              onChange={(e) => setNewCardLimit(Number(e.target.value))}
              className="rf-field tabular-nums"
            />
          </label>
        </div>
      )
    }

    if (mode === 'full_exam') {
      if (loadingExams) return <p className="text-sm text-ink-muted">{t('common.loading')}</p>
      if (filteredExamSets.length === 0 && !activeGroup) {
        return <p className="text-sm text-ink-muted">{t('study.options.noExamSets')}</p>
      }
      return (
        <div className="grid gap-4 sm:grid-cols-2">
          <label className="flex flex-col gap-1.5">
            <span className="text-sm text-ink">{t('study.options.selectExamSet')}</span>
            <select
              value={activeExamSetId}
              onChange={(e) => setSelectedExamSetId(e.target.value)}
              className="rf-field"
            >
              {activeGroup && (
                <option value="">
                  {t('workspace.groups.reviewThisGroup')}：{activeGroup.name}
                </option>
              )}
              {filteredExamSets.map((es) => (
                <option key={es.id} value={es.id}>
                  {es.title}
                  {es.exam_year ? ` (${es.exam_year})` : ''}
                  {es.expected_questions
                    ? ` ${t('study.options.examQuestionCount', { count: es.expected_questions })}`
                    : ''}
                </option>
              ))}
            </select>
          </label>
          <label className="flex flex-col gap-1.5">
            <span className="text-sm text-ink">{t('study.options.totalTimeMins')}</span>
            <input
              type="number"
              inputMode="numeric"
              min={1}
              max={480}
              placeholder={t('study.options.noTimeLimit')}
              value={totalTimeMins}
              onChange={(e) => setTotalTimeMins(e.target.value)}
              className="rf-field tabular-nums"
            />
          </label>
        </div>
      )
    }

    if (mode === 'topic_drill') {
      if (loadingCards) return <p className="text-sm text-ink-muted">{t('common.loading')}</p>
      if (filteredCards.length === 0) {
        return <p className="text-sm text-ink-muted">{t('reading.noCards')}</p>
      }
      return (
        <fieldset>
          <legend className="flex w-full items-baseline justify-between gap-3 text-sm text-ink">
            <span>{t('study.options.selectCards')}</span>
            <span className="text-ink-muted tabular-nums">
              {t('study.options.selectedCardsCount', { count: selectedCardIds.length })}
            </span>
          </legend>
          <div className="rf-pane-scroll mt-2 max-h-72 overflow-y-auto rounded-xl border border-border">
            {filteredCards.map((card) => (
              <label
                key={card.id}
                className="flex min-h-11 cursor-pointer items-center gap-3 px-3.5 py-2 text-sm text-ink hover:bg-canvas"
              >
                <input
                  type="checkbox"
                  checked={selectedCardIds.includes(card.id)}
                  onChange={() => toggleCardSelection(card.id)}
                  className="h-4 w-4 shrink-0 accent-accent"
                />
                <span className="min-w-0">{card.title}</span>
              </label>
            ))}
          </div>
        </fieldset>
      )
    }

    if (mode === 'practical_exam') {
      return (
        <div className="space-y-5">
          <div>
            <div className="flex items-baseline justify-between gap-3">
              <label htmlFor="practical-secs" className="text-sm text-ink">
                {t('study.options.secondsPerQuestion')}
              </label>
              <span className="text-base font-semibold text-ink tabular-nums">
                {t('study.options.seconds', { count: secondsPerQuestion })}
              </span>
            </div>
            <input
              id="practical-secs"
              type="range"
              min={1}
              max={300}
              value={secondsPerQuestion}
              onChange={(e) => setSecondsPerQuestion(Number(e.target.value))}
              className="rf-range"
            />
            <div className="flex flex-wrap gap-1.5">
              {PRACTICAL_PRESETS.map((preset) => (
                <button
                  key={preset}
                  type="button"
                  aria-pressed={secondsPerQuestion === preset}
                  onClick={() => setSecondsPerQuestion(preset)}
                  className="rf-chip tabular-nums"
                >
                  {t('study.options.seconds', { count: preset })}
                </button>
              ))}
            </div>
          </div>

          <div role="group" aria-label={t('study.options.pinRadius')}>
            <div className="text-sm text-ink">{t('study.options.pinRadius')}</div>
            <div className="rf-segments mt-2">
              {PIN_RADII.map(({ value, key }) => (
                <button
                  key={value}
                  type="button"
                  aria-pressed={pinRadius === value}
                  onClick={() => setPinRadius(value)}
                >
                  {t(`study.options.pinRadiusLevel.${key}`)}
                </button>
              ))}
            </div>
            <p className="mt-1.5 text-sm text-ink-muted">
              {t('study.options.pinRadiusHint', { pct: Math.round(pinRadius * 100) })}
            </p>
          </div>
        </div>
      )
    }

    if (loadingWeakness) return <p className="text-sm text-ink-muted">{t('common.loading')}</p>
    if (!weakness || (weakness.knowledge_cards.length === 0 && weakness.questions.length === 0)) {
      return <p className="text-sm text-ink-muted">{t('study.weaknessPreview.empty')}</p>
    }
    if (weakness.knowledge_cards.length === 0) return null
    return (
      <div>
        <div className="text-sm text-ink">{t('study.weaknessPreview.heading')}</div>
        <ul className="mt-1.5 space-y-1 text-sm">
          {weakness.knowledge_cards.slice(0, 5).map((entry) => (
            <li key={entry.card_id} className="flex items-baseline justify-between gap-4">
              <span className="min-w-0 text-ink">
                {cards.find((c) => c.id === entry.card_id)?.title ??
                  t(loadingCards ? 'common.loading' : 'reading.missingTitle')}
              </span>
              <span className="shrink-0 text-ink-muted tabular-nums">
                {t('study.weaknessPreview.errorRate', { pct: Math.round(entry.error_rate * 100) })}
              </span>
            </li>
          ))}
        </ul>
      </div>
    )
  }
}
