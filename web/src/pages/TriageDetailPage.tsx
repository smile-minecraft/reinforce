import {
  ArrowLeft,
  Check,
  ChevronLeft,
  ChevronRight,
  XCircle,
} from 'lucide-react'
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useNavigate, useParams } from 'react-router'
import { ApiError, extractValidationReport } from '../api/client'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import {
  useApproveProposal,
  useProposal,
  useProposals,
  useRejectProposal,
} from '../api/hooks/useProposals'
import type {
  ContentBlock,
  ValidationReport,
} from '../api/types'
import { EmptyState, Notice } from '../components/Notice'
import type { ContentPinField } from '../editor/KnowledgeFieldsEditor.tsx'
import { OperationPreviewCard } from '../triage/OperationPreviewCard.tsx'
import { OperationTextEditor } from '../triage/OperationTextEditor.tsx'
import { PinCalibrationBlock } from '../triage/PinCalibrationBlock.tsx'
import {
  formatShortTimestamp,
  getOperationValidationErrors,
  getProposalSummaryTitle,
} from '../triage/proposalHelpers.ts'
import { RejectModal } from '../triage/RejectModal.tsx'
import { ValidationBanner } from '../triage/ValidationBanner.tsx'
import { ReviewWorkbench } from '../workspace/ReviewWorkbench.tsx'
import {
  getVisibleProposalOperations,
  proposalWorkbenchEntries,
} from '../workspace/workbenchModel.ts'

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
  const [editingOpIndex, setEditingOpIndex] = useState<number | null>(null)
  const [activeOperationIndex, setActiveOperationIndex] = useState<number | null>(null)

  const [swipeDx, setSwipeDx] = useState(0)
  const swipeRef = useRef<{
    pointerId: number
    startX: number
    startY: number
    locked: 'none' | 'horizontal' | 'vertical'
  } | null>(null)

  const visibleOperations = useMemo(
    () => (proposal ? getVisibleProposalOperations(proposal) : []),
    [proposal],
  )
  const entries = useMemo(() => (proposal ? proposalWorkbenchEntries(proposal) : []), [proposal])

  const activeIndex =
    activeOperationIndex !== null &&
    visibleOperations.some(({ index }) => index === activeOperationIndex)
      ? activeOperationIndex
      : (visibleOperations[0]?.index ?? null)
  const activePosition = visibleOperations.findIndex(({ index }) => index === activeIndex)
  const activeOperation = activeIndex === null ? null : visibleOperations[activePosition]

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
    if (!canReview || !isPendingProposal || rejectOpen || editingOpIndex === activeIndex) return
    function onKeyDown(event: KeyboardEvent) {
      if (event.code !== 'Space' && event.key !== ' ') return
      if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return
      if (isInteractiveTarget(event.target)) return
      event.preventDefault()
      void handleApprove()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [activeIndex, canReview, editingOpIndex, handleApprove, isPendingProposal, rejectOpen])

  function handleSwipePointerDown(event: ReactPointerEvent<HTMLDivElement>) {
    if (!canReview || !isPendingProposal || isBusy || rejectOpen || editingOpIndex === activeIndex) return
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

  function jumpToOperation(opIndex: number) {
    const found = visibleOperations.find(({ index }) => index === opIndex)
    if (!found) return
    setEditingOpIndex(null)
    setActiveOperationIndex(opIndex)
    window.requestAnimationFrame(() => {
      document.getElementById(`triage-op-${opIndex}`)?.scrollIntoView({
        behavior: 'smooth',
        block: 'center',
      })
    })
  }

  function renderPins(
    block: Extract<ContentBlock, { type: 'interactive_pins' }>,
    target: { field: ContentPinField; blockIndex: number },
  ) {
    if (activeIndex === null) return null
    return (
      <PinCalibrationBlock
        proposalId={proposal!.id}
        target={{
          operation_index: activeIndex,
          field: target.field,
          block_index: target.blockIndex,
        }}
        resourceId={block.resource_id}
        overlayResourceId={block.overlay_resource_id}
        pins={block.pins}
        readOnly={!isPendingProposal}
        onValidationError={setValidationReport}
      />
    )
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
      <div className="mx-auto max-w-3xl space-y-4 px-4 py-10 sm:px-6">
        <Link to="/triage" className="inline-flex min-h-11 items-center gap-1.5 text-sm font-medium text-accent hover:underline">
          <ArrowLeft className="h-4 w-4" />
          <span>{t('common.back')}</span>
        </Link>
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-bad/40 bg-bad-soft p-4 text-sm text-bad">
          <span>{error instanceof Error ? error.message : t('common.errorGeneric')}</span>
          <button
            type="button"
            onClick={() => void refetch()}
            className="min-h-10 rounded-lg border border-bad/40 bg-surface px-3 text-xs font-medium text-bad"
          >
            {t('common.retry')}
          </button>
        </div>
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
    <ReviewWorkbench
      entries={entries}
      activeKey={entries[activePosition]?.key ?? null}
      onSelect={(entry) => {
        setEditingOpIndex(null)
        setActiveOperationIndex(entry.operationIndex)
      }}
      heading={getProposalSummaryTitle(proposal)}
      description={
        <span className="rf-meta">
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
        </span>
      }
      actions={queueActions}
    >
      {toast && <Notice tone="ok">{toast}</Notice>}
      {actionError && !rejectOpen && <Notice tone="bad">{actionError}</Notice>}

      <ValidationBanner report={validationReport} onSelectOperation={jumpToOperation} />

      {!isPendingProposal && (
        <Notice tone={proposal.status === 'rejected' ? 'bad' : 'info'}>
          {t('triage.alreadyReviewed', { status: t(`triage.status.${proposal.status}`) })}
          {proposal.review_note && (
            <p className="mt-1">{t('triage.reviewNote')}：{proposal.review_note}</p>
          )}
        </Notice>
      )}

      {activeOperation ? (
        <div
          onPointerDown={handleSwipePointerDown}
          onPointerMove={handleSwipePointerMove}
          onPointerUp={handleSwipePointerEnd}
          onPointerCancel={handleSwipePointerEnd}
          className="relative space-y-6"
          style={{
            transform: swipeDx !== 0 ? `translate3d(${swipeDx}px, 0, 0)` : undefined,
            transition: swipeDx === 0 ? 'transform 180ms ease-out' : undefined,
          }}
        >
          {swipeDx >= 40 && (
            <div className="pointer-events-none sticky top-4 z-20 flex items-center justify-center rounded-xl border-2 border-ok bg-ok-soft px-4 py-2 text-sm font-semibold text-ok shadow-md">
              <Check className="mr-1.5 h-4 w-4" />
              {t('triage.swipeApproveHint')}
            </div>
          )}
          {swipeDx <= -40 && (
            <div className="pointer-events-none sticky top-4 z-20 flex items-center justify-center rounded-xl border-2 border-bad bg-bad-soft px-4 py-2 text-sm font-semibold text-bad shadow-md">
              <XCircle className="mr-1.5 h-4 w-4" />
              {t('triage.swipeRejectHint')}
            </div>
          )}

          <OperationPreviewCard
            op={activeOperation.op}
            index={activeOperation.index}
            ordinal={activePosition + 1}
            opErrors={getOperationValidationErrors(
              validationReport,
              activeOperation.index,
              activeOperation.op.temp_ref,
            )}
            canEdit={Boolean(isPendingProposal)}
            isEditing={editingOpIndex === activeOperation.index}
            onToggleEdit={() =>
              setEditingOpIndex((prev) => (prev === activeOperation.index ? null : activeOperation.index))
            }
            renderInteractivePins={renderPins}
            editorNode={
              <OperationTextEditor
                proposalId={proposal.id}
                op={activeOperation.op}
                opIndex={activeOperation.index}
                opErrors={getOperationValidationErrors(
                  validationReport,
                  activeOperation.index,
                  activeOperation.op.temp_ref,
                )}
                renderPins={renderPins}
                onSaved={() => {
                  setEditingOpIndex(null)
                  setValidationReport(null)
                  onToast(t('triage.saved'))
                }}
                onCancel={() => setEditingOpIndex(null)}
                onValidationError={setValidationReport}
              />
            }
          />
        </div>
      ) : (
        <EmptyState>{t('workspace.workbench.empty')}</EmptyState>
      )}

      {isPendingProposal && canReview && (
        <div className="pb-safe sticky bottom-0 z-20 -mx-4 border-t border-border bg-surface px-4 pt-3 sm:-mx-6 sm:px-6">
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
    </ReviewWorkbench>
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
