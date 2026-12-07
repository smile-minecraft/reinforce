import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../client'
import { applyPinAdjustments } from '../../triage/pinAdjust'
import type {
  AdjustPinsRequest,
  Proposal,
  ProposalStatus,
  ReviseEntityKind,
  UpdateOperationRequest,
} from '../types'

export const proposalKeys = {
  all: ['proposals'] as const,
  list: (status: ProposalStatus, mine = false) => ['proposals', 'list', status, mine] as const,
  detail: (id: string) => ['proposals', 'detail', id] as const,
}

/** The review queue, or with `mine` the caller's own requests. */
export function useProposals(status: ProposalStatus = 'pending', options: { mine?: boolean; enabled?: boolean } = {}) {
  const mine = options.mine ?? false
  return useQuery({
    queryKey: proposalKeys.list(status, mine),
    queryFn: () => api.listProposals({ status, mine }),
    enabled: options.enabled ?? true,
  })
}

export function useProposal(id: string | undefined) {
  return useQuery({
    queryKey: proposalKeys.detail(id ?? ''),
    queryFn: () => api.getProposal(id!),
    enabled: Boolean(id),
  })
}

/**
 * Approval moves content between private and public, so every read that
 * carries visibility or `can` is stale afterwards, not only the queue.
 */
function invalidateAfterDecision(queryClient: ReturnType<typeof useQueryClient>, updated: Proposal) {
  queryClient.setQueryData<Proposal>(proposalKeys.detail(updated.id), updated)
  void queryClient.invalidateQueries({ queryKey: proposalKeys.all })
}

export function useApproveProposal() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({
      id,
      expectedUpdatedAt,
      verify,
    }: {
      id: string
      expectedUpdatedAt: string
      verify: boolean
    }) => api.approveProposal(id, { expected_updated_at: expectedUpdatedAt, verify }),
    onSuccess: (updated) => {
      invalidateAfterDecision(queryClient, updated)
      // Approved content is public now: libraries and record pages must re-read it.
      void queryClient.invalidateQueries({
        predicate: (query) => query.queryKey[0] !== 'proposals',
      })
    },
  })
}

export function useRejectProposal() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, reviewNote }: { id: string; reviewNote: string }) =>
      api.rejectProposal(id, { review_note: reviewNote }),
    onSuccess: (updated) => invalidateAfterDecision(queryClient, updated),
  })
}

export function useWithdrawProposal() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => api.withdrawProposal(id),
    onSuccess: (updated) => invalidateAfterDecision(queryClient, updated),
  })
}

/** Sends a private record for review; sending again replaces a pending request. */
export function usePublishEntity() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ kind, id }: { kind: ReviseEntityKind; id: string }) =>
      api.publishEntity(kind, id),
    onSuccess: (created) => invalidateAfterDecision(queryClient, created),
  })
}

export function useAdjustProposalPins() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, body }: { id: string; body: AdjustPinsRequest }) =>
      api.adjustProposalPins(id, body),
    onSuccess: (_res, variables) => {
      queryClient.setQueryData<Proposal>(proposalKeys.detail(variables.id), (prev) => {
        if (!prev) return prev
        const next = structuredClone(prev)
        applyPinAdjustments(next.payload.operations, variables.body)
        return next
      })
      void queryClient.invalidateQueries({ queryKey: proposalKeys.detail(variables.id) })
    },
  })
}

export function useUpdateProposalOperation() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({
      id,
      index,
      body,
    }: {
      id: string
      index: number
      body: UpdateOperationRequest
    }) => api.updateProposalOperation(id, index, body),
    onSuccess: (updated) => {
      queryClient.setQueryData<Proposal>(proposalKeys.detail(updated.id), updated)
      void queryClient.invalidateQueries({ queryKey: proposalKeys.all })
    },
  })
}
