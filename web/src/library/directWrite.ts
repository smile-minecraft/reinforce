import { useMemo } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { entityKeys } from '../api/hooks/useEntities'
import { useUpdateEntity } from '../api/hooks/useLibrary'
import type { LibraryEntityKind, ReviseableEntity } from '../api/types'
import type { InlineSaveAdapter } from '../editor/inlineRevisionState.ts'
import { buildDirectWriteRequest } from './directWriteModel.ts'

/**
 * Saves an inline editor's draft with `PUT /entities/{kind}/{id}`: the change
 * takes effect at once, and a stale base comes back as a 409 conflict.
 */
export function useDirectWriteAdapter<T extends ReviseableEntity>(
  kind: LibraryEntityKind,
  id: string,
): InlineSaveAdapter<T> {
  const update = useUpdateEntity()
  const queryClient = useQueryClient()
  return useMemo(
    () => ({
      publishable: false,
      save: async (draft: T) =>
        (await update.mutateAsync({ kind, id, body: buildDirectWriteRequest(draft) })) as T,
      reload: () => void queryClient.refetchQueries({ queryKey: entityKeys.detail(kind, id) }),
    }),
    [kind, id, update, queryClient],
  )
}
