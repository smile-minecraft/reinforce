import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../client'
import type { ReviseEntityKind } from '../types'

export const commentKeys = {
  all: ['comments'] as const,
  list: (kind: ReviseEntityKind, id: string) => ['comments', kind, id] as const,
  versions: (kind: ReviseEntityKind, id: string) => ['versions', kind, id] as const,
}

/** Comment threads of one public record; private records answer nothing. */
export function useComments(kind: ReviseEntityKind, id: string | undefined, enabled = true) {
  return useQuery({
    queryKey: commentKeys.list(kind, id ?? ''),
    queryFn: () => api.listComments(kind, id!),
    enabled: Boolean(id) && enabled,
  })
}

export function useCreateComment(kind: ReviseEntityKind, id: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (body: Parameters<typeof api.createComment>[2]) => api.createComment(kind, id, body),
    onSuccess: () => void qc.invalidateQueries({ queryKey: commentKeys.list(kind, id) }),
  })
}

export function useReplyComment() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (input: { threadId: string; body: string }) =>
      api.replyComment(input.threadId, { body: input.body }),
    onSuccess: () => void qc.invalidateQueries({ queryKey: commentKeys.all }),
  })
}

export function useSetCommentResolved() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (input: { threadId: string; resolved: boolean }) =>
      api.setCommentResolved(input.threadId, { resolved: input.resolved }),
    onSuccess: () => void qc.invalidateQueries({ queryKey: commentKeys.all }),
  })
}

export function useUpdateComment() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (input: { messageId: string; body: string }) =>
      api.updateComment(input.messageId, { body: input.body }),
    onSuccess: () => void qc.invalidateQueries({ queryKey: commentKeys.all }),
  })
}

export function useDeleteComment() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (messageId: string) => api.deleteComment(messageId),
    onSuccess: () => void qc.invalidateQueries({ queryKey: commentKeys.all }),
  })
}

/** The version trail of one record, newest first. */
export function useVersions(kind: ReviseEntityKind, id: string | undefined, enabled = true) {
  return useQuery({
    queryKey: commentKeys.versions(kind, id ?? ''),
    queryFn: () => api.listVersions(kind, id!),
    enabled: Boolean(id) && enabled,
  })
}

export function useRestoreVersion(kind: ReviseEntityKind, id: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (input: { version: number; expectedUpdatedAt?: string | null }) =>
      api.restoreVersion(kind, id, input.version, { expected_updated_at: input.expectedUpdatedAt ?? null }),
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: commentKeys.versions(kind, id) })
      void qc.invalidateQueries({ queryKey: ['notes'] })
      void qc.invalidateQueries({ queryKey: ['knowledge_cards'] })
      void qc.invalidateQueries({ queryKey: ['questions'] })
    },
  })
}
