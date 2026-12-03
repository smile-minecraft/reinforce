import type {
  Confidence,
  ExamSetMeta,
  QuestionCard,
  QuestionGroup,
  SubjectGroup,
} from '../api/types'
import { plainText } from '../blocks/plainText.ts'

// ---------------------------------------------------------------------------
// 1. Multi-tab workspace state
// ---------------------------------------------------------------------------

export type WorkspaceTabKind =
  | 'home'
  | 'note'
  | 'card'
  | 'question'
  | 'questionGroup'
  | 'examSet'
  | 'edit'
  | 'study'
  | 'session'
  | 'analytics'
  | 'triage'
  | 'export'
  | 'agents'
  | 'access'
  | 'settings'
  | 'login'

/** Entity kinds that can be revised through /edit/:kind/:id. */
const EDITABLE_ENTITY_KINDS = [
  'knowledge_card',
  'question_card',
  'note',
  'exam_set',
  'question_group',
] as const

type EditableEntityKind = (typeof EDITABLE_ENTITY_KINDS)[number]

function isEditableEntityKind(value: string): value is EditableEntityKind {
  return (EDITABLE_ENTITY_KINDS as readonly string[]).includes(value)
}

/** Separator used when a short identity hint is appended to a tab or page title. */
const TITLE_JOINER = ' · '

/**
 * Short, stable slice of a route entity id. Entity ids are time-ordered
 * (ULID-like), so the tail is the part that differs between two entities.
 */
export function routeIdHint(rawId: string): string {
  const id = rawId.trim()
  const hint = id.length <= 8 ? id : id.slice(-8)
  // A slice can start mid-separator; drop it so the hint reads as an id, not a typo.
  return hint.replace(/^[-:_.\s]+/, '')
}

/** A tab title that still names which entity it belongs to before (or without)
 *  the loaded entity title, so several tabs of the same kind stay readable. */
function entityTabTitle(label: string, id: string): string {
  const hint = routeIdHint(id)
  return hint ? `${label}${TITLE_JOINER}${hint}` : label
}

/** How much of a stem a tab title or list row may show before it truncates. */
const STEM_TITLE_LIMIT = 72

/**
 * A question has no title of its own, so its stem names it in the tab bar and
 * in the browser tab. A stem-less question falls back to its number or id.
 */
export function questionTitle(question: QuestionCard): string {
  const text = plainText(question.stem_blocks).trim()
  if (text) {
    return text.length > STEM_TITLE_LIMIT ? `${text.slice(0, STEM_TITLE_LIMIT)}…` : text
  }
  return question.question_no === null
    ? routeIdHint(question.id)
    : `#${question.question_no}`
}

/** Browser tab title for the active workspace tab, e.g. `Home · Reinforce`. */
export function documentTitleFor(pageTitle: string, appName: string): string {
  const title = pageTitle.trim()
  return title ? `${title}${TITLE_JOINER}${appName}` : appName
}

export interface WorkspaceTab {
  id: string
  kind: WorkspaceTabKind
  path: string
  title: string
}

export function localizedBuiltinTitle(
  tabId: string,
  t: (key: string) => string,
): string | null {
  switch (tabId) {
    case 'home':
      return t('workspace.tabs.home')
    case 'edit':
      return t('workspace.tabs.edit')
    case 'study':
      return t('workspace.tabs.study')
    case 'analytics':
      return t('workspace.tabs.analytics')
    case 'export':
      return t('workspace.tabs.export')
    case 'agents':
      return t('nav.agents')
    case 'access':
      return t('nav.access')
    case 'settings':
      return t('workspace.tabs.settings')
    case 'login':
      return t('nav.signIn')
    default:
      return null
  }
}

