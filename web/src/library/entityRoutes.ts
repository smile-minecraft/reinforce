import type { LibraryEntityKind } from '../api/types'

/** Reading page of a record. */
export function entityPath(kind: LibraryEntityKind, id: string): string {
  const encoded = encodeURIComponent(id)
  switch (kind) {
    case 'note':
      return `/notes/${encoded}`
    case 'knowledge_card':
      return `/cards/${encoded}`
    case 'exam_set':
      return `/exam-sets/${encoded}`
    case 'question_card':
      return `/questions/${encoded}`
    case 'question_group':
      return `/question-groups/${encoded}`
  }
}

export function entityTabKind(kind: LibraryEntityKind) {
  switch (kind) {
    case 'note':
      return 'note' as const
    case 'knowledge_card':
      return 'card' as const
    case 'exam_set':
      return 'examSet' as const
    case 'question_card':
      return 'question' as const
    case 'question_group':
      return 'questionGroup' as const
  }
}
