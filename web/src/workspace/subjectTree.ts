import type {
  ExamSet,
  KnowledgeCard,
  Note,
  OutlineNode,
  QuestionCard,
  SubjectGroup,
} from '../api/types'
import { buildSubjectGroupTree, type SubjectGroupNode } from './workspaceLogic.ts'

// ---------------------------------------------------------------------------
// 1. Subject folders shared by the home tree and the right sidebar tree
// ---------------------------------------------------------------------------

/**
 * One subject group as a reading folder: its nested groups, the subjects it
 * owns, and everything its descendants resolve to (used by the sidebar's
 * "review this group" action).
 */
export interface SubjectFolderNode {
  id: string
  name: string
  depth: number
  group: SubjectGroup
  resolvedSubjects: string[]
  /** Subjects listed on this group that actually have content, in name order. */
  subjects: string[]
  children: SubjectFolderNode[]
}

/**
 * Groups as nested folders. Only subjects the reader can see are kept, so a
 * group naming a deleted subject never renders an empty branch. The order is
 * the sidebar's order (`sort_order`, then name), because both trees read it
 * from here.
 */
export function buildSubjectFolders(
  groups: SubjectGroup[],
  subjects: readonly string[],
): SubjectFolderNode[] {
  const known = new Set(subjects)
  const toFolder = (node: SubjectGroupNode): SubjectFolderNode => ({
    id: node.group.id,
    name: node.group.name,
    depth: node.depth,
    group: node.group,
    resolvedSubjects: node.resolvedSubjects,
    subjects: node.group.subjects.filter((subject) => known.has(subject)).sort(compareText),
    children: node.children.map(toFolder),
  })
  return buildSubjectGroupTree(groups).map(toFolder)
}

/**
 * Ids of the folders a reader can see right now, in the order the tree shows
 * them: a closed folder keeps its children out of the list, exactly as the
 * sidebar renders it. The roving tab stop needs this to know which rows exist.
 */
export function visibleSubjectFolderIds(
  nodes: readonly SubjectFolderNode[],
  isCollapsed: (id: string) => boolean,
): string[] {
  const ids: string[] = []
  const walk = (list: readonly SubjectFolderNode[]) => {
    for (const node of list) {
      ids.push(node.id)
      if (!isCollapsed(node.id)) walk(node.children)
    }
  }
  walk(nodes)
  return ids
}

/** Depth-first folder order; works for both folder shapes the trees read. */
export function flattenSubjectFolders<T extends { children: T[] }>(nodes: T[]): T[] {
  const out: T[] = []
  const walk = (list: T[]) => {
    for (const node of list) {
      out.push(node)
      walk(node.children)
    }
  }
  walk(nodes)
  return out
}

function compareText(a: string, b: string): number {
  return a.localeCompare(b)
}

// ---------------------------------------------------------------------------
// 2. Notes -> sections -> knowledge cards
// ---------------------------------------------------------------------------

/** One knowledge card reference as the tree shows it. */
export interface SubjectTreeCardRef {
  cardId: string
  /** `null` when the card is not in the loaded list (removed or not visible). */
  title: string | null
}

export interface SubjectTreeSection {
  id: string
  heading: string
  /** Subsections, in outline order. */
  children: SubjectTreeSection[]
  /** Cards this section links directly. */
  cards: SubjectTreeCardRef[]
  cardCount: number
}

export interface SubjectTreeNote {
  id: string
  title: string
  /** Cards linked straight from the note, outside any section. */
  cards: SubjectTreeCardRef[]
  sections: SubjectTreeSection[]
  cardCount: number
}

/** Every card a note's outline links, in reading order. */
export function noteCardIds(note: Note): string[] {
  const ids: string[] = []
  const walk = (nodes: OutlineNode[]) => {
    for (const node of nodes) {
      if (node.type === 'card_ref') ids.push(node.card_id)
      else walk(node.children)
    }
  }
  walk(note.outline)
  return ids
}