export function routeToTabDescriptor(
  pathname: string,
  t: (key: string) => string,
): WorkspaceTab {
  if (pathname === '/' || pathname === '') {
    return { id: 'home', kind: 'home', path: '/', title: t('workspace.tabs.home') }
  }
  const noteMatch = pathname.match(/^\/notes\/([^/]+)$/)
  if (noteMatch) {
    const id = decodeURIComponent(noteMatch[1])
    return {
      id: `note:${id}`,
      kind: 'note',
      path: pathname,
      title: entityTabTitle(t('workspace.tabs.note'), id),
    }
  }
  const cardMatch = pathname.match(/^\/cards\/([^/]+)$/)
  if (cardMatch) {
    const id = decodeURIComponent(cardMatch[1])
    return {
      id: `card:${id}`,
      kind: 'card',
      path: pathname,
      title: entityTabTitle(t('workspace.tabs.card'), id),
    }
  }
  const questionMatch = pathname.match(/^\/questions\/([^/]+)$/)
  if (questionMatch) {
    const id = decodeURIComponent(questionMatch[1])
    return {
      id: `question:${id}`,
      kind: 'question',
      path: pathname,
      title: entityTabTitle(t('workspace.tabs.question'), id),
    }
  }
  const questionGroupMatch = pathname.match(/^\/question-groups\/([^/]+)$/)
  if (questionGroupMatch) {
    const id = decodeURIComponent(questionGroupMatch[1])
    return {
      id: `questionGroup:${id}`,
      kind: 'questionGroup',
      path: pathname,
      title: entityTabTitle(t('workspace.tabs.questionGroup'), id),
    }
  }
  const examSetMatch = pathname.match(/^\/exam-sets\/([^/]+)$/)
  if (examSetMatch) {
    const id = decodeURIComponent(examSetMatch[1])
    return {
      id: `examSet:${id}`,
      kind: 'examSet',
      path: pathname,
      title: entityTabTitle(t('workspace.tabs.examSet'), id),
    }
  }
  const sessionMatch = pathname.match(/^\/study\/session\/([^/]+)$/)
  if (sessionMatch) {
    const id = decodeURIComponent(sessionMatch[1])
    return {
      id: `session:${id}`,
      kind: 'session',
      path: pathname,
      title: entityTabTitle(t('workspace.tabs.review'), id),
    }
  }
  if (pathname === '/study' || pathname === '/practical') {
    return { id: 'study', kind: 'study', path: pathname, title: t('workspace.tabs.study') }
  }
  if (pathname === '/analytics') {
    return { id: 'analytics', kind: 'analytics', path: '/analytics', title: t('workspace.tabs.analytics') }
  }
  if (pathname === '/triage') {
    return { id: 'triage', kind: 'triage', path: '/triage', title: t('workspace.tabs.triage') }
  }
  if (pathname.startsWith('/triage/')) {
    const id = decodeURIComponent(pathname.slice('/triage/'.length))
    return {
      id: `triage:${id}`,
      kind: 'triage',
      path: pathname,
      title: entityTabTitle(t('workspace.tabs.triage'), id),
    }
  }
  if (pathname === '/edit' || pathname.startsWith('/edit/')) {
    const [, , rawKind = '', rawId = ''] = pathname.split('/')
    const entityKind = decodeURIComponent(rawKind)
    const id = decodeURIComponent(rawId)
    const label = isEditableEntityKind(entityKind)
      ? t(`triage.ops.${entityKind}`)
      : t('workspace.tabs.edit')
    return {
      id: id ? `edit:${entityKind}:${id}` : 'edit',
      kind: 'edit',
      path: pathname,
      title: entityTabTitle(label, id),
    }
  }
  if (pathname === '/export') {
    return { id: 'export', kind: 'export', path: '/export', title: t('workspace.tabs.export') }
  }
  if (pathname === '/manage/agents') {
    return { id: 'agents', kind: 'agents', path: pathname, title: t('nav.agents') }
  }
  if (pathname === '/manage/access') {
    return { id: 'access', kind: 'access', path: pathname, title: t('nav.access') }
  }
  if (pathname === '/settings') {
    return { id: 'settings', kind: 'settings', path: '/settings', title: t('workspace.tabs.settings') }
  }
  if (pathname === '/login') {
    return { id: 'login', kind: 'login', path: '/login', title: t('nav.signIn') }
  }
  return { id: `route:${pathname}`, kind: 'home', path: pathname, title: t('workspace.tabs.home') }
}

export function openOrFocusTab(
  tabs: WorkspaceTab[],
  incoming: WorkspaceTab,
): { tabs: WorkspaceTab[]; activeId: string } {
  const byId = tabs.find((t) => t.id === incoming.id)
  if (byId) {
    const nextTabs = tabs.map((t) =>
      t.id === incoming.id
        ? { ...t, path: incoming.path, title: incoming.title || t.title }
        : t,
    )
    return { tabs: nextTabs, activeId: incoming.id }
  }
  const byPath = tabs.find((t) => t.path === incoming.path)
  if (byPath) {
    const nextTabs = tabs.map((t) =>
      t.id === byPath.id ? { ...t, title: incoming.title || t.title } : t,
    )
    return { tabs: nextTabs, activeId: byPath.id }
  }
  return { tabs: [...tabs, incoming], activeId: incoming.id }
}

