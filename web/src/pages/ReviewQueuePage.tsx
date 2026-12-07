import { ArrowLeft, Check, ChevronLeft, ChevronRight, Pencil, RotateCcw, Undo2, X } from 'lucide-react'
import { useCallback, useEffect, useId, useMemo, useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useLocation, useNavigate, useParams } from 'react-router'
import { ApiError, extractValidationReport } from '../api/client'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import {
  useApproveProposal,
  useProposal,
  useProposals,
  useRejectProposal,
  useWithdrawProposal,
} from '../api/hooks/useProposals'
import type { Proposal, ProposalStatus } from '../api/types'
import { EmptyState, ErrorNotice, Notice } from '../components/Notice'
import { PageHeader } from '../components/PageHeader'
import { PillRow } from '../components/Pill'
import { ProposalContent } from '../triage/ProposalContent'
import {
  formatShortTimestamp,
  getProposalSummaryTitle,
  isOwnProposal,
} from '../triage/proposalHelpers'
import { RequestPills } from '../triage/RequestPills'
import { useWorkspace } from '../workspace/workspaceContextValue'

const STATUSES: ProposalStatus[] = ['pending', 'rejected', 'approved', 'withdrawn']

function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  return Boolean(
    target.closest('input, textarea, select, button, a, [contenteditable="true"], [role="dialog"]'),
  )
}

/** Reviewers are told apart by what the server says, never by guessing from a name. */
function useReviewer() {
  const { data: status } = useAuthStatus()
  const { data: session, isLoading } = useAuthSession(Boolean(status?.authenticated))
  const ready = Boolean(status) && (!status?.authenticated || !isLoading)
  const canReview = session
    ? Boolean(session.can_review) || session.role === 'owner' || session.role === 'reviewer'
    : status?.auth_mode !== 'invite'
  return { ready, canReview, viewerId: session?.user_id ?? null }
}

/**
 * The review queue on one page: the list of requests beside the request
 * itself, with its full content and the decision under it. A phone shows the
 * list or one request at a time.
 */
export function ReviewQueuePage() {
  const { t, i18n } = useTranslation()
  const { id } = useParams<{ id: string }>()
  const location = useLocation()
  const notice = (location.state as { notice?: string } | null)?.notice
  const { ready, canReview, viewerId } = useReviewer()
  const [status, setStatus] = useState<ProposalStatus>('pending')
  const list = useProposals(status, { mine: !canReview, enabled: ready })
  const queue = useMemo(() => list.data ?? [], [list.data])
  const pending = useProposals('pending', { mine: !canReview, enabled: ready })

  return (
    <div className="flex min-h-0 flex-1">
      <aside
        aria-label={t('review.queueLabel')}
        className={`rf-pane-scroll min-h-0 w-full shrink-0 overflow-y-auto border-border lg:block lg:w-[22rem] lg:border-r ${
          id ? 'hidden' : 'block'
        }`}
      >
        <div className="space-y-4 px-4 py-5 sm:px-6 lg:px-4">
          <PageHeader
            title={canReview ? t('review.title') : t('review.titleMine')}
            description={canReview ? t('review.subtitle') : t('review.subtitleMine')}
          />
          {notice && !id && <Notice tone="ok">{notice}</Notice>}
          <div className="rf-segments flex-wrap" role="group" aria-label={t('review.statusFilter')}>
            {STATUSES.map((item) => (
              <button
                key={item}
                type="button"
                aria-pressed={status === item}
                onClick={() => setStatus(item)}
              >
                {t(`triage.status.${item}`)}
              </button>
            ))}
          </div>
          {!ready || list.isLoading ? (
            <p className="py-8 text-center text-sm text-ink-muted">{t('common.loading')}</p>
          ) : list.error ? (
            <ErrorNotice error={list.error} onRetry={() => void list.refetch()} />
          ) : queue.length === 0 ? (
            <EmptyState>{t(`review.empty.${status}`)}</EmptyState>
          ) : (
            <ul className="-mx-2 space-y-1">
              {queue.map((proposal) => (
                <li key={proposal.id}>
                  <Link
                    to={`/triage/${encodeURIComponent(proposal.id)}`}
                    aria-current={proposal.id === id ? 'page' : undefined}
                    className="block min-h-11 rounded-xl px-3 py-3 transition-colors hover:bg-subtle aria-[current=page]:bg-accent-soft"
                  >
                    <span className="line-clamp-2 text-sm font-semibold text-ink">
                      {getProposalSummaryTitle(proposal)}
                    </span>
                    <PillRow className="mt-2">
                      <RequestPills proposal={proposal} viewerId={viewerId} showStatus={false} />
                    </PillRow>
                    <span className="mt-1.5 block text-xs text-ink-muted tabular-nums">
                      {formatShortTimestamp(proposal.created_at, i18n.language)}
                    </span>
                  </Link>
                </li>
              ))}
            </ul>
          )}
        </div>
      </aside>

      <section
        aria-label={t('review.detailLabel')}
        className={`min-h-0 min-w-0 flex-1 flex-col lg:flex ${id ? 'flex' : 'hidden'}`}
      >
        {id ? (
          <RequestDetail
            key={id}
            id={id}
            viewerId={viewerId}
            canReview={canReview}
            pendingQueue={pending.data ?? []}
            notice={notice ?? null}
          />
        ) : (
          <div className="flex flex-1 items-center justify-center p-8 text-center text-sm text-ink-muted">
            {queue.length > 0 ? t('review.pickOne') : null}
          </div>
        )}
      </section>
    </div>
  )
}

