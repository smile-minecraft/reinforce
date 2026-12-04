import { useMemo } from 'react'
import { useKnowledgeCards } from './useKnowledgeCards'
import { useNotes } from './useNotes'
import { useExamSets } from './useQuestions'
import { useSubjectGroups } from './useSubjectGroups'

export interface CatalogSubjects {
  /** Subject names a grant may target, in name order. */
  subjects: string[]
  isLoading: boolean
}

/**
 * Every subject this instance knows about: the ones that hold content (notes,
 * cards or exam sets) plus the ones a subject group names, so access can be
 * granted before the first note of a subject exists.
 */
export function useCatalogSubjects(): CatalogSubjects {
  const notes = useNotes()
  const cards = useKnowledgeCards()
  const examSets = useExamSets()
  const groups = useSubjectGroups()

  const subjects = useMemo(() => {
    const seen = new Set<string>()
    for (const note of notes.data ?? []) seen.add(note.subject)
    for (const card of cards.data ?? []) seen.add(card.subject)
    for (const exam of examSets.data ?? []) seen.add(exam.subject)
    for (const group of groups.data ?? []) {
      for (const subject of group.subjects) seen.add(subject)
    }
    return Array.from(seen).sort((a, b) => a.localeCompare(b))
  }, [notes.data, cards.data, examSets.data, groups.data])

  return {
    subjects,
    isLoading: notes.isLoading || cards.isLoading || examSets.isLoading || groups.isLoading,
  }
}