function buildNote(note: Note, cardsById: Map<string, KnowledgeCard>): SubjectTreeNote {
  const cardRef = (cardId: string): SubjectTreeCardRef => ({
    cardId,
    title: cardsById.get(cardId)?.title ?? null,
  })

  const buildSections = (nodes: OutlineNode[], path: string): SubjectTreeSection[] => {
    const sections: SubjectTreeSection[] = []
    nodes.forEach((node, index) => {
      if (node.type !== 'section') return
      const id = `${path}.${index}`
      const children = buildSections(node.children, id)
      const cards = node.children
        .filter((child): child is Extract<OutlineNode, { type: 'card_ref' }> => child.type === 'card_ref')
        .map((child) => cardRef(child.card_id))
      sections.push({
        id,
        heading: node.heading,
        children,
        cards,
        cardCount:
          cards.length + children.reduce((total, child) => total + child.cardCount, 0),
      })
    })
    return sections
  }

  const sections = buildSections(note.outline, note.id)
  const cards = note.outline
    .filter((node): node is Extract<OutlineNode, { type: 'card_ref' }> => node.type === 'card_ref')
    .map((node) => cardRef(node.card_id))

  return {
    id: note.id,
    title: note.title,
    cards,
    sections,
    cardCount:
      cards.length +
      sections.reduce((total, section) => total + section.cardCount, 0),
  }
}

// ---------------------------------------------------------------------------
// 3. The home reading tree
// ---------------------------------------------------------------------------

export interface SubjectTreeSubject {
  subject: string
  notes: SubjectTreeNote[]
  /** Cards of this subject that no note links, so they get their own folder. */
  orphanCards: SubjectTreeCardRef[]
  noteCount: number
  cardCount: number
}

export interface SubjectTreeFolder {
  id: string
  name: string
  depth: number
  resolvedSubjects: string[]
  subjects: SubjectTreeSubject[]
  children: SubjectTreeFolder[]
}

export interface SubjectTreeModel {
  folders: SubjectTreeFolder[]
  /** Subjects that belong to no group. */
  ungrouped: SubjectTreeSubject[]
  noteCount: number
  cardCount: number
  isEmpty: boolean
}

export interface SubjectTreeInput {
  groups: SubjectGroup[]
  /** Every subject that has notes or cards. */
  subjects: readonly string[]
  notes: Note[]
  cards: KnowledgeCard[]
  /** Restricts the tree to these subjects, e.g. while one group is selected. */
  restrictTo?: readonly string[] | null
}

/**
 * The single-column reading tree: subject groups -> subjects -> notes ->
 * outline sections -> knowledge cards, plus each subject's cards that no note
 * links. Cards never appear twice: a card that a note links only shows there.
 */
export function buildSubjectTree(input: SubjectTreeInput): SubjectTreeModel {
  const restrict = input.restrictTo ? new Set(input.restrictTo) : null
  const subjects = Array.from(new Set(input.subjects))
    .filter((subject) => !restrict || restrict.has(subject))
    .sort(compareText)

  const cardsById = new Map(input.cards.map((card) => [card.id, card]))
  const linked = new Set<string>()
  for (const note of input.notes) {
    for (const cardId of noteCardIds(note)) linked.add(cardId)
  }

  const bySubject = new Map<string, SubjectTreeSubject>()
  for (const subject of subjects) {
    const notes = input.notes
      .filter((note) => note.subject === subject)
      .map((note) => buildNote(note, cardsById))
      .sort((a, b) => compareText(a.title, b.title) || compareText(a.id, b.id))
    const orphanCards = input.cards
      .filter((card) => card.subject === subject && !linked.has(card.id))
      .map((card) => ({ cardId: card.id, title: card.title }))
      .sort((a, b) => compareText(a.title ?? '', b.title ?? '') || compareText(a.cardId, b.cardId))
    bySubject.set(subject, {
      subject,
      notes,
      orphanCards,
      noteCount: notes.length,
      cardCount:
        notes.reduce((total, note) => total + note.cardCount, 0) + orphanCards.length,
    })
  }

  const folders = buildSubjectFolders(input.groups, subjects)
  const grouped = new Set<string>()
  for (const folder of flattenSubjectFolders(folders)) {
    for (const subject of folder.subjects) grouped.add(subject)
  }

  const toBranch = (folder: SubjectFolderNode): SubjectTreeFolder => ({
    id: folder.id,
    name: folder.name,
    depth: folder.depth,
    resolvedSubjects: folder.resolvedSubjects,
    subjects: folder.subjects
      .map((subject) => bySubject.get(subject))
      .filter((subject): subject is SubjectTreeSubject => Boolean(subject)),
    children: folder.children.map(toBranch).filter(hasContent),
  })

  const branches = folders.map(toBranch).filter(hasContent)
  const ungrouped = subjects
    .filter((subject) => !grouped.has(subject))
    .map((subject) => bySubject.get(subject))
    .filter((subject): subject is SubjectTreeSubject => Boolean(subject))

  let noteCount = 0
  let cardCount = 0
  for (const subject of bySubject.values()) {
    noteCount += subject.noteCount
    cardCount += subject.cardCount
  }

  return {
    folders: branches,
    ungrouped,
    noteCount,
    cardCount,
    isEmpty: branches.length === 0 && ungrouped.length === 0,
  }
}

