import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../client'
import { authKeys } from './useAuth'

const serverSettingsKey = ['server-settings'] as const

export function useServerSettings(enabled: boolean) {
  return useQuery({ queryKey: serverSettingsKey, queryFn: api.getServerSettings, enabled })
}

export function useUpdateServerSettings() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: api.updateServerSettings,
    onSuccess: (settings) => {
      qc.setQueryData(serverSettingsKey, settings)
      // Site name lives on /api/meta too; refresh it so every surface updates
      // without a reload.
      void qc.invalidateQueries({ queryKey: authKeys.meta })
    },
  })
}
