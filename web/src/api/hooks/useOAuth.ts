import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../client'

export const oauthKeys = {
  meta: ['oauth', 'meta'] as const,
  grants: ['oauth', 'grants'] as const,
  clients: ['oauth', 'clients'] as const,
  context: (search: string) => ['oauth', 'authorize', 'context', search] as const,
}

export function useOAuthAuthorizeContext(search: string) {
  return useQuery({
    queryKey: oauthKeys.context(search),
    queryFn: () => api.getOAuthAuthorizeContext(search),
    enabled: Boolean(search),
    retry: false,
  })
}

export function useSubmitOAuthAuthorization() {
  return useMutation({ mutationFn: api.submitOAuthAuthorization })
}

export function useOAuthMeta() {
  return useQuery({
    queryKey: oauthKeys.meta,
    queryFn: api.getOAuthMeta,
    retry: false,
  })
}

export function useOAuthGrants() {
  return useQuery({
    queryKey: oauthKeys.grants,
    queryFn: api.listOAuthGrants,
    retry: false,
  })
}

export function useRevokeOAuthGrant() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: api.revokeOAuthGrant,
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: oauthKeys.grants })
    },
  })
}

export function useOAuthClients() {
  return useQuery({
    queryKey: oauthKeys.clients,
    queryFn: api.listOAuthClients,
    retry: false,
  })
}

export function useCreateOAuthClient() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: api.createOAuthClient,
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: oauthKeys.clients })
    },
  })
}

export function useDeleteOAuthClient() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: api.deleteOAuthClient,
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: oauthKeys.clients })
    },
  })
}