export function closeWorkspaceTab(
  tabs: WorkspaceTab[],
  activeId: string,
  targetId: string,
  fallbackTab: WorkspaceTab,
): { tabs: WorkspaceTab[]; activeId: string; activePath: string } {
  const idx = tabs.findIndex((t) => t.id === targetId)
  if (idx === -1) {
    const active = tabs.find((t) => t.id === activeId) ?? tabs[0] ?? fallbackTab
    return { tabs: tabs.length > 0 ? tabs : [fallbackTab], activeId: active.id, activePath: active.path }
  }
  const remaining = tabs.filter((t) => t.id !== targetId)
  if (remaining.length === 0) {
    return { tabs: [fallbackTab], activeId: fallbackTab.id, activePath: fallbackTab.path }
  }
  if (activeId !== targetId) {
    const active = remaining.find((t) => t.id === activeId) ?? remaining[0]
    return { tabs: remaining, activeId: active.id, activePath: active.path }
  }
  const nextActive = remaining[Math.max(0, idx - 1)] ?? remaining[0]
  return { tabs: remaining, activeId: nextActive.id, activePath: nextActive.path }
}

export function updateWorkspaceTabTitle(
  tabs: WorkspaceTab[],
  tabId: string,
  title: string,
): WorkspaceTab[] {
  const trimmed = title.trim()
  if (!trimmed) return tabs
  let changed = false
  const next = tabs.map((t) => {
    if (t.id === tabId && t.title !== trimmed) {
      changed = true
      return { ...t, title: trimmed }
    }
    return t
  })
  return changed ? next : tabs
}

// ---------------------------------------------------------------------------
// 2. Nested Subject Groups tree helpers
// ---------------------------------------------------------------------------

export interface SubjectGroupNode {
  group: SubjectGroup
  depth: number
  children: SubjectGroupNode[]
  resolvedSubjects: string[]
}

export function resolveGroupSubjects(
  groups: SubjectGroup[],
  groupId: string,
): string[] {
  const byId = new Map<string, SubjectGroup>()
  const childrenByParent = new Map<string, SubjectGroup[]>()
  for (const g of groups) {
    byId.set(g.id, g)
    if (g.parent_id) {
      const list = childrenByParent.get(g.parent_id) ?? []
      list.push(g)
      childrenByParent.set(g.parent_id, list)
    }
  }
  const result = new Set<string>()
  const visited = new Set<string>()
  const stack: string[] = [groupId]
  while (stack.length > 0) {
    const currentId = stack.pop()!
    if (visited.has(currentId)) continue
    visited.add(currentId)
    const group = byId.get(currentId)
    if (!group) continue
    for (const s of group.subjects) result.add(s)
    for (const child of childrenByParent.get(currentId) ?? []) {
      stack.push(child.id)
    }
  }
  return Array.from(result).sort()
}

export function isDescendantOrSelf(
  groups: SubjectGroup[],
  candidateParentId: string | null,
  nodeId: string,
): boolean {
  if (!candidateParentId) return false
  if (candidateParentId === nodeId) return true
  const parentOf = new Map<string, string | null>()
  for (const g of groups) parentOf.set(g.id, g.parent_id)
  const visited = new Set<string>()
  let cursor: string | null = candidateParentId
  while (cursor) {
    if (cursor === nodeId) return true
    if (visited.has(cursor)) break
    visited.add(cursor)
    cursor = parentOf.get(cursor) ?? null
  }
  return false
}

export function buildSubjectGroupTree(groups: SubjectGroup[]): SubjectGroupNode[] {
  const sorted = [...groups].sort(
    (a, b) => a.sort_order - b.sort_order || a.name.localeCompare(b.name) || a.id.localeCompare(b.id),
  )
  const byId = new Map<string, SubjectGroup>()
  const childrenMap = new Map<string | null, SubjectGroup[]>()
  for (const g of sorted) {
    byId.set(g.id, g)
  }
  for (const g of sorted) {
    const parentKey = g.parent_id && byId.has(g.parent_id) ? g.parent_id : null
    const list = childrenMap.get(parentKey) ?? []
    list.push(g)
    childrenMap.set(parentKey, list)
  }

  function build(parentId: string | null, depth: number, trail: Set<string>): SubjectGroupNode[] {
    const list = childrenMap.get(parentId) ?? []
    const nodes: SubjectGroupNode[] = []
    for (const group of list) {
      if (trail.has(group.id)) continue
      const nextTrail = new Set(trail)
      nextTrail.add(group.id)
      const children = build(group.id, depth + 1, nextTrail)
      const resolved = new Set<string>(group.subjects)
      for (const child of children) {
        for (const s of child.resolvedSubjects) resolved.add(s)
      }
      nodes.push({
        group,
        depth,
        children,
        resolvedSubjects: Array.from(resolved).sort(),
      })
    }
    return nodes
  }

  return build(null, 0, new Set())
}

export function flattenSubjectGroupTree(nodes: SubjectGroupNode[]): SubjectGroupNode[] {
  const out: SubjectGroupNode[] = []
  function walk(list: SubjectGroupNode[]) {
    for (const node of list) {
      out.push(node)
      walk(node.children)
    }
  }
  walk(nodes)
  return out
}

