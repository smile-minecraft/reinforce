import { ArrowRight, Send, Undo2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { ApiError } from '../api/client'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import { useProposals, usePublishEntity, useWithdrawProposal } from '../api/hooks/useProposals'
import { parseProposalTarget, type Proposal, type ProposalStatus } from '../api/types'
import { EmptyState, ErrorNotice, Notice } from '../components/Notice'
import { PageHeader } from '../components/PageHeader'
import { PillRow } from '../components/Pill'
import { isPublishableKind } from '../library/publishBundle'
import { formatShortTimestamp, getProposalSummaryTitle } from '../triage/proposalHelpers'
import { RequestPills } from '../triage/RequestPills'

const STATUSES: ProposalStatus[] = ['pending', 'rejected', 'withdrawn', 'approved']

/**
 * Everything the signed-in account has asked to make public: what still
 * waits, what came back with a reason, and what it took back. Waiting
 * requests can be withdrawn; returned ones can be sent again.
 */
export function MyRequestsPage() {
  const { t } = useTranslation()
  const { data: authStatus } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(authStatus?.authenticated))
  const [status, setStatus] = useState<ProposalStatus>('pending')
  const [notice, setNotice] = useState<{ tone: 'ok' | 'bad'; text: string } | null>(null)
  const lists = {
    pending: useProposals('pending', { mine: true }),
    rejected: useProposals('rejected', { mine: true }),
    withdrawn: useProposals('withdrawn', { mine: true }),
    approved: useProposals('approved', { mine: true }),
  } as Record<ProposalStatus, ReturnType<typeof useProposals>>
  const current = lists[status]
  const items = current.data ?? []

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="mx-auto max-w-3xl space-y-6 px-4 py-5 sm:px-6 lg:py-8">
        <PageHeader title={t('requests.title')} description={t('requests.subtitle')} />

        <div className="rf-segments flex-wrap" role="group" aria-label={t('review.statusFilter')}>
          {STATUSES.map((item) => {
            const count = lists[item].data?.length
            return (
              <button
                key={item}
                type="button"
                aria-pressed={status === item}
                onClick={() => {
                  setStatus(item)
                  setNotice(null)
                }}
              >
                {t(`triage.status.${item}`)}
                {count !== undefined && <span className="text-ink-muted tabular-nums">{count}</span>}
              </button>
            )
          })}
        </div>

        {notice && <Notice tone={notice.tone}>{notice.text}</Notice>}

        {current.isLoading ? (
          <p className="py-8 text-center text-sm text-ink-muted">{t('common.loading')}</p>
        ) : current.error ? (
          <ErrorNotice error={current.error} onRetry={() => void current.refetch()} />
        ) : items.length === 0 ? (
          <EmptyState
            action={
              status === 'pending' ? (
                <Link to="/" className="rf-btn rf-btn-quiet">
                  {t('requests.goToLibrary')}
                </Link>
              ) : undefined
            }
          >
            {t(`requests.empty.${status}`)}
          </EmptyState>
        ) : (
          <ul className="divide-y divide-border border-y border-border">
            {items.map((proposal) => (
              <RequestRow
                key={proposal.id}
                proposal={proposal}
                viewerId={session?.user_id ?? null}
                onDone={(text, tone, moveTo) => {
                  setNotice({ text, tone })
                  if (moveTo) setStatus(moveTo)
                }}
              />
            ))}
          </ul>
        )}
      </div>
    </div>
  )
}

function RequestRow({
  proposal,
  viewerId,
  onDone,
}: {
  proposal: Proposal
  viewerId: string | null
  onDone: (text: string, tone: 'ok' | 'bad', moveTo?: ProposalStatus) => void
}) {
  const { t, i18n } = useTranslation()
  const withdraw = useWithdrawProposal()
  const publish = usePublishEntity()
  const target = parseProposalTarget(proposal.target)
  const title = getProposalSummaryTitle(proposal)
  const resendable =
    isPublishableKind(target.kind) &&
    (proposal.status === 'rejected' ||
      proposal.status === 'withdrawn' ||
      (proposal.status === 'pending' && Boolean(proposal.outdated)))
  const busy = withdraw.isPending || publish.isPending

  async function resend() {
    if (!isPublishableKind(target.kind)) return
    try {
      await publish.mutateAsync({ kind: target.kind, id: target.id })
      onDone(t('requests.resentToast', { title }), 'ok', 'pending')
    } catch (err) {
      const gone = err instanceof ApiError && (err.status === 404 || err.status === 403)
      onDone(gone ? t('requests.resendGone') : t('common.errorGeneric'), 'bad')
    }
  }

  async function takeBack() {
    try {
      await withdraw.mutateAsync(proposal.id)
      onDone(t('requests.withdrawnToast'), 'ok')
    } catch {
      onDone(t('common.errorGeneric'), 'bad')
    }
  }

  return (
    <li className="space-y-3 py-4">
      <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
        <div className="min-w-0 flex-[1_1_16rem] space-y-2">
          <h2 className="text-base font-semibold text-ink">{title}</h2>
          <PillRow>
            <RequestPills proposal={proposal} viewerId={viewerId} showSubmitter={false} />
          </PillRow>
          <p className="text-xs text-ink-muted tabular-nums">
            {t('review.sentAt', { time: formatShortTimestamp(proposal.created_at, i18n.language) })}
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          {proposal.status === 'pending' && (
            <button
              type="button"
              className="rf-btn rf-btn-quiet"
              disabled={busy}
              onClick={() => void takeBack()}
            >
              <Undo2 className="h-4 w-4" aria-hidden="true" />
              {withdraw.isPending ? t('requests.withdrawing') : t('requests.withdraw')}
            </button>
          )}
          {resendable && (
            <button
              type="button"
              className="rf-btn rf-btn-primary"
              disabled={busy}
              onClick={() => void resend()}
            >
              <Send className="h-4 w-4" aria-hidden="true" />
              {publish.isPending ? t('requests.resending') : t('requests.resend')}
            </button>
          )}
          <Link to={`/triage/${encodeURIComponent(proposal.id)}`} className="rf-btn rf-btn-ghost">
            {t('requests.view')}
            <ArrowRight className="h-4 w-4" aria-hidden="true" />
          </Link>
        </div>
      </div>
      {proposal.status === 'pending' && proposal.outdated && (
        <Notice tone="warn">{t('review.outdatedBodyOwn')}</Notice>
      )}
      {proposal.status === 'rejected' && (
        <div className="rounded-block bg-bad-soft px-4 py-3 text-sm text-ink">
          <p className="font-semibold text-bad">
            {proposal.reviewed_by_name
              ? t('review.rejectedBy', { name: proposal.reviewed_by_name })
              : t('review.rejectedPlain')}
          </p>
          <p className="mt-1 whitespace-pre-wrap">{proposal.review_note ?? t('requests.noReason')}</p>
        </div>
      )}
    </li>
  )
}
