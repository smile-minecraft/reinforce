import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../client'
import type {
  ChangePasswordRequest,
  CreateInviteRequest,
  RedeemResetRequest,
  UpdateUserRequest,
} from '../types'

export const accessKeys = {
  invites: ['auth', 'invites'] as const,
  users: ['auth', 'users'] as const,
  user: (id: string) => ['auth', 'users', id] as const,
}

export function useInvites(enabled: boolean) {
  return useQuery({
    queryKey: accessKeys.invites,
    queryFn: api.listInvites,
    enabled,
    retry: false,
  })
}

export function useUsers(enabled: boolean) {
  return useQuery({
    queryKey: accessKeys.users,
    queryFn: api.listUsers,
    enabled,
    retry: false,
  })
}

export function useUser(id: string | null, enabled: boolean) {
  return useQuery({
    queryKey: accessKeys.user(id ?? ''),
    queryFn: () => api.getUser(id ?? ''),
    enabled: enabled && Boolean(id),
    retry: false,
  })
}

export function useCreateInvite() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (body: CreateInviteRequest) => api.createInvite(body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: accessKeys.invites })
    },
  })
}

export function useRevokeInvite() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => api.revokeInvite(id),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: accessKeys.invites })
    },
  })
}

export function useUpdateUser() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({ id, body }: { id: string; body: UpdateUserRequest }) =>
      api.updateUser(id, body),
    onSuccess: (user) => {
      void qc.invalidateQueries({ queryKey: accessKeys.users })
      void qc.invalidateQueries({ queryKey: accessKeys.user(user.user_id) })
    },
  })
}

export function useCreatePasswordResetLink() {
  return useMutation({
    mutationFn: (id: string) => api.createPasswordResetLink(id),
  })
}

export function useRedeemPasswordReset() {
  return useMutation({
    mutationFn: (body: RedeemResetRequest) => api.redeemPasswordReset(body),
  })
}

export function useSetupStatus(enabled: boolean) {
  return useQuery({
    queryKey: ['auth', 'setup'] as const,
    queryFn: api.getSetupStatus,
    enabled,
    retry: false,
  })
}

export function useSetupAdmin() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (body: Parameters<typeof api.setupAdmin>[0]) => api.setupAdmin(body),
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: ['auth'] })
    },
  })
}

export function useRevokeUserSessions() {
  return useMutation({
    mutationFn: (id: string) => api.revokeUserSessions(id),
  })
}

export function useChangePassword() {
  return useMutation({
    mutationFn: (body: ChangePasswordRequest) => api.changePassword(body),
  })
}