// ---------------------------------------------------------------------------
// 3. QuestionGroup unit grouping & right-sidebar grouped tree
// ---------------------------------------------------------------------------

export interface QuestionUnitItem {
  sessionIndex: number
  question: QuestionCard
}

export interface QuestionUnit {
  unitId: string
  unitIndex: number
  groupId: string | null
  group: QuestionGroup | null
  subject: string
  examSetId: string | null
  examYear: number | null
  examTitle: string | null
  items: QuestionUnitItem[]
}

export function buildQuestionUnits(
  questions: QuestionCard[],
  questionGroups: Record<string, QuestionGroup> = {},
  examSets: Record<string, ExamSetMeta> = {},
  indexOffset = 0,
): QuestionUnit[] {
  const units: QuestionUnit[] = []
  const groupUnitMap = new Map<string, QuestionUnit>()

  questions.forEach((question, idx) => {
    const sessionIndex = indexOffset + idx
    const groupId = question.question_group_id
    if (groupId && groupUnitMap.has(groupId)) {
      groupUnitMap.get(groupId)!.items.push({ sessionIndex, question })
      return
    }

    const examMeta = question.exam_set_id ? examSets[question.exam_set_id] : undefined
    const unit: QuestionUnit = {
      unitId: groupId ? `group:${groupId}` : `q:${question.id}:${sessionIndex}`,
      unitIndex: units.length,
      groupId: groupId ?? null,
      group: groupId ? (questionGroups[groupId] ?? null) : null,
      subject: question.subject,
      examSetId: question.exam_set_id,
      examYear: examMeta?.exam_year ?? null,
      examTitle: examMeta?.title ?? null,
      items: [{ sessionIndex, question }],
    }
    units.push(unit)
    if (groupId) {
      groupUnitMap.set(groupId, unit)
    }
  })

  return units
}

export function findUnitIndexBySessionIndex(
  units: QuestionUnit[],
  sessionIndex: number,
): number {
  const found = units.findIndex((u) => u.items.some((item) => item.sessionIndex === sessionIndex))
  return found >= 0 ? found : 0
}

export interface SidebarExamBucket {
  key: string
  label: string
  units: QuestionUnit[]
}

export interface SidebarSubjectBucket {
  subject: string
  exams: SidebarExamBucket[]
}

export function buildGroupedQuestionSidebar(
  units: QuestionUnit[],
  ungroupedExamLabel: string,
): SidebarSubjectBucket[] {
  const subjectMap = new Map<string, Map<string, SidebarExamBucket>>()
  const subjectOrder: string[] = []

  for (const unit of units) {
    if (!subjectMap.has(unit.subject)) {
      subjectMap.set(unit.subject, new Map())
      subjectOrder.push(unit.subject)
    }
    const examsMap = subjectMap.get(unit.subject)!
    const examKey = unit.examSetId ?? (unit.examYear ? `year:${unit.examYear}` : '__general__')
    const examLabel = unit.examYear
      ? `${unit.examYear}`
      : unit.examTitle ?? ungroupedExamLabel
    if (!examsMap.has(examKey)) {
      examsMap.set(examKey, { key: examKey, label: examLabel, units: [] })
    }
    examsMap.get(examKey)!.units.push(unit)
  }

  return subjectOrder.map((subject) => ({
    subject,
    exams: Array.from(subjectMap.get(subject)!.values()),
  }))
}

// ---------------------------------------------------------------------------
// 4. Five-level confidence selector (Sketch 1 bottom bar) -> Core Confidence
// ---------------------------------------------------------------------------

export type ConfidenceLevel5 = 'certain' | 'fairly_sure' | 'hesitant' | 'unfamiliar' | 'guessed'

export const CONFIDENCE_LEVELS_5: ConfidenceLevel5[] = [
  'certain',
  'fairly_sure',
  'hesitant',
  'unfamiliar',
  'guessed',
]

export function mapConfidence5ToCore(level: ConfidenceLevel5): {
  confidence: Confidence
  impliedErrorTag: string | null
} {
  switch (level) {
    case 'certain':
      return { confidence: 'certain', impliedErrorTag: null }
    case 'fairly_sure':
      return { confidence: 'certain', impliedErrorTag: null }
    case 'hesitant':
      return { confidence: 'split', impliedErrorTag: null }
    case 'unfamiliar':
      return { confidence: 'split', impliedErrorTag: 'concept_gap' }
    case 'guessed':
      return { confidence: 'guessed', impliedErrorTag: null }
  }
}

export function inferConfidence5FromCore(
  confidence: Confidence,
  errorTags: string[] = [],
): ConfidenceLevel5 {
  if (confidence === 'guessed') return 'guessed'
  if (confidence === 'split') {
    return errorTags.includes('concept_gap') ? 'unfamiliar' : 'hesitant'
  }
  return 'certain'
}
