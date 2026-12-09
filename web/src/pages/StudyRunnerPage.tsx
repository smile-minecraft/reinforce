import {
  AlertTriangle,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Circle,
  CircleDot,
  Clock,
  ExternalLink,
  FileSearch,
  Info,
  Pause,
  Play,
  XCircle,
} from 'lucide-react'
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react'
import { useTranslation } from 'react-i18next'
import { useLocation, useParams } from 'react-router'
import { api } from '../api/client'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import {
  useFinishSession,
  usePauseSession,
  useResumeSession,
  useSelectSessionQuestion,
  useStudySession,
  useSubmitAnswer,
  useTickSession,
} from '../api/hooks/useStudySession'
import type {
  AnswerSubmission,
  FinishSessionResponse,
  GradingOutcome,
  NormalizedPoint,
  PinClick,
  QuestionCard,
  SessionState,
} from '../api/types'
import { BlockRenderer } from '../blocks/BlockRenderer'
import { AnchorDrawer } from '../components/AnchorDrawer'
import { Notice } from '../components/Notice'
import { Pill, PillRow } from '../components/Pill'
import { decideAfterSubmit, type AdvanceDecision } from '../study/autoAdvance'
import { OptionLinkedCards } from '../study/OptionLinkedCards'
import { answerPinNos, nextPinNo, placePin, stemMedia } from '../study/pinLogic'
import { PracticalCanvas } from '../study/PracticalCanvas'
import { canReviewQuestion, questionPagePath } from '../study/questionLink'
import { loadSessionConfig, type StoredSessionConfig } from '../study/sessionConfig'
import { StudySummary, type SessionReviewEntry } from '../study/StudySummary'
import { RightSidebarSlot } from '../workspace/WorkspaceContext'
import { useWorkspace } from '../workspace/workspaceContextValue'
import {
  buildGroupedQuestionSidebar,
  buildQuestionUnits,
  CONFIDENCE_LEVELS_5,
  findUnitIndexBySessionIndex,
  mapConfidence5ToCore,
  type ConfidenceLevel5,
  type QuestionUnit,
} from '../workspace/workspaceLogic'

/** Shape as well as color, so the state reads without color. */
const UNIT_STATES = {
  open: { icon: Circle, className: 'text-control' },
  answered: { icon: CircleDot, className: 'text-accent' },
  correct: { icon: CheckCircle2, className: 'text-ok' },
  wrong: { icon: XCircle, className: 'text-bad' },
} as const

