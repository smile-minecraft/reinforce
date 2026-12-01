import { useMutation, useQueryClient } from '@tanstack/react-query'
import { api } from '../client'
import { cardKeys } from './useKnowledgeCards'
import { noteKeys } from './useNotes'
import { proposalKeys } from './useProposals'
import { questionKeys } from './useQuestions'
import type { ReviseEntityKind, ReviseEntityRequest } from '../types'

export interface ReviseEntityVariables {
  kind: ReviseEntityKind
  id: string
  body: ReviseEntityRequest
}

export const entityKeys = {
  all: (kind: ReviseEntityKind): readonly [string] => {
    switch (kind) {
      case 'knowledge_card':
        return cardKeys.all
      case 'note':
        return noteKeys.all
      case 'question_card':
        return ['questions']
      case 'exam_set':
        return ['exam_sets']
      case 'question_group':
        return ['question_groups']
    }
  },
  detail: (kind: ReviseEntityKind, id: string): readonly [string, string, string] => {
    switch (kind) {
      case 'knowledge_card':
        return cardKeys.detail(id)
      case 'note':
        return noteKeys.detail(id)
      case 'question_card':
        return questionKeys.detail(id)
      case 'exam_set':
        return questionKeys.examSet(id)
      case 'question_group':
        return ['question_groups', 'detail', id]
    }
  },
}

/** Submits an entity revision and refreshes the entity caches plus proposal queues. */
export function useReviseEntity() {
  const queryClient = useQueryClient()

  return useMutation({
    mutationFn: ({ kind, id, body }: ReviseEntityVariables) =>
      api.reviseEntity(kind, id, body),
    onSuccess: (response, variables) => {
      const detailKey = entityKeys.detail(variables.kind, response.entity.id)
      if (response.published === true) {
        queryClient.setQueryData(detailKey, response.entity)
      } else {
        void queryClient.invalidateQueries({ queryKey: detailKey })
      }
      void queryClient.invalidateQueries({ queryKey: entityKeys.all(variables.kind) })
      void queryClient.invalidateQueries({ queryKey: proposalKeys.all })
    },
  })
}
