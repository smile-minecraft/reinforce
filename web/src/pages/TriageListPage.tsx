import { CheckCircle2, ChevronRight, Clock, Lock, Play, XCircle } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useLocation, useNavigate } from 'react-router'
import { ApiError } from '../api/client'
import { useProposals } from '../api/hooks/useProposals'
import { PageHeader } from '../components/PageHeader'
import type { OperationKind, ProposalStatus } from '../api/types'
import {
  formatShortTimestamp,
  getProposalSummaryTitle,
  proposalHasInteractivePins,
} from '../triage/proposalHelpers'
import { getVisibleOpCounts } from '../workspace/workbenchModel.ts'
import { Pill, PillRow, PillToggle } from '../components/Pill'

const STATUS_TABS: ProposalStatus[] = ['pending', 'approved', 'rejected']

export function TriageListPage() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const location = useLocation()
  const navState = location.state as { notice?: string } | null
  const [status, setStatus] = useState<ProposalStatus>('pending')
  const [kindFilter, setKindFilter] = useState<OperationKind | 'all'>('all')

  const { data: proposals = [], isLoading, error, refetch } = useProposals(status)

  const visibleKinds = useMemo(() => {
    const kinds = new Set<OperationKind>()
    for (const proposal of proposals) {
      for (const { op } of getVisibleOpCounts(proposal)) kinds.add(op)
    }
    return Array.from(kinds)
  }, [proposals])

  const filteredProposals = useMemo(
    () =>
      kindFilter === 'all'
        ? proposals
        : proposals.filter((proposal) =>
            getVisibleOpCounts(proposal).some(({ op }) => op === kindFilter),
          ),
    [proposals, kindFilter],
  )

  const forbidden = error instanceof ApiError && error.status === 403

  if (forbidden) {
    return (
      <div className="mx-auto max-w-3xl px-4 py-10 sm:px-6">
        <div className="rounded-xl border border-warn/40 bg-warn-soft p-6 text-center">
          <Lock className="mx-auto h-8 w-8 text-warn" />
          <h1 className="mt-3 text-base font-semibold text-ink">{t('triage.ownerOnlyTitle')}</h1>
          <p className="mt-1 text-sm text-ink-muted">{t('triage.ownerOnlyDesc')}</p>
        </div>
      </div>
    )
  }

  return (
    <div className="mx-auto max-w-5xl space-y-6 px-4 py-5 sm:px-6 lg:py-8">
      <PageHeader
        title={t('triage.title')}
        description={t('triage.subtitle')}
        actions={
          status === 'pending' &&
          filteredProposals.length > 0 && (
            <button
              type="button"
              onClick={() => void navigate(`/triage/${encodeURIComponent(filteredProposals[0].id)}`)}
              className="rf-btn rf-btn-primary"
            >
              <Play className="h-4 w-4 fill-current" />
              <span>{t('triage.startTriaging')}</span>
            </button>
          )
        }
      />

      {navState?.notice && (
        <div className="flex items-center gap-2 rounded-xl border border-ok/40 bg-ok-soft px-4 py-3 text-sm font-medium text-ok">
          <CheckCircle2 className="h-4 w-4 shrink-0" />
          <span>{navState.notice}</span>
        </div>
      )}

      {/* Status tabs */}
      <div className="rf-segments" role="group" aria-label={t('triage.title')}>
        {STATUS_TABS.map((tab) => {
          const active = status === tab
          return (
            <button
              key={tab}
              type="button"
              onClick={() => setStatus(tab)}
              aria-pressed={active}
            >
              {tab === 'pending' && <Clock className="h-4 w-4" />}
              {tab === 'approved' && <CheckCircle2 className="h-4 w-4" />}
              {tab === 'rejected' && <XCircle className="h-4 w-4" />}
              <span>{t(`triage.status.${tab}`)}</span>
              {active && !isLoading && (
                <span className="text-ink-muted tabular-nums">
                  {filteredProposals.length}
                </span>
              )}
            </button>
          )
        })}
      </div>

      {/* Content type filter */}
      <PillRow label={t('triage.filterTitle')}>
        <PillToggle pressed={kindFilter === 'all'} onClick={() => setKindFilter('all')}>
          {t('triage.filterAll')}
        </PillToggle>
        {visibleKinds.map((kind) => (
          <PillToggle
            key={kind}
            pressed={kindFilter === kind}
            onClick={() => setKindFilter(kind)}
          >
            {t(`triage.ops.${kind}`)}
          </PillToggle>
        ))}
      </PillRow>

      {/* Proposal list */}
      {isLoading ? (
        <div className="py-12 text-center text-sm text-ink-muted">{t('common.loading')}</div>
      ) : error ? (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-bad/40 bg-bad-soft p-4 text-sm text-bad">
          <span>{error instanceof Error ? error.message : t('common.errorGeneric')}</span>
          <button
            type="button"
            onClick={() => void refetch()}
            className="min-h-10 rounded-lg border border-bad/40 bg-surface px-3 text-xs font-medium text-bad hover:bg-bad-soft"
          >
            {t('common.retry')}
          </button>
        </div>
      ) : filteredProposals.length === 0 ? (
        <div className="rounded-xl border border-border bg-surface p-10 text-center text-sm text-ink-muted">
          {proposals.length === 0
            ? status === 'pending'
              ? t('triage.emptyPending')
              : status === 'approved'
                ? t('triage.emptyApproved')
                : t('triage.emptyRejected')
            : t('triage.noTypeMatches')}
        </div>
      ) : (
        <ul className="divide-y divide-border border-y border-border">
          {filteredProposals.map((proposal) => {
            const title = getProposalSummaryTitle(proposal)
            const opCounts = getVisibleOpCounts(proposal)
            const hasPins = proposalHasInteractivePins(proposal)

            return (
              <li key={proposal.id}>
                <Link
                  to={`/triage/${encodeURIComponent(proposal.id)}`}
                  className="group -mx-3 flex flex-col gap-3 rounded-lg px-3 py-4 transition-colors hover:bg-subtle/60 sm:flex-row sm:items-center sm:justify-between"
                >
                  <div className="min-w-0 flex-1 space-y-2">
                    <h2 className="line-clamp-2 text-base font-semibold text-ink group-hover:text-accent">
                      {title}
                    </h2>

                    <PillRow>
                      {opCounts.map(({ op, count }) => (
                        <Pill key={op} tone="accent">
                          {t(`triage.ops.${op}`)}
                          <span className="rf-pill-count">{count}</span>
                        </Pill>
                      ))}
                      {hasPins && <Pill tone="info">{t('triage.hasPins')}</Pill>}
                      <Pill>{t('triage.submittedBy', { actor: proposal.submitted_by })}</Pill>
                      {proposal.reviewed_by_name && (
                        <Pill>{t('triage.reviewedBy', { name: proposal.reviewed_by_name })}</Pill>
                      )}
                      <span className="text-xs text-ink-muted tabular-nums">
                        {formatShortTimestamp(proposal.updated_at)}
                      </span>
                    </PillRow>

                    {proposal.review_note && (
                      <p className="line-clamp-2 text-sm text-bad">{proposal.review_note}</p>
                    )}
                  </div>

                  <ChevronRight className="hidden h-5 w-5 shrink-0 text-ink-muted sm:block" />
                </Link>
              </li>
            )
          })}
        </ul>
      )}
    </div>
  )
}
