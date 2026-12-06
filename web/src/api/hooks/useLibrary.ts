import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../client'
import type {
  CreateEntityRequest,
  CreateLibraryFolderRequest,
  LibraryEntityKind,
  ReviseableEntity,
  UpdateEntityRequest,
  UpdateLibraryFolderRequest,
} from '../types'
import { entityKeys } from './useEntities'

export const libraryKeys = {
  tree: ['library', 'tree'] as const,
}

export function useLibraryTree() {
  return useQuery({ queryKey: libraryKeys.tree, queryFn: api.getLibraryTree })
}

function useInvalidateLibrary() {
  const queryClient = useQueryClient()
  return (kind?: LibraryEntityKind) => {
    void queryClient.invalidateQueries({ queryKey: libraryKeys.tree })
    if (kind) void queryClient.invalidateQueries({ queryKey: entityKeys.all(kind) })
    void queryClient.invalidateQueries({ queryKey: ['search'] })
  }
}

export function useCreateLibraryFolder() {
  const invalidate = useInvalidateLibrary()
  return useMutation({
    mutationFn: (body: CreateLibraryFolderRequest) => api.createLibraryFolder(body),
    onSuccess: () => invalidate(),
  })
}

export function useUpdateLibraryFolder() {
  const invalidate = useInvalidateLibrary()
  return useMutation({
    mutationFn: ({ id, body }: { id: string; body: UpdateLibraryFolderRequest }) =>
      api.updateLibraryFolder(id, body),
    onSuccess: () => invalidate(),
  })
}

export function useDeleteLibraryFolder() {
  const invalidate = useInvalidateLibrary()
  return useMutation({
    mutationFn: (id: string) => api.deleteLibraryFolder(id),
    onSuccess: () => invalidate(),
  })
}

/** Creates private content owned by the signed-in account. */
export function useCreateEntity() {
  const queryClient = useQueryClient()
  const invalidate = useInvalidateLibrary()
  return useMutation({
    mutationFn: (body: CreateEntityRequest) => api.createEntity(body),
    onSuccess: (entity, variables) => {
      queryClient.setQueryData(entityKeys.detail(variables.kind, entity.id), entity)
      invalidate(variables.kind)
      if (variables.kind === 'question_card') {
        void queryClient.invalidateQueries({ queryKey: ['exam_sets'] })
      }
    },
  })
}

export interface UpdateEntityVariables {
  kind: LibraryEntityKind
  id: string
  body: UpdateEntityRequest
}

/** Writes a record directly; a stale `expected_updated_at` rejects with 409. */
export function useUpdateEntity() {
  const queryClient = useQueryClient()
  const invalidate = useInvalidateLibrary()
  return useMutation({
    mutationFn: ({ kind, id, body }: UpdateEntityVariables) =>
      api.updateEntity<ReviseableEntity>(kind, id, body),
    onSuccess: (entity, variables) => {
      queryClient.setQueryData(entityKeys.detail(variables.kind, variables.id), entity)
      invalidate(variables.kind)
    },
  })
}

export function useDeleteEntity() {
  const queryClient = useQueryClient()
  const invalidate = useInvalidateLibrary()
  return useMutation({
    mutationFn: ({ kind, id }: { kind: LibraryEntityKind; id: string }) =>
      api.deleteEntity(kind, id),
    onSuccess: (_result, variables) => {
      queryClient.removeQueries({ queryKey: entityKeys.detail(variables.kind, variables.id) })
      invalidate(variables.kind)
    },
  })
}
