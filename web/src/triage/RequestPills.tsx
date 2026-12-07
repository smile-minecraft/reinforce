import { useTranslation } from 'react-i18next'
import type { Proposal } from '../api/types'
import { Pill } from '../components/Pill'
import { proposalChangesExisting, proposalStatusTone, submitterOf } from './proposalHelpers'

/**
 * The tags every request shows: its state, whether it is new content or a
 * change, whether it went stale, and who sent it (by name, never by id).
 */
export function RequestPills({
  proposal,
  viewerId,
  showStatus = true,
  showSubmitter = true,
}: {
  proposal: Proposal
  viewerId: string | null | undefined
  showStatus?: boolean
  showSubmitter?: boolean
}) {
  const { t } = useTranslation()
  const submitter = submitterOf(proposal)
  const own = Boolean(viewerId) && submitter.id === viewerId
  const name = own
    ? t('review.you')
    : submitter.display_name || t('review.unknownAccount')
  return (
    <>
      {showStatus && (
        <Pill tone={proposalStatusTone(proposal.status)}>{t(`triage.status.${proposal.status}`)}</Pill>
      )}
      {proposal.status === 'pending' && proposal.outdated && (
        <Pill tone="bad" title={t('review.outdatedHint')}>
          {t('review.outdated')}
        </Pill>
      )}
      <Pill tone="info">
        {proposalChangesExisting(proposal) ? t('review.kindChange') : t('review.kindNew')}
      </Pill>
      {showSubmitter && (
        <Pill tone={own ? 'accent' : 'neutral'}>{t('review.sentBy', { name })}</Pill>
      )}
      {showSubmitter && submitter.via_token && (
        <Pill title={t('review.viaAgentHint')}>{t('review.viaAgent')}</Pill>
      )}
    </>
  )
}
