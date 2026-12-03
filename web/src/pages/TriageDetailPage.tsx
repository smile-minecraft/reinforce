import { Check, ChevronLeft, ChevronRight, FileText, XCircle } from 'lucide-react'
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from 'react'
import { useTranslation } from 'react-i18next'
import { useNavigate, useParams } from 'react-router'
import { ApiError, extractValidationReport } from '../api/client'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import {
  useApproveProposal,
  useProposal,
  useProposals,
  useRejectProposal,
} from '../api/hooks/useProposals'
import type { ValidationReport } from '../api/types'
import { EmptyState, ErrorNotice, Notice } from '../components/Notice'
import {
  formatShortTimestamp,
  getOperationValidationErrors,
  getProposalSummaryTitle,
} from '../triage/proposalHelpers.ts'
import { RejectModal } from '../triage/RejectModal.tsx'
import { ValidationBanner } from '../triage/ValidationBanner.tsx'
import { getVisibleOpCounts, getVisibleProposalOperations } from '../workspace/workbenchModel.ts'

const SWIPE_COMMIT_PX = 110

function isInteractiveTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  const tag = target.tagName
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || tag === 'BUTTON' || tag === 'A') {
    return true
  }
  if (target.isContentEditable) return true
  return Boolean(target.closest('input, textarea, select, button, a, [contenteditable="true"]'))
}