type Conflict = 'stale' | 'outdated' | null

function RequestDetail({
  id,
  viewerId,
  canReview,
  pendingQueue,
  notice,
}: {
  id: string
  viewerId: string | null
  canReview: boolean
  pendingQueue: Proposal[]
  /** What happened to the request reviewed just before this one. */
  notice: string | null
}) {
  const { t, i18n } = useTranslation()
  const navigate = useNavigate()
  const { setTabTitle } = useWorkspace()
  const { data: proposal, isLoading, error, refetch, isRefetching } = useProposal(id)
  const approve = useApproveProposal()
  const reject = useRejectProposal()
  const withdraw = useWithdrawProposal()

  const [contentSeen, setContentSeen] = useState(false)
  const [confirmOpen, setConfirmOpen] = useState(false)
  const [rejecting, setRejecting] = useState(false)
  const [reason, setReason] = useState('')
  const [reasonError, setReasonError] = useState(false)
  const [verify, setVerify] = useState(false)
  const [conflict, setConflict] = useState<Conflict>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [toast, setToast] = useState<string | null>(notice)
  const reasonId = useId()

  useEffect(() => {
    if (proposal) setTabTitle(`triage:${id}`, getProposalSummaryTitle(proposal))
  }, [id, proposal, setTabTitle])

  const own = proposal ? isOwnProposal(proposal, viewerId) : false
  const isPending = proposal?.status === 'pending'
  const outdated = Boolean(proposal?.outdated) || conflict === 'outdated'
  const canDecide = Boolean(proposal) && isPending && canReview && !own
  const canApprove = canDecide && !outdated && conflict !== 'stale'
  const busy = approve.isPending || reject.isPending || withdraw.isPending

  const position = pendingQueue.findIndex((item) => item.id === id)
  const prevId = position > 0 ? pendingQueue[position - 1].id : null
  const nextId =
    position >= 0 && position + 1 < pendingQueue.length ? pendingQueue[position + 1].id : null

  const moveOn = useCallback(
    (message: string) => {
      const next = pendingQueue.find((item) => item.id !== id)
      if (next) {
        void navigate(`/triage/${encodeURIComponent(next.id)}`, {
          replace: true,
          state: { notice: message },
        })
      } else {
        void navigate('/triage', { replace: true, state: { notice: message } })
      }
    },
    [id, navigate, pendingQueue],
  )

  const runApprove = useCallback(async () => {
    if (!proposal || !canApprove || busy) return
    setConfirmOpen(false)
    setActionError(null)
    try {
      await approve.mutateAsync({ id: proposal.id, expectedUpdatedAt: proposal.updated_at, verify })
      moveOn(t('review.approvedToast', { title: getProposalSummaryTitle(proposal) }))
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        setConflict(err.code === 'outdated' ? 'outdated' : 'stale')
        return
      }
      if (err instanceof ApiError && err.code === 'self_review') {
        setActionError(t('review.errors.selfReview'))
        return
      }
      const report = extractValidationReport(err)
      setActionError(
        report
          ? t('review.errors.validation', { details: report.errors.map((item) => item.message).join('；') })
          : t('common.errorGeneric'),
      )
    }
  }, [approve, busy, canApprove, moveOn, proposal, t, verify])

  async function submitReject(event: FormEvent) {
    event.preventDefault()
    if (!proposal || !canDecide || busy) return
    const note = reason.trim()
    if (!note) {
      setReasonError(true)
      return
    }
    setActionError(null)
    try {
      await reject.mutateAsync({ id: proposal.id, reviewNote: note })
      moveOn(t('review.rejectedToast', { title: getProposalSummaryTitle(proposal) }))
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) setConflict('stale')
      else setActionError(t('common.errorGeneric'))
    }
  }

  async function runWithdraw() {
    if (!proposal || busy) return
    setActionError(null)
    try {
      await withdraw.mutateAsync(proposal.id)
      setToast(t('requests.withdrawnToast'))
    } catch {
      setActionError(t('common.errorGeneric'))
    }
  }

  async function reload() {
    await refetch()
    setConflict(null)
    setActionError(null)
  }

  // "A" asks to approve, and only once the whole request has been on screen.
  // Space keeps scrolling the page; it never approves.
  useEffect(() => {
    if (!canApprove || !contentSeen || confirmOpen || rejecting) return
    function onKeyDown(event: KeyboardEvent) {
      if (event.key.toLowerCase() !== 'a' || event.repeat) return
      if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return
      if (isTypingTarget(event.target)) return
      event.preventDefault()
      setConfirmOpen(true)
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [canApprove, confirmOpen, contentSeen, rejecting])

  if (isLoading) {
    return <p className="py-16 text-center text-sm text-ink-muted">{t('common.loading')}</p>
  }
  if (error || !proposal) {
    return (
      <div className="mx-auto w-full max-w-3xl px-4 py-10 sm:px-6">
        <ErrorNotice error={error} onRetry={() => void refetch()} backTo="/triage" />
      </div>
    )
  }

  const title = getProposalSummaryTitle(proposal)

  return (
    <>
      <div className="rf-pane-scroll min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-3xl space-y-6 px-4 py-5 sm:px-8 lg:py-8">
          <div className="flex items-center justify-between gap-2 empty:hidden">
            <Link to="/triage" className="rf-btn rf-btn-ghost rf-btn-sm -ml-3 lg:hidden">
              <ArrowLeft className="h-4 w-4" aria-hidden="true" />
              {t('review.backToList')}
            </Link>
            {isPending && pendingQueue.length > 1 && position >= 0 && (
              <div className="ml-auto flex items-center gap-1">
                <button
                  type="button"
                  className="rf-icon-btn"
                  disabled={!prevId}
                  aria-label={t('triage.prevProposal')}
                  onClick={() => prevId && void navigate(`/triage/${encodeURIComponent(prevId)}`)}
                >
                  <ChevronLeft className="h-5 w-5" />
                </button>
                <span className="text-sm text-ink-muted tabular-nums">
                  {t('triage.queueProgress', { current: position + 1, total: pendingQueue.length })}
                </span>
                <button
                  type="button"
                  className="rf-icon-btn"
                  disabled={!nextId}
                  aria-label={t('triage.nextProposal')}
                  onClick={() => nextId && void navigate(`/triage/${encodeURIComponent(nextId)}`)}
                >
                  <ChevronRight className="h-5 w-5" />
                </button>
              </div>
            )}
          </div>

          <header className="space-y-3">
            <h1 className="text-2xl font-semibold tracking-tight text-balance text-ink">{title}</h1>
            <PillRow label={t('review.requestTags')}>
              <RequestPills proposal={proposal} viewerId={viewerId} />
            </PillRow>
            <p className="text-sm text-ink-muted tabular-nums">
              {t('review.sentAt', { time: formatShortTimestamp(proposal.created_at, i18n.language) })}
            </p>
          </header>

          {toast && <Notice tone="ok">{toast}</Notice>}

          {isPending && own && (
            <Notice tone="info">
              <p className="font-medium">{t('review.ownTitle')}</p>
              <p className="mt-0.5">{t('review.ownBody')}</p>
            </Notice>
          )}
          {isPending && outdated && (
            <Notice tone="warn">
              <p className="font-medium">{t('review.outdatedTitle')}</p>
              <p className="mt-0.5">{own ? t('review.outdatedBodyOwn') : t('review.outdatedBody')}</p>
            </Notice>
          )}
          {conflict === 'stale' && (
            <Notice
              tone="warn"
              action={
                <button
                  type="button"
                  onClick={() => void reload()}
                  disabled={isRefetching}
                  className="rf-btn rf-btn-quiet"
                >
                  <RotateCcw className="h-4 w-4" aria-hidden="true" />
                  {t('review.reload')}
                </button>
              }
            >
              <p className="font-medium">{t('review.staleTitle')}</p>
              <p className="mt-0.5">{t('review.staleBody')}</p>
            </Notice>
          )}
          {proposal.status === 'rejected' && (
            <Notice tone="bad">
              <p className="font-medium">
                {proposal.reviewed_by_name
                  ? t('review.rejectedBy', { name: proposal.reviewed_by_name })
                  : t('review.rejectedPlain')}
              </p>
              {proposal.review_note && <p className="mt-1 whitespace-pre-wrap">{proposal.review_note}</p>}
            </Notice>
          )}
          {proposal.status === 'approved' && (
            <Notice tone="ok">
              {proposal.reviewed_by_name
                ? t('review.approvedBy', { name: proposal.reviewed_by_name })
                : t('review.approvedPlain')}
            </Notice>
          )}
          {proposal.status === 'withdrawn' && <Notice tone="info">{t('review.withdrawnNote')}</Notice>}
          {actionError && <Notice tone="bad">{actionError}</Notice>}

          <ProposalContent proposal={proposal} onReachedEnd={() => setContentSeen(true)} />
        </div>
      </div>

      {isPending && (canDecide || own) && (
        <div className="pb-safe border-t border-border bg-surface px-4 py-3 sm:px-8">
          <div className="mx-auto max-w-3xl space-y-3">
            {own ? (
              <div className="flex flex-wrap items-center justify-between gap-3">
                <p className="text-sm text-ink-muted">{t('review.ownFooter')}</p>
                <button
                  type="button"
                  className="rf-btn rf-btn-quiet"
                  disabled={busy}
                  onClick={() => void runWithdraw()}
                >
                  <Undo2 className="h-4 w-4" aria-hidden="true" />
                  {withdraw.isPending ? t('requests.withdrawing') : t('requests.withdraw')}
                </button>
              </div>
            ) : rejecting ? (
              <form onSubmit={(event) => void submitReject(event)} noValidate className="space-y-2">
                <label htmlFor={reasonId} className="block text-sm font-semibold text-ink">
                  {t('review.reasonLabel')}
                </label>
                <textarea
                  id={reasonId}
                  value={reason}
                  autoFocus
                  rows={3}
                  aria-invalid={reasonError}
                  aria-describedby={reasonError ? `${reasonId}-error` : `${reasonId}-hint`}
                  onChange={(event) => {
                    setReason(event.target.value)
                    if (event.target.value.trim()) setReasonError(false)
                  }}
                  placeholder={t('review.reasonPlaceholder')}
                  className="rf-field w-full py-2"
                />
                {reasonError ? (
                  <p id={`${reasonId}-error`} className="text-sm font-medium text-bad">
                    {t('review.reasonRequired')}
                  </p>
                ) : (
                  <p id={`${reasonId}-hint`} className="text-sm text-ink-muted">
                    {t('review.reasonHint')}
                  </p>
                )}
                <div className="flex flex-wrap justify-end gap-2">
                  <button
                    type="button"
                    className="rf-btn rf-btn-quiet"
                    disabled={busy}
                    onClick={() => {
                      setRejecting(false)
                      setReasonError(false)
                    }}
                  >
                    {t('common.cancel')}
                  </button>
                  <button type="submit" className="rf-btn rf-btn-danger" disabled={busy}>
                    <X className="h-4 w-4" aria-hidden="true" />
                    {reject.isPending ? t('triage.rejecting') : t('review.confirmReject')}
                  </button>
                </div>
              </form>
            ) : (
              <>
                <div className="flex flex-col gap-2 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between">
                  <label className="inline-flex min-h-11 cursor-pointer items-center gap-2.5 text-sm text-ink select-none">
                    <input
                      type="checkbox"
                      checked={verify}
                      onChange={(event) => setVerify(event.target.checked)}
                      className="h-4 w-4 accent-accent"
                    />
                    {t('triage.promoteVerified')}
                  </label>
                  <div className="flex gap-2 sm:justify-end">
                    <Link
                      to={`/drafts/${encodeURIComponent(proposal.id)}`}
                      className="rf-btn rf-btn-ghost shrink-0"
                    >
                      <Pencil className="h-4 w-4" aria-hidden="true" />
                      {t('review.editDraft')}
                    </Link>
                    <button
                      type="button"
                      className="rf-btn rf-btn-quiet flex-1 sm:flex-initial"
                      disabled={busy}
                      onClick={() => {
                        setActionError(null)
                        setRejecting(true)
                      }}
                    >
                      {t('triage.reject')}
                    </button>
                    {conflict === 'stale' && (
                      <button
                        type="button"
                        className="rf-btn rf-btn-quiet flex-1 sm:flex-initial"
                        disabled={isRefetching}
                        onClick={() => void reload()}
                      >
                        <RotateCcw className="h-4 w-4" aria-hidden="true" />
                        {t('review.reload')}
                      </button>
                    )}
                    <button
                      type="button"
                      className="rf-btn rf-btn-primary flex-1 sm:flex-initial"
                      disabled={busy || !canApprove}
                      aria-describedby="review-approve-state"
                      onClick={() => void runApprove()}
                    >
                      <Check className="h-4 w-4" aria-hidden="true" />
                      {approve.isPending ? t('triage.approving') : t('review.approve')}
                    </button>
                  </div>
                </div>
                <p id="review-approve-state" className="text-xs text-ink-muted">
                  {outdated
                    ? t('review.approveBlockedOutdated')
                    : conflict === 'stale'
                      ? t('review.approveBlockedStale')
                      : contentSeen
                        ? t('review.shortcutReady')
                        : t('review.shortcutLocked')}
                </p>
              </>
            )}
          </div>
        </div>
      )}

      {confirmOpen && (
        <ApproveConfirm
          title={title}
          verify={verify}
          busy={busy}
          onCancel={() => setConfirmOpen(false)}
          onConfirm={() => void runApprove()}
        />
      )}
    </>
  )
}

/**
 * The second step of the keyboard shortcut. Focus starts on Cancel, so a
 * stray Space or Enter backs out; approving takes the Approve button.
 */
function ApproveConfirm({
  title,
  verify,
  busy,
  onCancel,
  onConfirm,
}: {
  title: string
  verify: boolean
  busy: boolean
  onCancel: () => void
  onConfirm: () => void
}) {
  const { t, i18n } = useTranslation()
  const headingId = useId()
  const cancelRef = useRef<HTMLButtonElement>(null)
  useEffect(() => {
    cancelRef.current?.focus()
  }, [])
  return (
    <div
      className="fixed inset-0 z-50 flex items-end justify-center sm:items-center sm:p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby={headingId}
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          event.stopPropagation()
          onCancel()
        }
      }}
    >
      <button
        type="button"
        tabIndex={-1}
        aria-label={t('common.close')}
        onClick={onCancel}
        className="rf-scrim fixed inset-0"
      />
      <div className="relative z-10 w-full max-w-md space-y-4 rounded-t-2xl border border-border bg-surface p-5 shadow-2xl sm:rounded-2xl">
        <h2 id={headingId} className="text-lg font-semibold text-ink">
          {t('review.confirmTitle')}
        </h2>
        <p className="text-sm text-ink">{t('review.confirmBody', { title })}</p>
        {verify && <p className="text-sm text-ink-muted">{t('review.confirmVerify')}</p>}
        <div className="flex flex-wrap justify-end gap-2">
          <button ref={cancelRef} type="button" className="rf-btn rf-btn-quiet" onClick={onCancel}>
            {t('common.cancel')}
          </button>
          <button type="button" className="rf-btn rf-btn-primary" disabled={busy} onClick={onConfirm}>
            <Check className="h-4 w-4" aria-hidden="true" />
            {t('review.confirmApprove')}
          </button>
        </div>
      </div>
    </div>
  )
}
