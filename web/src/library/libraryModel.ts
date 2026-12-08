import type { LibraryEntry, LibraryFolder, LibraryTree } from '../api/types.ts'

export interface MineExam {
  exam: LibraryEntry
  questions: LibraryEntry[]
}

export interface MineSubject {
  name: string
  notes: LibraryEntry[]
  cards: LibraryEntry[]
  exams: MineExam[]
  /** Questions outside any exam set. */
  questions: LibraryEntry[]
  /** Every question id in the subject, for a practice session. */
  questionIds: string[]
}

export interface MineFolder {
  folder: LibraryFolder
  children: MineFolder[]
  subjects: MineSubject[]
}

export interface MineModel {
  folders: MineFolder[]
  ungrouped: MineSubject[]
  subjectNames: string[]
  isEmpty: boolean
}

function byTitle(a: LibraryEntry, b: LibraryEntry): number {
  return a.title.localeCompare(b.title)
}

function bySortOrder(a: LibraryFolder, b: LibraryFolder): number {
  return a.sort_order - b.sort_order || a.name.localeCompare(b.name)
}

function buildSubject(name: string, entries: LibraryEntry[]): MineSubject {
  const own = entries.filter((entry) => entry.subject === name)
  const examEntries = own.filter((entry) => entry.kind === 'exam_set').sort(byTitle)
  const examIds = new Set(examEntries.map((exam) => exam.id))
  const questions = own.filter((entry) => entry.kind === 'question_card')
  return {
    name,
    notes: own.filter((entry) => entry.kind === 'note').sort(byTitle),
    cards: own.filter((entry) => entry.kind === 'knowledge_card').sort(byTitle),
    exams: examEntries.map((exam) => ({
      exam,
      questions: questions.filter((question) => question.exam_set_id === exam.id),
    })),
    questions: questions.filter(
      (question) => !question.exam_set_id || !examIds.has(question.exam_set_id),
    ),
    questionIds: questions.map((question) => question.id),
  }
}

/**
 * Arranges one account's private library: folders nest, each subject sits in
 * the first folder that lists it, and subjects no folder lists stay ungrouped.
 * A subject named by a folder appears even before it holds any content.
 */
export function buildMineTree(tree: LibraryTree): MineModel {
  // A malformed tree response must never blank the page: treat missing or
  // non-array folders/entries as empty instead of iterating undefined.
  const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : [])
  const rawEntries = list(tree?.entries)
  const folders = [...(list(tree?.folders) as LibraryFolder[])].sort(bySortOrder)
  const entries = rawEntries as LibraryEntry[]
  const placed = new Map<string, string>()
  for (const folder of folders) {
    for (const subject of folder.subjects) if (!placed.has(subject)) placed.set(subject, folder.id)
  }
  const knownIds = new Set(folders.map((folder) => folder.id))
  const subjectNames = Array.from(
    new Set([...entries.map((entry) => entry.subject), ...placed.keys()]),
  ).sort((a, b) => a.localeCompare(b))

  function build(parentId: string | null, seen: Set<string>): MineFolder[] {
    return folders
      .filter((folder) =>
        parentId === null
          ? folder.parent_id === null || !knownIds.has(folder.parent_id)
          : folder.parent_id === parentId,
      )
      .filter((folder) => !seen.has(folder.id))
      .map((folder) => {
        const nextSeen = new Set(seen).add(folder.id)
        return {
          folder,
          children: build(folder.id, nextSeen),
          subjects: subjectNames
            .filter((name) => placed.get(name) === folder.id)
            .map((name) => buildSubject(name, entries)),
        }
      })
  }

  return {
    folders: build(null, new Set()),
    ungrouped: subjectNames
      .filter((name) => !placed.has(name))
      .map((name) => buildSubject(name, entries)),
    subjectNames,
    isEmpty: folders.length === 0 && entries.length === 0,
  }
}

/** Ids of every folder, for opening the whole tree on a first visit. */
export function mineFolderIds(folders: MineFolder[]): string[] {
  return folders.flatMap((node) => [node.folder.id, ...mineFolderIds(node.children)])
}