function formatTimer(secs: number): string {
  const clamped = Math.max(0, Math.ceil(secs))
  const m = Math.floor(clamped / 60)
  const s = clamped % 60
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`
}

interface QuestionDraft {
  selectedKeys: string[]
  textAnswer: string
  pinClicks: PinClick[]
  /** Pin the learner picked to place or move next. */
  selectedPinNo: number | null
  /** Names typed for each asked pin of a multi-pin identify question. */
  pinTerms: Record<number, string>
}

const EMPTY_DRAFT: QuestionDraft = {
  selectedKeys: [],
  textAnswer: '',
  pinClicks: [],
  selectedPinNo: null,
  pinTerms: {},
}

interface SubmittedFeedback {
  question: QuestionCard
  submission: AnswerSubmission
  grading: GradingOutcome | null
  timedOut?: boolean
}

/** A correct answer waiting to move on, tied to the unit it was given on. */
interface PendingAdvance {
  unitKey: number
  delayMs: number
}

/** Scrolls without animation when the learner asked for reduced motion. */
function scrollBehavior(): ScrollBehavior {
  return window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth'
}

interface LegacyReviewingState {
  sessionIndex: number
  question: QuestionCard
  nextState: SessionState
}

export function StudyRunnerPage() {
  const { id: sessionId = '' } = useParams()
  return <StudyRunnerContent key={sessionId} sessionId={sessionId} />
}

function StudyRunnerContent({ sessionId }: { sessionId: string }) {
  const location = useLocation()
  const { t } = useTranslation()
  const { openTab, setMobileRightOpen } = useWorkspace()

  const storedConfig = useMemo<StoredSessionConfig | null>(() => {
    const navState = location.state as Partial<StoredSessionConfig> | null
    const fromStorage = loadSessionConfig(sessionId)
    if (navState?.mode) {
      return {
        mode: navState.mode,
        secondsPerQuestion: navState.secondsPerQuestion ?? fromStorage?.secondsPerQuestion ?? null,
        totalTimeSecs: navState.totalTimeSecs ?? fromStorage?.totalTimeSecs ?? null,
      }
    }
    return fromStorage
  }, [location.state, sessionId])

  const {
    data: snapshot,
    isLoading,
    error: sessionError,
    refetch: refetchSession,
  } = useStudySession(sessionId)
  const pauseMutation = usePauseSession(sessionId)
  const resumeMutation = useResumeSession(sessionId)
  const tickMutation = useTickSession(sessionId)
  const selectMutation = useSelectSessionQuestion(sessionId)
  const submitMutation = useSubmitAnswer(sessionId)
  const finishMutation = useFinishSession(sessionId)

  // Local overrides for drafts & feedback (merged with server snapshot below)
  const [localDraftsByIndex, setLocalDraftsByIndex] = useState<Record<number, QuestionDraft>>({})
  const [localFeedbackByIndex, setLocalFeedbackByIndex] = useState<
    Record<number, SubmittedFeedback>
  >({})
  const [legacyReviewing, setLegacyReviewing] = useState<LegacyReviewingState | null>(null)
  const [confidence5, setConfidence5] = useState<ConfidenceLevel5>('certain')
  const [activeUnitIdx, setActiveUnitIdx] = useState(0)

  const [actionError, setActionError] = useState<string | null>(null)
  const [statusToast, setStatusToast] = useState<string | null>(null)
  const [activeAnchorId, setActiveAnchorId] = useState<string | null>(null)
  const [confirmingFinish, setConfirmingFinish] = useState(false)
  const [finishResult, setFinishResult] = useState<FinishSessionResponse | null>(null)
  const [pendingAdvance, setPendingAdvance] = useState<PendingAdvance | null>(null)
  // A fresh object per request, so asking for the same target twice still moves focus.
  const [focusRequest, setFocusRequest] = useState<{ target: 'next' | 'finish' } | null>(null)
  const nextButtonRef = useRef<HTMLButtonElement | null>(null)
  const finishButtonRef = useRef<HTMLButtonElement | null>(null)
  const headerFinishRef = useRef<HTMLButtonElement | null>(null)

  const autoPausedByVisibilityRef = useRef(false)
  const [visibilityPausedNotice, setVisibilityPausedNotice] = useState(false)
  const scrollContainerRef = useRef<HTMLDivElement | null>(null)

  const mode = snapshot?.mode ?? storedConfig?.mode ?? 'daily_due'
  const isPractical = mode === 'practical_exam'
  const isFullExam = mode === 'full_exam'
  const perQuestionLimitSecs = isPractical ? (storedConfig?.secondsPerQuestion ?? 30) : null
  const totalExamLimitSecs = isFullExam ? (storedConfig?.totalTimeSecs ?? null) : null
  const isTimedMode = perQuestionLimitSecs !== null || totalExamLimitSecs !== null

  const [questionRemainingSecs, setQuestionRemainingSecs] = useState<number>(
    perQuestionLimitSecs ?? 30,
  )
  const [totalRemainingSecs, setTotalRemainingSecs] = useState<number>(totalExamLimitSecs ?? 0)
  const tickInFlightRef = useRef(false)
  const lastSyncRef = useRef<number>(0)

  const sessionState = snapshot?.state
  const isPaused = sessionState?.status === 'paused'
  const isExpired = sessionState?.status === 'expired'
  const isSubmitted = sessionState?.status === 'submitted'

  const isFullListMode = Boolean(snapshot?.questions && snapshot.questions.length > 0)
  const serverIndex =
    sessionState && (sessionState.status === 'in_progress' || sessionState.status === 'paused')
      ? sessionState.index
      : 0

  // Build QuestionUnits from snapshot.questions (or fallback to single snapshot.question for older servers)
  const allQuestions = useMemo<QuestionCard[]>(() => {
    if (isFullListMode && snapshot?.questions) {
      return snapshot.questions
    }
    if (legacyReviewing) {
      return [legacyReviewing.question]
    }
    return snapshot?.question ? [snapshot.question] : []
  }, [isFullListMode, snapshot, legacyReviewing])

  const units = useMemo<QuestionUnit[]>(() => {
    if (isFullListMode) {
      return buildQuestionUnits(
        allQuestions,
        snapshot?.question_groups ?? {},
        snapshot?.exam_sets ?? {},
      )
    }
    if (legacyReviewing) {
      return buildQuestionUnits(
        [legacyReviewing.question],
        snapshot?.question_groups ?? {},
        snapshot?.exam_sets ?? {},
        legacyReviewing.sessionIndex,
      )
    }
    return buildQuestionUnits(
      allQuestions,
      snapshot?.question_groups ?? {},
      snapshot?.exam_sets ?? {},
      serverIndex,
    )
  }, [
    isFullListMode,
    allQuestions,
    legacyReviewing,
    snapshot?.question_groups,
    snapshot?.exam_sets,
    serverIndex,
  ])

  const sidebarBuckets = useMemo(
    () => buildGroupedQuestionSidebar(units, t('workspace.sidebar.ungroupedExam')),
    [units, t],
  )

  // Derive merged server + local feedback & drafts (no setState inside useEffect)
  const feedbackByIndex = useMemo<Record<number, SubmittedFeedback>>(() => {
    const merged: Record<number, SubmittedFeedback> = {}
    if (isFullListMode) {
      const answers = snapshot?.answers ?? []
      const graded = snapshot?.graded ?? []
      for (const ans of answers) {
        const matchedGraded = graded.find((g) => g.record.index === ans.index)
        const q = allQuestions[ans.index]
        if (q) {
          merged[ans.index] = {
            question: q,
            submission: ans.submission,
            grading: matchedGraded?.outcome ?? null,
            timedOut: ans.timed_out,
          }
        }
      }
    }
    return { ...merged, ...localFeedbackByIndex }
  }, [isFullListMode, snapshot, allQuestions, localFeedbackByIndex])

  const draftsByIndex = useMemo<Record<number, QuestionDraft>>(() => {
    const merged: Record<number, QuestionDraft> = {}
    if (isFullListMode) {
      for (const ans of snapshot?.answers ?? []) {
        if (ans.submission.kind === 'keys') {
          const question = allQuestions[ans.index]
          const targets = question ? answerPinNos(question) : []
          const values = ans.submission.values
          merged[ans.index] =
            question?.question_type === 'pin_identify'
              ? {
                  ...EMPTY_DRAFT,
                  pinTerms: Object.fromEntries(targets.map((no, i) => [no, values[i] ?? ''])),
                }
              : { ...EMPTY_DRAFT, selectedKeys: values }
        } else if (ans.submission.kind === 'text') {
          merged[ans.index] = { ...EMPTY_DRAFT, textAnswer: ans.submission.value }
        } else if (ans.submission.kind === 'pin_clicks') {
          merged[ans.index] = { ...EMPTY_DRAFT, pinClicks: ans.submission.clicks }
        }
      }
    }
    return { ...merged, ...localDraftsByIndex }
  }, [isFullListMode, snapshot, allQuestions, localDraftsByIndex])

  // Keep activeUnitIdx clamped
  const clampedUnitIdx = isFullListMode
    ? Math.min(activeUnitIdx, Math.max(0, units.length - 1))
    : 0
  const currentUnit: QuestionUnit | null = units[clampedUnitIdx] ?? null

  const currentUnitFullyGraded = Boolean(
    currentUnit &&
      currentUnit.items.length > 0 &&
      currentUnit.items.every((item) => Boolean(feedbackByIndex[item.sessionIndex]?.grading)),
  )

  const answeredCount = Object.keys(feedbackByIndex).length
  const totalQuestionCount = snapshot?.question_count ?? allQuestions.length

  const navigateToUnit = useCallback(
    async (targetUnitIndex: number) => {
      if (!isFullListMode) return
      if (targetUnitIndex < 0 || targetUnitIndex >= units.length) return
      const targetUnit = units[targetUnitIndex]
      setActiveUnitIdx(targetUnitIndex)
      setPendingAdvance(null)
      setConfirmingFinish(false)
      setActionError(null)
      setMobileRightOpen(false)
      scrollContainerRef.current?.scrollTo({ top: 0, behavior: scrollBehavior() })
      if (perQuestionLimitSecs !== null) {
        setQuestionRemainingSecs(perQuestionLimitSecs)
      }
      const firstSessionIdx = targetUnit.items[0]?.sessionIndex
      if (
        typeof firstSessionIdx === 'number' &&
        (sessionState?.status === 'in_progress' || sessionState?.status === 'paused')
      ) {
        try {
          await selectMutation.mutateAsync(firstSessionIdx)
        } catch {
          // Graceful fallback if older server doesn't support /select
        }
      }
    },
    [
      isFullListMode,
      units,
      perQuestionLimitSecs,
      sessionState?.status,
      selectMutation,
      setMobileRightOpen,
    ],
  )

  const handleNextUnit = useCallback(async () => {
    if (isFullListMode) {
      await navigateToUnit(clampedUnitIdx + 1)
      return
    }
    if (legacyReviewing) {
      setLegacyReviewing(null)
      setPendingAdvance(null)
      setConfirmingFinish(false)
      setActionError(null)
      scrollContainerRef.current?.scrollTo({ top: 0, behavior: scrollBehavior() })
      if (perQuestionLimitSecs !== null) {
        setQuestionRemainingSecs(perQuestionLimitSecs)
      }
      await refetchSession()
    }
  }, [
    isFullListMode,
    navigateToUnit,
    clampedUnitIdx,
    legacyReviewing,
    perQuestionLimitSecs,
    refetchSession,
  ])

  // The delayed advance runs whichever handler is current when it fires.
  const handleNextUnitRef = useRef(handleNextUnit)
  useEffect(() => {
    handleNextUnitRef.current = handleNextUnit
  }, [handleNextUnit])

  const currentUnitKey = currentUnit?.items[0]?.sessionIndex ?? null
  const autoAdvanceArmed =
    pendingAdvance !== null &&
    pendingAdvance.unitKey === currentUnitKey &&
    sessionState?.status === 'in_progress' &&
    !finishResult

  // A correct answer moves on by itself unless the learner clicks, types or leaves the page first.
  // Every way off the unit (navigating, pausing, hiding the page) clears the pending advance.
  useEffect(() => {
    if (!pendingAdvance || !autoAdvanceArmed) return
    const cancel = () => setPendingAdvance(null)
    const onVisibilityChange = () => {
      if (document.hidden) cancel()
    }
    const timer = window.setTimeout(() => {
      setPendingAdvance(null)
      void handleNextUnitRef.current()
    }, pendingAdvance.delayMs)
    window.addEventListener('pointerdown', cancel, true)
    window.addEventListener('keydown', cancel, true)
    document.addEventListener('visibilitychange', onVisibilityChange)
    return () => {
      window.clearTimeout(timer)
      window.removeEventListener('pointerdown', cancel, true)
      window.removeEventListener('keydown', cancel, true)
      document.removeEventListener('visibilitychange', onVisibilityChange)
    }
  }, [pendingAdvance, autoAdvanceArmed])

  // After a submit that stays put, hand the keyboard the next step.
  useEffect(() => {
    if (!focusRequest) return
    const target =
      focusRequest.target === 'next'
        ? nextButtonRef.current
        : (finishButtonRef.current ?? headerFinishRef.current)
    target?.focus()
  }, [focusRequest])

  const handleFinish = useCallback(async () => {
    setConfirmingFinish(false)
    setActionError(null)
    try {
      const result = await finishMutation.mutateAsync()
      setFinishResult(result)
    } catch (err) {
      setActionError(localizedErrorMessage(err, asApiErrorTranslator(t)))
    }
  }, [finishMutation, t])

  const unansweredCount = Math.max(0, totalQuestionCount - answeredCount)
  function requestFinish() {
    if (unansweredCount > 0) setConfirmingFinish(true)
    else void handleFinish()
  }

  const runServerTick = useCallback(async () => {
    if (!sessionId || tickInFlightRef.current || finishResult) return
    tickInFlightRef.current = true
    try {
      const outcome = await tickMutation.mutateAsync()
      lastSyncRef.current = Date.now()

      if (outcome.type === 'question_timed_out') {
        const revealed =
          outcome.revealed_question ??
          (isFullListMode ? allQuestions[outcome.index] : snapshot?.question) ??
          null
        const alreadyGraded = Boolean(feedbackByIndex[outcome.index]?.grading)
        if (revealed && !alreadyGraded) {
          setLocalFeedbackByIndex((prev) => {
            if (prev[outcome.index]?.grading) return prev
            return {
              ...prev,
              [outcome.index]: {
                question: revealed,
                submission: { kind: 'timed_out' },
                grading: outcome.graded.outcome,
                timedOut: true,
              },
            }
          })
        }
        const refreshed = await refetchSession()
        const st = refreshed.data?.state
        if (isFullListMode) {
          if (!alreadyGraded && st && (st.status === 'in_progress' || st.status === 'paused')) {
            setActiveUnitIdx(findUnitIndexBySessionIndex(units, st.index))
            if (perQuestionLimitSecs !== null) {
              setQuestionRemainingSecs(perQuestionLimitSecs)
            }
          }
        } else if (revealed && !alreadyGraded) {
          setLegacyReviewing({
            sessionIndex: outcome.index,
            question: revealed,
            nextState: st ?? { status: 'submitted' },
          })
        }
      } else if (outcome.type === 'session_expired') {
        await refetchSession()
      }
    } catch {
      // Transient tick errors retry next cycle
    } finally {
      tickInFlightRef.current = false
    }
  }, [
    sessionId,
    finishResult,
    tickMutation,
    isFullListMode,
    allQuestions,
    snapshot,
    feedbackByIndex,
    refetchSession,
    units,
    perQuestionLimitSecs,
  ])

  const shouldRunTimer =
    isTimedMode &&
    sessionState?.status === 'in_progress' &&
    !finishResult &&
    !(isPractical && (currentUnitFullyGraded || legacyReviewing !== null))

  // Countdown timer loop (stops automatically in practical_exam once current unit is graded)
  useEffect(() => {
    if (!shouldRunTimer) {
      return
    }
    let lastFrame = performance.now()
    lastSyncRef.current = Date.now()
    const timer = window.setInterval(() => {
      const now = performance.now()
      const dt = (now - lastFrame) / 1000
      lastFrame = now

      if (perQuestionLimitSecs !== null) {
        setQuestionRemainingSecs((prev) => {
          const next = Math.max(0, prev - dt)
          if (next <= 0 && prev > 0) void runServerTick()
          return next
        })
      }
      if (totalExamLimitSecs !== null) {
        setTotalRemainingSecs((prev) => {
          const next = Math.max(0, prev - dt)
          if (next <= 0 && prev > 0) void runServerTick()
          return next
        })
      }
      if (Date.now() - lastSyncRef.current >= 5000) {
        void runServerTick()
      }
    }, 250)
    return () => window.clearInterval(timer)
  }, [shouldRunTimer, perQuestionLimitSecs, totalExamLimitSecs, runServerTick])

  // Visibility auto-pause
  useEffect(() => {
    if (!isTimedMode || !sessionId || finishResult) return
    function onVisibilityChange() {
      if (document.hidden) {
        if (sessionState?.status === 'in_progress') {
          autoPausedByVisibilityRef.current = true
          setVisibilityPausedNotice(true)
          void api.pauseSession(sessionId).then(() => refetchSession()).catch(() => {})
        }
      } else if (autoPausedByVisibilityRef.current) {
        autoPausedByVisibilityRef.current = false
        void api.resumeSession(sessionId).then(() => refetchSession()).catch(() => {})
      }
    }
    document.addEventListener('visibilitychange', onVisibilityChange)
    return () => document.removeEventListener('visibilitychange', onVisibilityChange)
  }, [isTimedMode, sessionId, sessionState?.status, finishResult, refetchSession])

  function updateDraft(sessionIndex: number, updater: (prev: QuestionDraft) => QuestionDraft) {
    setLocalDraftsByIndex((prev) => ({
      ...prev,
      [sessionIndex]: updater(prev[sessionIndex] ?? draftsByIndex[sessionIndex] ?? EMPTY_DRAFT),
    }))
  }

  function buildSubmissionFor(question: QuestionCard, draft: QuestionDraft): AnswerSubmission | null {
    if (question.grading_mode === 'voided') {
      return question.options.length > 0
        ? {
            kind: 'keys',
            values: draft.selectedKeys.length > 0 ? draft.selectedKeys : [question.options[0].key],
          }
        : { kind: 'text', value: draft.textAnswer.trim() || '-' }
    }
    switch (question.question_type) {
      case 'single_choice':
      case 'multiple_choice':
        return draft.selectedKeys.length > 0 ? { kind: 'keys', values: draft.selectedKeys } : null
      case 'pin_locate':
        return answerPinNos(question).every((no) => draft.pinClicks.some((c) => c.no === no)) &&
          draft.pinClicks.length > 0
          ? { kind: 'pin_clicks', clicks: draft.pinClicks }
          : null
      case 'pin_identify': {
        const targets = answerPinNos(question)
        if (targets.length > 1) {
          const values = targets.map((no) => (draft.pinTerms[no] ?? '').trim())
          return values.every(Boolean) ? { kind: 'keys', values } : null
        }
        return draft.textAnswer.trim().length > 0
          ? { kind: 'text', value: draft.textAnswer.trim() }
          : null
      }
      case 'short_answer':
      case 'vocab':
      case 'image_qa':
      case 'image_occlusion':
        return draft.textAnswer.trim().length > 0
          ? { kind: 'text', value: draft.textAnswer.trim() }
          : null
    }
  }

  // Can submit if at least one question in currentUnit has a valid draft
  const submittableItems = useMemo(() => {
    if (!currentUnit || sessionState?.status !== 'in_progress' || legacyReviewing !== null) {
      return []
    }
    return currentUnit.items.filter(({ sessionIndex, question }) => {
      const sub = buildSubmissionFor(question, draftsByIndex[sessionIndex] ?? EMPTY_DRAFT)
      if (!sub) return false
      if (!isFullExam && feedbackByIndex[sessionIndex]?.grading) return false
      return true
    })
  }, [currentUnit, draftsByIndex, feedbackByIndex, isFullExam, sessionState?.status, legacyReviewing])

  function applyAdvanceDecision(decision: AdvanceDecision) {
    switch (decision.kind) {
      case 'advance_after_delay':
        if (currentUnitKey !== null) {
          setPendingAdvance({ unitKey: currentUnitKey, delayMs: decision.delayMs })
        }
        break
      case 'advance_now':
        void navigateToUnit(clampedUnitIdx + 1)
        break
      case 'focus_next':
        setFocusRequest({ target: 'next' })
        break
      case 'focus_finish':
        setFocusRequest({ target: 'finish' })
        break
      case 'stay':
        break
    }
  }

  async function handleSubmitCurrentUnit() {
    if (!currentUnit || submittableItems.length === 0) return
    setActionError(null)
    const { confidence, impliedErrorTag } = mapConfidence5ToCore(confidence5)
    const errorTags = impliedErrorTag ? [impliedErrorTag] : undefined

    try {
      let lastRes: Awaited<ReturnType<typeof submitMutation.mutateAsync>> | null = null
      let lastSubmitted: { sessionIndex: number; question: QuestionCard } | null = null
      const submittedNow = new Map<number, SubmittedFeedback>()

      for (const { sessionIndex, question } of submittableItems) {
        const submission = buildSubmissionFor(question, draftsByIndex[sessionIndex] ?? EMPTY_DRAFT)
        if (!submission) continue

        const res = await submitMutation.mutateAsync({
          index: isFullListMode ? sessionIndex : undefined,
          submission,
          confidence,
          error_tags: errorTags,
        })
        lastRes = res
        lastSubmitted = { sessionIndex, question }

        const feedback: SubmittedFeedback = {
          question: res.revealed_question ?? question,
          submission,
          grading: res.grading,
        }
        submittedNow.set(sessionIndex, feedback)
        setLocalFeedbackByIndex((prev) => ({ ...prev, [sessionIndex]: feedback }))
      }

      if (isFullListMode) {
        if (isFullExam) {
          setStatusToast(t('study.runner.recorded'))
          window.setTimeout(() => setStatusToast(null), 1600)
        }
        await refetchSession()
        if (lastRes) {
          applyAdvanceDecision(
            decideAfterSubmit({
              items: currentUnit.items.map(({ sessionIndex }) => {
                const fb = submittedNow.get(sessionIndex) ?? feedbackByIndex[sessionIndex]
                return { answered: Boolean(fb), grading: fb?.grading ?? null }
              }),
              deferredGrading: lastRes.grading === null,
              hasNextUnit: clampedUnitIdx < units.length - 1,
            }),
          )
        }
      } else if (lastRes && lastSubmitted) {
        if (lastRes.grading !== null) {
          // Legacy single-question server already advanced state.index; keep feedback visible until the runner moves on
          setLegacyReviewing({
            sessionIndex: lastSubmitted.sessionIndex,
            question: lastRes.revealed_question ?? lastSubmitted.question,
            nextState: lastRes.state,
          })
          applyAdvanceDecision(
            decideAfterSubmit({
              items: [{ answered: true, grading: lastRes.grading }],
              deferredGrading: false,
              hasNextUnit:
                lastRes.state.status === 'in_progress' || lastRes.state.status === 'paused',
            }),
          )
        } else {
          // Legacy full_exam deferred grading: advance to next question cleanly
          setStatusToast(t('study.runner.recorded'))
          window.setTimeout(() => setStatusToast(null), 1600)
          await refetchSession()
        }
      }
    } catch (err) {
      setActionError(localizedErrorMessage(err, asApiErrorTranslator(t)))
    }
  }

  // Summary entries built from finishResult + local feedback
  const summaryEntries = useMemo<SessionReviewEntry[]>(() => {
    if (!finishResult) return []
    const revealed = finishResult.revealed_questions ?? []
    const gradedList = finishResult.graded ?? []
    if (gradedList.length > 0) {
      const entries: SessionReviewEntry[] = []
      for (const g of gradedList) {
        const question =
          revealed[g.record.index] ??
          feedbackByIndex[g.record.index]?.question ??
          (isFullListMode ? allQuestions[g.record.index] : undefined)
        if (!question) continue
        entries.push({
          index: g.record.index,
          question,
          submission: g.record.submission,
          confidence: g.record.confidence,
          errorTags: [],
          grading: g.outcome,
        })
      }
      return entries
    }
    return Object.entries(feedbackByIndex)
      .map(([idxStr, fb]) => ({
        index: Number(idxStr),
        question: fb.question,
        submission: fb.submission,
        confidence: mapConfidence5ToCore(confidence5).confidence,
        errorTags: [],
        grading: fb.grading,
      }))
      .sort((a, b) => a.index - b.index)
  }, [finishResult, isFullListMode, allQuestions, feedbackByIndex, confidence5])

  if (isLoading) {
    return (
      <div className="flex flex-1 items-center justify-center text-sm text-ink-muted">
        {t('common.loading')}
      </div>
    )
  }

  if (sessionError || !snapshot) {
    return (
      <div className="p-6">
        <Notice tone="bad">
          {localizedErrorMessage(sessionError, asApiErrorTranslator(t))}
        </Notice>
        <button
          type="button"
          onClick={() =>
            openTab({ id: 'study', kind: 'study', path: '/study', title: t('workspace.tabs.study') })
          }
          className="rf-btn rf-btn-quiet mt-4"
        >
          {t('study.runner.summary.backToStudy')}
        </button>
      </div>
    )
  }

  if (finishResult) {
    return (
      <div className="rf-pane-scroll flex-1 overflow-y-auto">
        <StudySummary
          score={finishResult.score}
          attemptsWritten={finishResult.attempts_written}
          entries={summaryEntries}
          onOpenAnchor={setActiveAnchorId}
        />
        <AnchorDrawer anchorId={activeAnchorId} onClose={() => setActiveAnchorId(null)} />
      </div>
    )
  }

  // Breadcrumb & Tags matching Sketch 1: "XX科目 / XX年 / 第XX題" + "#標籤"
  const breadcrumbParts: string[] = []
  if (currentUnit) {
    breadcrumbParts.push(currentUnit.subject)
    if (currentUnit.examYear) breadcrumbParts.push(`${currentUnit.examYear}`)
    else if (currentUnit.examTitle) breadcrumbParts.push(currentUnit.examTitle)

    const nums = currentUnit.items.map((item) => item.question.question_no ?? item.sessionIndex + 1)
    if (nums.length > 1) {
      breadcrumbParts.push(
        t('workspace.sidebar.questionRange', { start: nums[0], end: nums[nums.length - 1] }),
      )
    } else if (nums.length === 1) {
      breadcrumbParts.push(t('workspace.sidebar.questionNumber', { no: nums[0] }))
    }
  }

  const timerWarning =
    (perQuestionLimitSecs !== null && !currentUnitFullyGraded && questionRemainingSecs <= 5) ||
    (totalExamLimitSecs !== null && totalRemainingSecs <= 60)

  const unitDone =
    Boolean(currentUnit) &&
    !isFullExam &&
    (legacyReviewing !== null || currentUnitFullyGraded)

  function submitOnEnter(event: ReactKeyboardEvent<HTMLInputElement>) {
    // An input method uses Enter to pick a candidate.
    if (event.key !== 'Enter' || event.nativeEvent.isComposing) return
    event.preventDefault()
    if (submittableItems.length > 0 && !submitMutation.isPending) void handleSubmitCurrentUnit()
  }

  const hasPrevUnit = isFullListMode && clampedUnitIdx > 0
  const hasNextUnit = isFullListMode
    ? clampedUnitIdx < units.length - 1
    : Boolean(
        legacyReviewing &&
          legacyReviewing.nextState.status !== 'submitted' &&
          legacyReviewing.nextState.status !== 'expired',
      )

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden bg-surface">
      <RightSidebarSlot>
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="flex shrink-0 items-baseline justify-between gap-2 px-5 pt-4 pb-2">
            <h2 className="text-sm font-semibold text-ink">{t('workspace.sidebar.questionList')}</h2>
            <span className="text-sm text-ink-muted tabular-nums">
              {t('workspace.sidebar.answeredCount', {
                answered: answeredCount,
                total: totalQuestionCount,
              })}
            </span>
          </div>

          <nav
            className="rf-pane-scroll flex-1 space-y-5 overflow-y-auto px-3 pb-6"
            aria-label={t('workspace.sidebar.questionList')}
          >
            {sidebarBuckets.map((subjectBucket) => (
              <div key={subjectBucket.subject}>
                <div className="px-2 pb-1 text-sm font-semibold text-ink">
                  {subjectBucket.subject}
                </div>
                {subjectBucket.exams.map((examBucket) => (
                  <div key={examBucket.key} className="pb-2">
                    <div className="px-2 py-1 text-xs text-ink-muted">{examBucket.label}</div>
                    <ul>
                      {examBucket.units.map((unit) => {
                        const isActive = unit.unitIndex === clampedUnitIdx
                        const nums = unit.items.map(
                          (item) => item.question.question_no ?? item.sessionIndex + 1,
                        )
                        const label =
                          nums.length > 1
                            ? t('workspace.sidebar.questionRange', {
                                start: nums[0],
                                end: nums[nums.length - 1],
                              })
                            : t('workspace.sidebar.questionNumber', { no: nums[0] ?? 1 })

                        const unitFeedbacks = unit.items
                          .map((item) => feedbackByIndex[item.sessionIndex])
                          .filter(Boolean)
                        const allAnswered = unitFeedbacks.length === unit.items.length
                        const anyWrong = unitFeedbacks.some(
                          (fb) => fb.grading && !fb.grading.voided && !fb.grading.is_correct,
                        )
                        const allCorrect =
                          allAnswered &&
                          unitFeedbacks.every(
                            (fb) => fb.grading && (fb.grading.is_correct || fb.grading.voided),
                          )
                        const state: keyof typeof UNIT_STATES = allCorrect
                          ? 'correct'
                          : anyWrong
                            ? 'wrong'
                            : unitFeedbacks.length > 0
                              ? 'answered'
                              : 'open'
                        const { icon: StateIcon, className: stateClass } = UNIT_STATES[state]

                        return (
                          <li key={unit.unitId}>
                            <button
                              type="button"
                              aria-current={isActive ? 'step' : undefined}
                              onClick={() => {
                                setMobileRightOpen(false)
                                void navigateToUnit(unit.unitIndex)
                              }}
                              className={`flex min-h-10 w-full items-center gap-2.5 rounded-block px-2 text-left text-sm transition-colors ${
                                isActive
                                  ? 'bg-accent-soft font-semibold text-accent'
                                  : 'text-ink hover:bg-subtle'
                              }`}
                            >
                              <StateIcon
                                className={`h-4 w-4 shrink-0 ${stateClass}`}
                                aria-hidden="true"
                              />
                              <span className="min-w-0 flex-1 truncate">{label}</span>
                              <span className="sr-only">
                                {t(`study.runner.unitState.${state}`)}
                              </span>
                            </button>
                          </li>
                        )
                      })}
                    </ul>
                  </div>
                ))}
              </div>
            ))}
          </nav>
        </div>
      </RightSidebarSlot>

      <header className="shrink-0 border-b border-border bg-surface px-5 py-2 sm:px-8">
        <div className="mx-auto flex max-w-3xl items-center justify-between gap-3">
          <div className="min-w-0">
            <h1 className="truncate text-sm font-semibold text-ink">
              {breadcrumbParts.join(' / ')}
            </h1>
            <p className="text-xs text-ink-muted tabular-nums">
              {t('workspace.sidebar.answeredCount', {
                answered: answeredCount,
                total: totalQuestionCount,
              })}
            </p>
          </div>

          <div className="flex shrink-0 items-center gap-1.5">
            {perQuestionLimitSecs !== null && (
              <Countdown secs={questionRemainingSecs} warning={timerWarning} />
            )}
            {totalExamLimitSecs !== null && (
              <Countdown secs={totalRemainingSecs} warning={timerWarning} />
            )}
            {(sessionState?.status === 'in_progress' || isPaused) && (
              <button
                type="button"
                onClick={() => {
                  setConfirmingFinish(false)
                  if (isPaused) resumeMutation.mutate()
                  else pauseMutation.mutate()
                }}
                disabled={pauseMutation.isPending || resumeMutation.isPending}
                aria-label={isPaused ? t('study.runner.resume') : t('study.runner.pause')}
                title={isPaused ? t('study.runner.resume') : t('study.runner.pause')}
                className="rf-icon-btn"
              >
                {isPaused ? <Play className="h-4 w-4" /> : <Pause className="h-4 w-4" />}
              </button>
            )}
            <button
              ref={headerFinishRef}
              type="button"
              onClick={requestFinish}
              disabled={finishMutation.isPending}
              className="rf-btn rf-btn-quiet rf-btn-sm"
            >
              {t('study.runner.finish')}
            </button>
          </div>
        </div>
      </header>

      {/* Scrollable Middle Question Stage (Whole QuestionGroup in One View!) */}
      <div ref={scrollContainerRef} className="rf-pane-scroll flex-1 overflow-y-auto px-5 py-6 sm:px-8">
        <div className="mx-auto max-w-3xl space-y-6">
          {isFullExam && <Notice tone="info">{t('study.runner.deferredBanner')}</Notice>}

          {visibilityPausedNotice && (
            <Notice
              tone="warn"
              action={
                <button
                  type="button"
                  onClick={() => setVisibilityPausedNotice(false)}
                  className="rf-btn rf-btn-quiet"
                >
                  {t('common.close')}
                </button>
              }
            >
              {t('study.runner.pausedVisibility')}
            </Notice>
          )}

          {statusToast && <Notice tone="ok">{statusToast}</Notice>}
          {actionError && <Notice tone="bad">{actionError}</Notice>}

          {isPaused ? (
            <SessionGate
              title={t('study.runner.pausedTitle')}
              description={t('study.runner.pausedManual')}
              action={t('study.runner.resume')}
              disabled={resumeMutation.isPending}
              onAction={() => resumeMutation.mutate()}
            />
          ) : isExpired ? (
            <SessionGate
              title={t('study.runner.expiredTitle')}
              description={t('study.runner.expiredDesc')}
              action={t('study.runner.finish')}
              disabled={finishMutation.isPending}
              onAction={() => void handleFinish()}
            />
          ) : !legacyReviewing && isSubmitted ? (
            <SessionGate
              title={t('study.runner.recorded')}
              action={t('study.runner.finish')}
              disabled={finishMutation.isPending}
              onAction={() => void handleFinish()}
            />
          ) : currentUnit ? (
            <div className="space-y-8">
              {currentUnit.group && (
                <section className="rounded-block bg-canvas p-5">
                  <h2 className="mb-2 text-sm font-semibold text-ink">
                    {currentUnit.group.title ??
                      t('workspace.sidebar.questionGroupBadge', {
                        count: currentUnit.items.length,
                      })}
                  </h2>
                  <div className="space-y-3">
                    {currentUnit.group.shared_stem_blocks.map((block, bIdx) => (
                      <BlockRenderer
                        key={`${currentUnit.group!.id}-shared-${bIdx}`}
                        block={block}
                      />
                    ))}
                  </div>
                </section>
              )}

              {/* All Questions belonging to this Unit (1 for standalone, N for QuestionGroup) */}
              {currentUnit.items.map(({ sessionIndex, question }) => {
                const draft = draftsByIndex[sessionIndex] ?? EMPTY_DRAFT
                const fb = feedbackByIndex[sessionIndex]
                const activeQ = fb?.question ?? question
                const locked = Boolean(fb?.grading) && !isFullExam

                const { media, rest: restBlocks } = stemMedia(activeQ)
                const showCanvas = Boolean(
                  media &&
                    (activeQ.question_type === 'pin_locate' ||
                      activeQ.question_type === 'pin_identify' ||
                      activeQ.question_type === 'image_qa'),
                )
                const nonCanvasBlocks = showCanvas ? restBlocks : activeQ.stem_blocks

                const requiredPinNos = answerPinNos(activeQ)
                const nextUnplacedPinNo =
                  activeQ.question_type === 'pin_locate'
                    ? nextPinNo(draft.pinClicks, requiredPinNos, draft.selectedPinNo)
                    : null

                const acceptedKeys = new Set<string>([
                  ...(activeQ.answer ?? []),
                  ...(activeQ.grading_mode === 'any_accepted'
                    ? (activeQ.accepted_answers ?? []).flat()
                    : []),
                ])

                return (
                  <article
                    key={`${activeQ.id}-${sessionIndex}`}
                    className="space-y-5 border-border [article+&]:border-t [article+&]:pt-8"
                  >
                    <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
                      <h2 className="text-base font-semibold text-ink">
                        {t('workspace.sidebar.questionNumber', {
                          no: activeQ.question_no ?? sessionIndex + 1,
                        })}
                      </h2>
                      <PillRow>
                        <Pill tone="info">
                          {t(`study.runner.questionTypes.${activeQ.question_type}`)}
                        </Pill>
                        {activeQ.grading_mode === 'any_accepted' && (
                          <Pill tone="warn">{t('study.runner.grading.anyAccepted')}</Pill>
                        )}
                        {activeQ.grading_mode === 'voided' && (
                          <Pill tone="bad">{t('study.runner.grading.voided')}</Pill>
                        )}
                      </PillRow>
                    </div>

                    {/* Stem Blocks */}
                    <div className="space-y-3 text-base leading-relaxed text-ink">
                      {nonCanvasBlocks.map((block, bIdx) => (
                        <BlockRenderer
                          key={`${activeQ.id}-stem-${bIdx}`}
                          block={block}
                          hidePinTerms={!fb?.grading}
                          hidePins={activeQ.question_type === 'pin_locate' && !fb?.grading}
                        />
                      ))}
                    </div>

                    {/* Practical / Image Canvas */}
                    {showCanvas && media && (
                      <PracticalCanvas
                        resourceId={media.resourceId}
                        overlayResourceId={media.overlayResourceId}
                        pins={media.pins}
                        mode={
                          activeQ.question_type === 'pin_locate'
                            ? 'locate'
                            : activeQ.question_type === 'pin_identify'
                              ? 'identify'
                              : 'view'
                        }
                        placedClicks={draft.pinClicks}
                        activePinNo={nextUnplacedPinNo}
                        targetNos={requiredPinNos}
                        revealPins={Boolean(fb?.grading)}
                        onPlacePin={(point: NormalizedPoint) => {
                          if (locked || nextUnplacedPinNo === null) return
                          updateDraft(sessionIndex, (prev) => ({
                            ...prev,
                            pinClicks: placePin(
                              prev.pinClicks,
                              requiredPinNos,
                              prev.selectedPinNo,
                              point,
                            ),
                            selectedPinNo: null,
                          }))
                        }}
                      />
                    )}

                    {activeQ.options.length > 0 &&
                      (activeQ.question_type === 'single_choice' ||
                        activeQ.question_type === 'multiple_choice') && (
                        <div
                          role="group"
                          aria-label={t(`study.runner.questionTypes.${activeQ.question_type}`)}
                          className="space-y-2"
                        >
                          {activeQ.options.map((opt) => {
                            const isSelected = draft.selectedKeys.includes(opt.key)
                            const hasGrading = Boolean(fb?.grading)
                            const isCorrectOpt = hasGrading && acceptedKeys.has(opt.key)
                            const isWrongSelected =
                              hasGrading &&
                              isSelected &&
                              !fb?.grading?.voided &&
                              acceptedKeys.size > 0 &&
                              !acceptedKeys.has(opt.key)

                            let boxClass = 'border-border bg-surface'
                            let keyClass = 'border-control text-ink-muted'
                            if (isCorrectOpt) {
                              boxClass = 'border-ok bg-ok-soft'
                              keyClass = 'border-ok bg-ok text-surface'
                            } else if (isWrongSelected) {
                              boxClass = 'border-bad bg-bad-soft'
                              keyClass = 'border-bad bg-bad text-surface'
                            } else if (isSelected) {
                              boxClass = 'border-accent bg-accent-soft'
                              keyClass = 'border-accent bg-accent text-on-accent'
                            } else if (!hasGrading) {
                              boxClass = 'border-border bg-surface hover:border-control hover:bg-canvas'
                            }

                            const verdict = isCorrectOpt
                              ? t(
                                  isSelected
                                    ? 'study.runner.grading.yourCorrect'
                                    : 'study.runner.grading.correctOption',
                                )
                              : hasGrading && isSelected
                                ? t('study.runner.grading.yourOption')
                                : null

                            return (
                              <div
                                key={opt.key}
                                className={`rounded-block border transition-colors ${boxClass}`}
                              >
                                <button
                                  type="button"
                                  disabled={locked}
                                  aria-pressed={isSelected}
                                  onClick={() => {
                                    updateDraft(sessionIndex, (prev) => {
                                      if (activeQ.question_type === 'single_choice') {
                                        return { ...prev, selectedKeys: [opt.key] }
                                      }
                                      const exists = prev.selectedKeys.includes(opt.key)
                                      return {
                                        ...prev,
                                        selectedKeys: exists
                                          ? prev.selectedKeys.filter((k) => k !== opt.key)
                                          : [...prev.selectedKeys, opt.key].sort(),
                                      }
                                    })
                                  }}
                                  className="flex min-h-13 w-full items-start gap-3 rounded-block px-4 py-3 text-left disabled:cursor-default"
                                >
                                  <span
                                    className={`flex h-7 w-7 shrink-0 items-center justify-center rounded-full border text-sm font-semibold ${keyClass}`}
                                  >
                                    {opt.key}
                                  </span>
                                  <span className="min-w-0 flex-1 pt-0.5 text-base leading-relaxed text-ink">
                                    {opt.content}
                                  </span>
                                  {verdict && (
                                    <Pill
                                      tone={isCorrectOpt ? 'ok' : isWrongSelected ? 'bad' : 'neutral'}
                                      className="mt-0.5"
                                    >
                                      {verdict}
                                    </Pill>
                                  )}
                                </button>

                                {hasGrading &&
                                  (opt.explanation || opt.linked_card_ids.length > 0) && (
                                    <div className="px-4 pb-3 pl-14">
                                      {opt.explanation && (
                                        <p className="text-sm leading-relaxed text-ink">
                                          {opt.explanation}
                                        </p>
                                      )}
                                      {opt.linked_card_ids.length > 0 && (
                                        <OptionLinkedCards
                                          cardIds={opt.linked_card_ids}
                                          onOpenAnchor={setActiveAnchorId}
                                        />
                                      )}
                                    </div>
                                  )}
                              </div>
                            )
                          })}
                        </div>
                      )}

                    {/* Pin Locate Status Bar */}
                    {activeQ.question_type === 'pin_locate' && !locked && (
                      <div className="flex flex-wrap items-center justify-between gap-2 rounded-block bg-canvas px-4 py-3 text-sm text-ink">
                        <span>
                          {draft.pinClicks.length >= requiredPinNos.length
                            ? t('study.runner.pinLocateAllPlaced')
                            : t('study.runner.pinLocatePrompt', { no: nextUnplacedPinNo ?? 1 })}
                        </span>
                        {requiredPinNos.length > 1 && (
                          <div className="flex flex-wrap gap-1.5">
                            {requiredPinNos.map((no) => (
                              <button
                                key={no}
                                type="button"
                                aria-label={t('study.runner.pinLocateTarget', { no })}
                                aria-pressed={nextUnplacedPinNo === no}
                                onClick={() =>
                                  updateDraft(sessionIndex, (prev) => ({
                                    ...prev,
                                    selectedPinNo: no,
                                  }))
                                }
                                className={`flex h-11 min-w-11 items-center justify-center rounded-control border px-2 text-sm font-semibold tabular-nums ${
                                  nextUnplacedPinNo === no
                                    ? 'border-accent bg-accent-soft text-accent'
                                    : draft.pinClicks.some((c) => c.no === no)
                                      ? 'border-border bg-subtle text-ink'
                                      : 'border-border bg-surface text-ink-muted'
                                }`}
                              >
                                {no}
                              </button>
                            ))}
                          </div>
                        )}
                        {draft.pinClicks.length > 0 && (
                          <button
                            type="button"
                            onClick={() =>
                              updateDraft(sessionIndex, (prev) => ({
                                ...prev,
                                pinClicks: [],
                                selectedPinNo: null,
                              }))
                            }
                            className="rf-btn rf-btn-ghost"
                          >
                            {t('study.runner.pinClear')}
                          </button>
                        )}
                      </div>
                    )}

                    {activeQ.question_type === 'pin_identify' && requiredPinNos.length > 1 && (
                      <div className="grid gap-3 sm:grid-cols-2">
                        {requiredPinNos.map((no) => (
                          <label key={no} className="flex flex-col gap-1.5 text-sm text-ink">
                            <span>{t('study.runner.pinIdentifyNo', { no })}</span>
                            <input
                              type="text"
                              disabled={locked}
                              value={draft.pinTerms[no] ?? ''}
                              onChange={(e) =>
                                updateDraft(sessionIndex, (prev) => ({
                                  ...prev,
                                  pinTerms: { ...prev.pinTerms, [no]: e.target.value },
                                }))
                              }
                              onKeyDown={submitOnEnter}
                              className="rf-field text-base"
                            />
                          </label>
                        ))}
                      </div>
                    )}

                    {/* Free-text Input */}
                    {(activeQ.question_type === 'short_answer' ||
                      activeQ.question_type === 'vocab' ||
                      activeQ.question_type === 'image_qa' ||
                      activeQ.question_type === 'image_occlusion' ||
                      (activeQ.question_type === 'pin_identify' &&
                        requiredPinNos.length <= 1)) && (
                      <label className="flex flex-col gap-1.5">
                        <span className="block text-sm text-ink">
                          {activeQ.question_type === 'pin_identify'
                            ? t('study.runner.pinIdentifyPrompt')
                            : t('study.runner.answerLabel')}
                        </span>
                        <input
                          type="text"
                          disabled={locked}
                          value={draft.textAnswer}
                          onChange={(e) =>
                            updateDraft(sessionIndex, (prev) => ({
                              ...prev,
                              textAnswer: e.target.value,
                            }))
                          }
                          onKeyDown={submitOnEnter}
                          className="rf-field text-base"
                        />
                      </label>
                    )}

                    {fb?.grading && (
                      <div
                        role="status"
                        className={`space-y-3 rounded-block p-5 ${
                          fb.grading.voided
                            ? 'bg-subtle'
                            : fb.grading.is_correct
                              ? 'bg-ok-soft'
                              : 'bg-bad-soft'
                        }`}
                      >
                        <div
                          className={`flex items-center gap-2 text-base font-semibold ${
                            fb.grading.voided
                              ? 'text-ink'
                              : fb.grading.is_correct
                                ? 'text-ok'
                                : 'text-bad'
                          }`}
                        >
                          {fb.grading.voided ? (
                            <Info className="h-5 w-5" />
                          ) : fb.grading.is_correct ? (
                            <CheckCircle2 className="h-5 w-5" />
                          ) : (
                            <XCircle className="h-5 w-5" />
                          )}
                          {fb.timedOut
                            ? t('study.runner.grading.timedOut')
                            : fb.grading.voided
                              ? t('study.runner.grading.voided')
                              : fb.grading.is_correct
                                ? t('study.runner.grading.correct')
                                : t('study.runner.grading.incorrect')}
                        </div>

                        <dl className="grid empty:hidden grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-sm">
                          {activeQ.answer && activeQ.answer.length > 0 && (
                            <>
                              <dt className="text-ink-muted">
                                {t('study.runner.grading.officialAnswer')}
                              </dt>
                              <dd className="font-medium text-ink">
                                {activeQ.answer.join(t('common.listSeparator'))}
                              </dd>
                            </>
                          )}
                          {activeQ.answer_basis && (
                            <>
                              <dt className="text-ink-muted">
                                {t('study.runner.grading.answerBasis')}
                              </dt>
                              <dd className="text-ink">{activeQ.answer_basis}</dd>
                            </>
                          )}
                        </dl>

                        {activeQ.explanation_blocks && activeQ.explanation_blocks.length > 0 && (
                          <div className="space-y-3">
                            <h3 className="text-sm font-semibold text-ink">
                              {t('study.runner.grading.explanation')}
                            </h3>
                            {activeQ.explanation_blocks.map((block, eIdx) => (
                              <BlockRenderer key={eIdx} block={block} />
                            ))}
                          </div>
                        )}

                        {activeQ.anchor_ids.length > 0 && (
                          <div className="flex flex-wrap gap-2">
                            {activeQ.anchor_ids.map((aid, aIdx) => (
                              <button
                                key={aid}
                                type="button"
                                onClick={() => setActiveAnchorId(aid)}
                                className="rf-btn rf-btn-quiet rf-btn-sm"
                              >
                                <FileSearch className="h-4 w-4" />
                                {activeQ.anchor_ids.length > 1
                                  ? t('reading.sourceAnchorNo', { no: aIdx + 1 })
                                  : t('reading.sourceAnchor')}
                              </button>
                            ))}
                          </div>
                        )}
                      </div>
                    )}

                    {/* The reading page prints the answer, so it opens only here:
                        once this question was submitted and graded. */}
                    {canReviewQuestion(fb) && (
                      <div className="flex flex-wrap gap-2">
                        <a
                          href={questionPagePath(activeQ.id)}
                          target="_blank"
                          rel="noreferrer"
                          title={t('study.runner.openQuestionPageHint')}
                          className="rf-btn rf-btn-quiet rf-btn-sm"
                        >
                          <ExternalLink className="h-4 w-4" aria-hidden="true" />
                          {t('study.runner.openQuestionPage')}
                        </a>
                      </div>
                    )}
                  </article>
                )
              })}
            </div>
          ) : null}
        </div>
      </div>

      <footer className="pb-safe shrink-0 border-t border-border bg-surface px-4 pt-3 sm:px-6">
        <div className="mx-auto max-w-3xl space-y-3">
          {confirmingFinish ? (
            <div
              role="alertdialog"
              aria-label={t('study.runner.finish')}
              className="flex flex-wrap items-center justify-between gap-3"
            >
              <p className="text-sm text-ink">
                {t('study.runner.finishUnanswered', { count: unansweredCount })}
              </p>
              <div className="flex flex-wrap gap-2">
                <button
                  type="button"
                  autoFocus
                  onClick={() => setConfirmingFinish(false)}
                  className="rf-btn rf-btn-quiet"
                >
                  {t('study.runner.keepAnswering')}
                </button>
                <button
                  type="button"
                  disabled={finishMutation.isPending}
                  onClick={() => void handleFinish()}
                  className="rf-btn rf-btn-primary"
                >
                  {t('study.runner.finish')}
                </button>
              </div>
            </div>
          ) : (
            <>
              {autoAdvanceArmed && (
                <p role="status" className="text-center text-sm text-ink-muted">
                  {t('study.runner.autoAdvancing')}
                </p>
              )}

              {!unitDone && (
                <div
                  className="rf-segments flex w-full"
                  role="group"
                  aria-label={t('study.runner.confidence')}
                >
                  {CONFIDENCE_LEVELS_5.map((level) => (
                    <button
                      key={level}
                      type="button"
                      aria-pressed={confidence5 === level}
                      onClick={() => setConfidence5(level)}
                      className="flex-1 justify-center px-1"
                    >
                      {t(`workspace.confidence5.${level}`)}
                    </button>
                  ))}
                </div>
              )}

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  disabled={!hasPrevUnit}
                  onClick={() => void navigateToUnit(clampedUnitIdx - 1)}
                  aria-label={t('workspace.sidebar.prevQuestion')}
                  title={t('workspace.sidebar.prevQuestion')}
                  className="rf-icon-btn"
                >
                  <ChevronLeft className="h-5 w-5" />
                </button>

                {unitDone ? (
                  hasNextUnit ? (
                    <button
                      ref={nextButtonRef}
                      type="button"
                      onClick={() => void handleNextUnit()}
                      className="rf-btn rf-btn-primary flex-1"
                    >
                      {t('workspace.sidebar.nextQuestion')}
                    </button>
                  ) : (
                    <button
                      ref={finishButtonRef}
                      type="button"
                      disabled={finishMutation.isPending}
                      onClick={requestFinish}
                      className="rf-btn rf-btn-primary flex-1"
                    >
                      {t('study.runner.finish')}
                    </button>
                  )
                ) : (
                  <button
                    type="button"
                    disabled={submittableItems.length === 0 || submitMutation.isPending}
                    onClick={() => void handleSubmitCurrentUnit()}
                    className="rf-btn rf-btn-primary flex-1"
                  >
                    {currentUnit && currentUnit.items.length > 1
                      ? t('workspace.sidebar.submitGroup')
                      : t('study.runner.submitAnswer')}
                  </button>
                )}

                <button
                  type="button"
                  disabled={!hasNextUnit}
                  onClick={() => void handleNextUnit()}
                  aria-label={t('workspace.sidebar.nextQuestion')}
                  title={t('workspace.sidebar.nextQuestion')}
                  className="rf-icon-btn"
                >
                  <ChevronRight className="h-5 w-5" />
                </button>
              </div>
            </>
          )}
        </div>
      </footer>

      <AnchorDrawer anchorId={activeAnchorId} onClose={() => setActiveAnchorId(null)} />
    </div>
  )
}

function Countdown({ secs, warning }: { secs: number; warning: boolean }) {
  return (
    <span
      role="timer"
      className={`inline-flex items-center gap-1.5 px-1.5 text-base font-semibold tabular-nums ${
        warning ? 'text-bad' : 'text-ink'
      }`}
    >
      {warning ? (
        <AlertTriangle className="h-4 w-4" aria-hidden="true" />
      ) : (
        <Clock className="h-4 w-4" aria-hidden="true" />
      )}
      {formatTimer(secs)}
    </span>
  )
}

/** Stands in for the question while the session cannot be answered. */
function SessionGate({
  title,
  description,
  action,
  disabled,
  onAction,
}: {
  title: string
  description?: string
  action: string
  disabled: boolean
  onAction: () => void
}) {
  return (
    <section className="rounded-block bg-canvas p-6">
      <h2 className="text-lg font-semibold text-ink">{title}</h2>
      {description && <p className="mt-1 max-w-[60ch] text-sm text-ink-muted">{description}</p>}
      <button
        type="button"
        disabled={disabled}
        onClick={onAction}
        className="rf-btn rf-btn-primary mt-4"
      >
        {action}
      </button>
    </section>
  )
}
