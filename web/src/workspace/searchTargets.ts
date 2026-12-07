import type { LibraryEntityKind, SearchResult } from '../api/types'
import { entityPath, entityTabKind } from '../library/entityRoutes.ts'
import { questionStemTitle, type WorkspaceTabKind } from './workspaceLogic.ts'

/**
 * A search result a reader can open. The server search answers notes, knowledge
 * cards and questions; the mock also answers exam sets and their question
 * groups, so both links can be tried while the paper search stays as it is.
 */
export type SearchHit =
  | SearchResult
  | { kind: 'question_group'; id: string; title: string | null }
  | { kind: 'exam_set'; id: string; title: string }

/** Where a search result opens: the workspace tab and the reading page behind it. */
export interface SearchTarget {
  /** Tab id, the same shape the reading pages store for this entity. */
  tabId: string
  kind: WorkspaceTabKind
  path: string
  /** Name for the tab and the row; null while the record has no title yet. */
  title: string | null
  /** Pill text that names the kind of result. */
  labelKey: string
  /** What the row and the tab say when the record has no title of its own. */
  untitledKey: string
}

const LABEL_KEYS: Record<LibraryEntityKind, string> = {
  note: 'reading.kindNote',
  knowledge_card: 'reading.kindCard',
  question_card: 'reading.kindQuestion',
  question_group: 'reading.kindGroup',
  exam_set: 'reading.kindExamSet',
}

const UNTITLED_KEYS: Record<LibraryEntityKind, string> = {
  note: 'reading.missingTitle',
  knowledge_card: 'reading.missingTitle',
  question_card: 'reading.kindQuestion',
  question_group: 'questionPages.group.untitled',
  exam_set: 'reading.missingTitle',
}

/** The title a hit carries; a question is named by its stem text. */
function hitTitle(hit: SearchHit): string | null {
  if (hit.kind === 'question_card') return questionStemTitle(hit.title) || null
  return hit.title ?? null
}

/**
 * The reading page a search result opens. Every kind resolves through the route
 * table the reading pages use, so a hit lands on its own reader with its own
 * name in the tab bar.
 */
export function searchHitTarget(hit: SearchHit): SearchTarget {
  const kind = hit.kind
  return {
    tabId: `${entityTabKind(kind)}:${hit.id}`,
    kind: entityTabKind(kind),
    path: entityPath(kind, hit.id),
    title: hitTitle(hit),
    labelKey: LABEL_KEYS[kind],
    untitledKey: UNTITLED_KEYS[kind],
  }
}