/** A folder with no subjects and no filled descendants would render as an empty shell. */
function hasContent(folder: SubjectTreeFolder): boolean {
  return folder.subjects.length > 0 || folder.children.length > 0
}

// ---------------------------------------------------------------------------
// 4. Exams -> question groups -> questions under one subject
// ---------------------------------------------------------------------------

export interface SubjectExamGroup {
  groupId: string
  questionIds: string[]
}

export interface SubjectExamBranch {
  examSetId: string
  /** Groups that hold questions, in first-appearance order. */
  groups: SubjectExamGroup[]
  /** Questions of this exam that belong to no group. */
  looseQuestionIds: string[]
  questionCount: number
}

export interface SubjectExamTree {
  branches: SubjectExamBranch[]
  /** Questions that belong to no exam set. */
  looseQuestionIds: string[]
}

/**
 * Splits one subject's questions over its exam sets and their question groups.
 * Exam sets stay even when they hold no questions yet, so a reader can still
 * open them.
 */
export function buildSubjectExamTree(
  examSets: readonly ExamSet[],
  questions: readonly QuestionCard[],
): SubjectExamTree {
  const sortedExams = [...examSets].sort(
    (a, b) =>
      (b.exam_year ?? Number.NEGATIVE_INFINITY) - (a.exam_year ?? Number.NEGATIVE_INFINITY) ||
      compareText(a.title, b.title) ||
      compareText(a.id, b.id),
  )

  const byExam = new Map<string, QuestionCard[]>()
  const looseQuestionIds: string[] = []
  for (const question of questions) {
    if (!question.exam_set_id) {
      looseQuestionIds.push(question.id)
      continue
    }
    const list = byExam.get(question.exam_set_id) ?? []
    list.push(question)
    byExam.set(question.exam_set_id, list)
  }

  const branches = sortedExams.map((exam): SubjectExamBranch => {
    const list = byExam.get(exam.id) ?? []
    const groups: SubjectExamGroup[] = []
    const byGroup = new Map<string, SubjectExamGroup>()
    const loose: string[] = []
    for (const question of list) {
      const groupId = question.question_group_id
      if (!groupId) {
        loose.push(question.id)
        continue
      }
      const existing = byGroup.get(groupId)
      if (existing) {
        existing.questionIds.push(question.id)
      } else {
        const group: SubjectExamGroup = { groupId, questionIds: [question.id] }
        byGroup.set(groupId, group)
        groups.push(group)
      }
    }
    return {
      examSetId: exam.id,
      groups,
      looseQuestionIds: loose,
      questionCount: list.length,
    }
  })

  return { branches, looseQuestionIds }
}

// ---------------------------------------------------------------------------
// 5. Remembering which folders are open
// ---------------------------------------------------------------------------

export const SUBJECT_TREE_STORAGE_KEY = 'reinforce:readingHome:expanded'

/** The slice of `localStorage` the tree needs; tests pass a fake. */
export interface KeyValueStore {
  getItem(key: string): string | null
  setItem(key: string, value: string): void
}

/** `localStorage` when the browser allows it, otherwise `null`. */
export function browserStore(): KeyValueStore | null {
  try {
    if (typeof window === 'undefined') return null
    const store = window.localStorage
    // Reading one key is the only way to notice storage that throws on access.
    store.getItem(SUBJECT_TREE_STORAGE_KEY)
    return store
  } catch {
    return null
  }
}

/**
 * Expanded ids from storage. `null` means there is no usable saved state at all
 * (no storage, no key, or garbage), so the caller may fall back to defaults;
 * an empty set means the reader collapsed everything and that choice stands.
 */
export function readExpandedIds(
  store: KeyValueStore | null,
  key: string = SUBJECT_TREE_STORAGE_KEY,
): Set<string> | null {
  if (!store) return null
  try {
    const raw = store.getItem(key)
    if (!raw) return null
    const parsed: unknown = JSON.parse(raw)
    if (!Array.isArray(parsed)) return null
    return new Set(parsed.filter((value): value is string => typeof value === 'string'))
  } catch {
    return null
  }
}

export function writeExpandedIds(
  store: KeyValueStore | null,
  ids: Iterable<string>,
  key: string = SUBJECT_TREE_STORAGE_KEY,
): void {
  if (!store) return
  try {
    store.setItem(key, JSON.stringify(Array.from(ids)))
  } catch {
    // A full or disabled storage must not break the tree.
  }
}