/** Reviewing is a state change only; content lives on the proposal's draft page. */
function TriageDetailWorkspace({
  id,
  promoteVerified,
  onPromoteVerifiedChange,
  toast,
  onToast,
}: {
  id: string | undefined
  promoteVerified: boolean
  onPromoteVerifiedChange: (next: boolean) => void
  toast: string | null
  onToast: (message: string) => void
}) {
  const { t } = useTranslation()
  const navigate = useNavigate()

  const { data: authStatus } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(authStatus?.authenticated))
  const canReview = authStatus?.auth_mode !== 'invite' || Boolean(session?.can_review)

  const { data: proposal, isLoading, error, refetch } = useProposal(id)
  const { data: pendingList = [] } = useProposals('pending')

  const approveMutation = useApproveProposal()
  const rejectMutation = useRejectProposal()

  const [rejectOpen, setRejectOpen] = useState(false)
  const [validationReport, setValidationReport] = useState<ValidationReport | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [swipeDx, setSwipeDx] = useState(0)
  const swipeRef = useRef<{
    pointerId: number
    startX: number
    startY: number
    locked: 'none' | 'horizontal' | 'vertical'
  } | null>(null)

  const operations = useMemo(
    () => (proposal ? getVisibleProposalOperations(proposal) : []),
    [proposal],
  )
  const opCounts = useMemo(() => (proposal ? getVisibleOpCounts(proposal) : []), [proposal])

  const pendingIndex = useMemo(
    () => pendingList.findIndex((item) => item.id === id),
    [pendingList, id],
  )

  const prevPendingId = pendingIndex > 0 ? pendingList[pendingIndex - 1].id : null
  const nextPendingId = useMemo(() => {
    if (pendingList.length === 0) return null
    if (pendingIndex >= 0) {
      if (pendingIndex + 1 < pendingList.length) return pendingList[pendingIndex + 1].id
      if (pendingIndex - 1 >= 0) return pendingList[pendingIndex - 1].id
      return null
    }
    const other = pendingList.find((item) => item.id !== id)
    return other?.id ?? null
  }, [pendingList, pendingIndex, id])

  const isPendingProposal = proposal?.status === 'pending'
  const isBusy = approveMutation.isPending || rejectMutation.isPending
  const draftPath = proposal ? `/drafts/${encodeURIComponent(proposal.id)}` : null

  const advanceAfterDecision = useCallback(
    (message: string) => {
      if (nextPendingId) {
        onToast(message)
        void navigate(`/triage/${encodeURIComponent(nextPendingId)}`, { replace: true })
      } else {
        void navigate('/triage', {
          replace: true,
          state: { notice: t('triage.allCaughtUp') },
        })
      }
    },
    [navigate, nextPendingId, onToast, t],
  )

  const handleApprove = useCallback(async () => {
    if (!proposal || !canReview || !isPendingProposal || isBusy) return
    setActionError(null)
    setValidationReport(null)
    try {
      await approveMutation.mutateAsync({ id: proposal.id, promoteVerified })
      advanceAfterDecision(t('triage.approvedToast'))
    } catch (err) {
      const report = extractValidationReport(err)
      if (report) {
        setValidationReport(report)
      } else {
        setActionError(err instanceof Error ? err.message : t('common.errorGeneric'))
      }
    }
  }, [advanceAfterDecision, approveMutation, canReview, isBusy, isPendingProposal, promoteVerified, proposal, t])

  const handleRejectConfirm = useCallback(
    async (reviewNote: string) => {
      if (!proposal || !canReview || !isPendingProposal || isBusy) return
      setActionError(null)
      try {
        await rejectMutation.mutateAsync({ id: proposal.id, reviewNote })
        setRejectOpen(false)
        advanceAfterDecision(t('triage.rejectedToast'))
      } catch (err) {
        setActionError(err instanceof Error ? err.message : t('common.errorGeneric'))
      }
    },
    [advanceAfterDecision, canReview, isBusy, isPendingProposal, proposal, rejectMutation, t],
  )

  useEffect(() => {
    if (!canReview || !isPendingProposal || rejectOpen) return
    function onKeyDown(event: KeyboardEvent) {
      if (event.code !== 'Space' && event.key !== ' ') return
      if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return
      if (isInteractiveTarget(event.target)) return
      event.preventDefault()
      void handleApprove()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [canReview, handleApprove, isPendingProposal, rejectOpen])

  function handleSwipePointerDown(event: ReactPointerEvent<HTMLDivElement>) {
    if (!canReview || !isPendingProposal || isBusy || rejectOpen) return
    const target = event.target as HTMLElement | null
    if (target?.closest('[data-no-swipe="true"], .rf-table-wrap, input, textarea, select, button, a')) {
      return
    }
    swipeRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      locked: 'none',
    }
  }

  function handleSwipePointerMove(event: ReactPointerEvent<HTMLDivElement>) {
    const state = swipeRef.current
    if (!state || state.pointerId !== event.pointerId) return
    const dx = event.clientX - state.startX
    const dy = event.clientY - state.startY
    if (state.locked === 'none') {
      if (Math.abs(dx) > 22 && Math.abs(dx) > Math.abs(dy) * 1.5) {
        state.locked = 'horizontal'
      } else if (Math.abs(dy) > 16) {
        return
      } else {
        return
      }
    }
    if (state.locked === 'horizontal') {
      setSwipeDx(Math.max(-160, Math.min(160, dx)))
    }
  }

  function handleSwipePointerEnd(event: ReactPointerEvent<HTMLDivElement>) {
    const state = swipeRef.current
    if (!state || state.pointerId !== event.pointerId) return
    const dx = state.locked === 'horizontal' ? event.clientX - state.startX : 0
    swipeRef.current = null
    setSwipeDx(0)
    if (dx >= SWIPE_COMMIT_PX) {
      void handleApprove()
    } else if (dx <= -SWIPE_COMMIT_PX) {
      setRejectOpen(true)
    }
  }

  function openDraft(opIndex?: number) {
    if (!draftPath) return
    void navigate(opIndex === undefined ? draftPath : `${draftPath}#draft-op-${opIndex}`)
  }

  if (error instanceof ApiError && error.status === 403) {
    return (
      <div className="mx-auto max-w-3xl px-4 py-10 sm:px-6">
        <div className="rounded-xl border border-warn/40 bg-warn-soft p-6 text-center">
          <h1 className="text-base font-semibold text-ink">{t('triage.ownerOnlyTitle')}</h1>
          <p className="mt-1 text-sm text-ink-muted">{t('triage.ownerOnlyDesc')}</p>
        </div>
      </div>
    )
  }

  if (isLoading) {
    return <div className="py-16 text-center text-sm text-ink-muted">{t('common.loading')}</div>
  }

  if (error || !proposal) {
    return (
      <div className="mx-auto w-full max-w-3xl px-4 py-10 sm:px-6">
        <ErrorNotice error={error} onRetry={() => void refetch()} backTo="/triage" />
      </div>
    )
  }

  const queueActions = pendingList.length > 1 && (
    <div className="flex shrink-0 items-center">
      <button
        type="button"
        disabled={!prevPendingId}
        onClick={() => prevPendingId && void navigate(`/triage/${encodeURIComponent(prevPendingId)}`)}
        aria-label={t('triage.prevProposal')}
        className="rf-icon-btn"
      >
        <ChevronLeft className="h-5 w-5" />
      </button>
      {pendingIndex >= 0 && (
        <span className="text-sm text-ink-muted tabular-nums">
          <span className="sr-only">
            {t('triage.queueProgress', { current: pendingIndex + 1, total: pendingList.length })}
          </span>
          <span aria-hidden="true">{pendingIndex + 1} / {pendingList.length}</span>
        </span>
      )}
      <button
        type="button"
        disabled={!nextPendingId}
        onClick={() => nextPendingId && void navigate(`/triage/${encodeURIComponent(nextPendingId)}`)}
        aria-label={t('triage.nextProposal')}
        className="rf-icon-btn"
      >
        <ChevronRight className="h-5 w-5" />
      </button>
    </div>
  )

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="mx-auto max-w-4xl space-y-5 px-4 py-5 sm:px-6">
        <header className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 flex-1 space-y-1">
            <h1 className="text-xl font-semibold tracking-tight text-ink">
              {getProposalSummaryTitle(proposal)}
            </h1>
            <div className="rf-meta">
              <span
                className={`font-medium ${
                  proposal.status === 'pending'
                    ? 'text-warn'
                    : proposal.status === 'approved'
                      ? 'text-ok'
                      : 'text-bad'
                }`}
              >
                {t(`triage.status.${proposal.status}`)}
              </span>
              <span>{t('triage.submittedBy', { actor: proposal.submitted_by })}</span>
              <span>{formatShortTimestamp(proposal.updated_at)}</span>
              <span>
                {opCounts
                  .map(({ op, count }) => `${t(`triage.ops.${op}`)} ${count}`)
                  .join(t('common.listSeparator'))}
              </span>
            </div>
          </div>
          {queueActions}
        </header>

        {toast && <Notice tone="ok">{toast}</Notice>}
        {actionError && !rejectOpen && <Notice tone="bad">{actionError}</Notice>}

        <ValidationBanner
          report={validationReport}
          onSelectOperation={(opIndex) => openDraft(opIndex)}
        />

        {!isPendingProposal && (
          <Notice tone={proposal.status === 'rejected' ? 'bad' : 'info'}>
            {t('triage.alreadyReviewed', { status: t(`triage.status.${proposal.status}`) })}
            {proposal.review_note && (
              <p className="mt-1">{t('triage.reviewNote')}：{proposal.review_note}</p>
            )}
          </Notice>
        )}

        {draftPath && (
          <button
            type="button"
            onClick={() => openDraft()}
            className="rf-btn rf-btn-primary w-full sm:w-auto"
          >
            <FileText className="h-4 w-4" />
            {t('triage.openDraft')}
          </button>
        )}

        <section aria-label={t('triage.draftPane')} className="space-y-2">
          <h2 className="text-sm font-semibold text-ink">{t('triage.operationList')}</h2>
          {operations.length === 0 ? (
            <EmptyState>{t('workspace.workbench.empty')}</EmptyState>
          ) : (
            <>
              {/* Swipe left to reject, right to approve — the gesture stays on
                  the review surface and never wraps editable content. */}
              <div
                onPointerDown={handleSwipePointerDown}
                onPointerMove={handleSwipePointerMove}
                onPointerUp={handleSwipePointerEnd}
                onPointerCancel={handleSwipePointerEnd}
                className="relative"
                style={{
                  transform: swipeDx !== 0 ? `translate3d(${swipeDx}px, 0, 0)` : undefined,
                  transition: swipeDx === 0 ? 'transform 180ms ease-out' : undefined,
                }}
              >
                {swipeDx >= 40 && (
                  <div className="pointer-events-none sticky top-4 z-20 mb-2 flex items-center justify-center rounded-xl border-2 border-ok bg-ok-soft px-4 py-2 text-sm font-semibold text-ok shadow-md">
                    <Check className="mr-1.5 h-4 w-4" />
                    {t('triage.swipeApproveHint')}
                  </div>
                )}
                {swipeDx <= -40 && (
                  <div className="pointer-events-none sticky top-4 z-20 mb-2 flex items-center justify-center rounded-xl border-2 border-bad bg-bad-soft px-4 py-2 text-sm font-semibold text-bad shadow-md">
                    <XCircle className="mr-1.5 h-4 w-4" />
                    {t('triage.swipeRejectHint')}
                  </div>
                )}

                <ul className="divide-y divide-border border-y border-border">
                  {operations.map(({ op, index }, position) => {
                    const opErrors = getOperationValidationErrors(
                      validationReport,
                      index,
                      op.temp_ref,
                    )
                    return (
                      <li key={`${op.op}:${index}`}>
                        <button
                          type="button"
                          onClick={() => openDraft(index)}
                          className="group flex w-full min-h-11 items-center gap-3 px-1 py-3 text-left transition-colors hover:bg-subtle/60"
                        >
                          <span className="w-6 shrink-0 text-xs text-ink-muted tabular-nums">
                            {position + 1}
                          </span>
                          <span className="min-w-0 flex-1 space-y-0.5">
                            <span className="block truncate text-sm font-medium text-ink">
                              {t(`triage.ops.${op.op}`)}
                            </span>
                            <span className="block text-xs text-ink-muted">
                              {op.temp_ref ?? op.op}
                            </span>
                          </span>
                          {opErrors.length > 0 && (
                            <span className="shrink-0 rounded-full bg-bad-soft px-2 py-0.5 text-xs font-medium text-bad">
                              {t('triage.validationOpRef', { index: index + 1 })}
                            </span>
                          )}
                          <ChevronRight className="h-4 w-4 shrink-0 text-ink-muted" />
                        </button>
                      </li>
                    )
                  })}
                </ul>
              </div>
            </>
          )}
        </section>

        {isPendingProposal && canReview && (
          <div className="pb-safe sticky bottom-0 z-20 border-t border-border bg-surface pt-3">
            <div className="flex flex-col gap-2 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between">
              <label className="inline-flex min-h-11 cursor-pointer items-center gap-2.5 text-sm text-ink select-none">
                <input
                  type="checkbox"
                  checked={promoteVerified}
                  onChange={(event) => onPromoteVerifiedChange(event.target.checked)}
                  className="h-4 w-4 accent-accent"
                />
                {t('triage.promoteVerified')}
              </label>
              <div className="flex gap-2">
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => {
                    setActionError(null)
                    setRejectOpen(true)
                  }}
                  className="rf-btn rf-btn-quiet flex-1 text-bad sm:flex-initial"
                >
                  {t('triage.reject')}
                </button>
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => void handleApprove()}
                  title={t('triage.swipeHint')}
                  className="rf-btn rf-btn-primary min-w-28 flex-1 sm:flex-initial"
                >
                  {approveMutation.isPending ? t('triage.approving') : t('triage.approve')}
                </button>
              </div>
            </div>
            <p className="mt-1 text-xs text-ink-muted">{t('triage.swipeHint')}</p>
          </div>
        )}

        <RejectModal
          open={rejectOpen}
          isPending={rejectMutation.isPending}
          errorMessage={actionError}
          onClose={() => setRejectOpen(false)}
          onConfirm={(note) => void handleRejectConfirm(note)}
        />
      </div>
    </div>
  )
}

export function TriageDetailPage() {
  const { id } = useParams<{ id: string }>()
  const [promoteVerified, setPromoteVerified] = useState(true)
  const [toast, setToast] = useState<string | null>(null)

  useEffect(() => {
    if (!toast) return
    const timer = window.setTimeout(() => setToast(null), 2600)
    return () => window.clearTimeout(timer)
  }, [toast])

  return (
    <TriageDetailWorkspace
      key={id ?? 'missing'}
      id={id}
      promoteVerified={promoteVerified}
      onPromoteVerifiedChange={setPromoteVerified}
      toast={toast}
      onToast={setToast}
    />
  )
}
