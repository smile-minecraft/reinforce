import type {
  Confidence,
  ContentBlock,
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
  | 'study'
  | 'session'
  | 'analytics'
  | 'triage'
  | 'requests'
  | 'export'
  | 'agents'
  | 'access'
  | 'settings'
  | 'login'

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
 * The stem text that names a question, cut to the width a tab bar can show.
 * A search hit carries stem blocks rather than a loaded question, so it reads
 * its tab title from here as well.
 */
export function questionStemTitle(blocks: ContentBlock[]): string {
  const text = plainText(blocks).trim()
  return text.length > STEM_TITLE_LIMIT ? `${text.slice(0, STEM_TITLE_LIMIT)}…` : text
}

/**
 * A question has no title of its own, so its stem names it in the tab bar and
 * in the browser tab. A stem-less question falls back to its number or id.
 */
export function questionTitle(question: QuestionCard): string {
  const text = questionStemTitle(question.stem_blocks)
  if (text) return text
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
  /** Title resolved for the language that rendered the tab; display re-derives it. */
  title: string
  /** i18n key for built-in / kind labels, resolved at display time. */
  titleKey?: string
  /** Loaded entity name (note/card title, question stem, proposal summary). */
  entityTitle?: string
  /** Entity id behind a label+hint title before the entity loads. */
  entityId?: string
  /** Last shown title; fallback only for migrated legacy tabs. */
  fallbackTitle?: string
  /** Interpolation options for titleKey (e.g. a session mode). */
  navOptions?: Record<string, unknown>
}

/** Language-independent title fields a caller can attach to a tab. */
export interface WorkspaceTabTitleInput {
  title?: string
  titleKey?: string
  entityTitle?: string
  entityId?: string
  fallbackTitle?: string
  navOptions?: Record<string, unknown>
}

export type TabTitleTranslator = (
  key: string,
  options?: Record<string, unknown>,
) => string

/**
 * Built-in pages (not entities) are named only by their i18n key. Their tab
 * title is always derived from that key, so it follows the current language
 * even when a caller or an earlier build stored a translated label.
 */
const BUILTIN_TAB_TITLE_KEYS: Readonly<Record<string, string>> = {
  home: 'workspace.tabs.home',
  study: 'workspace.tabs.study',
  analytics: 'workspace.tabs.analytics',
  triage: 'workspace.tabs.triage',
  export: 'workspace.tabs.export',
  requests: 'workspace.tabs.requests',
  agents: 'nav.agents',
  access: 'nav.access',
  settings: 'workspace.tabs.settings',
  login: 'nav.signIn',
}

/** The i18n key that names a built-in page tab, or null for any other tab. */
export function builtinTabTitleKey(tabId: string): string | null {
  return Object.hasOwn(BUILTIN_TAB_TITLE_KEYS, tabId) ? BUILTIN_TAB_TITLE_KEYS[tabId] : null
}

export function localizedBuiltinTitle(
  tabId: string,
  t: TabTitleTranslator,
): string | null {
  const key = builtinTabTitleKey(tabId)
  return key ? t(key) : null
}

export function resolveTabTitle(
  tab: WorkspaceTabTitleInput & { id: string; kind: WorkspaceTabKind },
  t: TabTitleTranslator,
): string {
  const builtin = localizedBuiltinTitle(tab.id, t);
  if (builtin) return builtin;
  const entityTitle = tab.entityTitle?.trim();
  if (entityTitle) return entityTitle;
  if (tab.titleKey) {
    const rawOpts = tab.navOptions ?? {};
    if (tab.entityId && tab.titleKey !== 'workspace.tabs.reviewWithTitle') {
      const label = t(tab.titleKey);
      return entityTabTitle(label, tab.entityId);
    }
    const opts: Record<string, unknown> = { ...rawOpts };
    const titleKeyOpt = typeof rawOpts.titleKey === 'string' ? rawOpts.titleKey : '';
    if (titleKeyOpt) opts.title = t(titleKeyOpt);
    return t(tab.titleKey, opts);
  }
  if (tab.entityId && tab.kind === 'session') {
    const fb = tab.fallbackTitle?.trim() ?? '';
    if (fb) {
      const knownSessions = ['Review','\u8907\u7fd2'];
      let bare = fb;
      let stripped = false;
      for (const p of knownSessions) { if (bare.startsWith(p + ' ')) { bare = bare.slice(p.length + 1); stripped = true; break; } if (bare.startsWith(p + TITLE_JOINER)) { bare = bare.slice(p.length + TITLE_JOINER.length); stripped = true; break; } }
      void stripped;
      const title = bare === routeIdHint(tab.entityId) ? '' : bare;
      return t('workspace.tabs.reviewWithTitle', { title: title || t(kindTitleKey('session')) });
    }
  }
  if (tab.entityId) return entityTabTitle(t(kindTitleKey(tab.kind)), tab.entityId);
  if (tab.title?.trim()) return tab.title.trim();
  if (tab.fallbackTitle?.trim()) return tab.fallbackTitle.trim();
  return t(kindTitleKey(tab.kind));
}

export function kindTitleKey(kind: WorkspaceTabKind): string {
  switch (kind) {
    case 'note': return 'workspace.tabs.note';
    case 'card': return 'workspace.tabs.card';
    case 'question': return 'workspace.tabs.question';
    case 'questionGroup': return 'workspace.tabs.questionGroup';
    case 'examSet': return 'workspace.tabs.examSet';
    case 'session': return 'workspace.tabs.review';
    case 'triage': return 'workspace.tabs.triage';
    case 'analytics': return 'workspace.tabs.analytics';
    case 'requests': return 'workspace.tabs.requests';
    case 'export': return 'workspace.tabs.export';
    case 'settings': return 'workspace.tabs.settings';
    case 'study': return 'workspace.tabs.study';
    case 'home': return 'workspace.tabs.home';
    case 'agents': return 'nav.agents';
    case 'access': return 'nav.access';
    case 'login': return 'nav.signIn';
    default: return 'workspace.tabs.home';
  }
}

export function persistedTab(tab: WorkspaceTab): WorkspaceTab {
  const { title: _title, ...rest } = tab;
  return { ...rest, title: '' };
}

export function migrateLegacyTab(raw: unknown): WorkspaceTab | null {
  if (typeof raw !== 'object' || raw === null) return null;
  const item = raw as Record<string, unknown>;
  const id = typeof item.id === 'string' ? item.id : '';
  const path = typeof item.path === 'string' ? item.path : '';
  if (!id || !path) return null;
  const kind = typeof item.kind === 'string' ? (item.kind as WorkspaceTabKind) : 'home';
  const legacyTitle = typeof item.title === 'string' ? item.title.trim() : '';
  const titleKey = typeof item.titleKey === 'string' && item.titleKey ? item.titleKey : undefined;
  const entityTitle = typeof item.entityTitle === 'string' && item.entityTitle.trim() ? item.entityTitle.trim() : undefined;
  const entityId = typeof item.entityId === 'string' && item.entityId.trim() ? item.entityId.trim() : undefined;
  const fallbackTitle = typeof item.fallbackTitle === 'string' && item.fallbackTitle.trim() ? item.fallbackTitle.trim() : undefined;
  const navOptions = item.navOptions && typeof item.navOptions === 'object' && !Array.isArray(item.navOptions) ? (item.navOptions as Record<string, unknown>) : undefined;
  // A built-in page keeps only its key: a translated label stored by an
  // earlier build would otherwise pin the tab to that language.
  const builtinKey = builtinTabTitleKey(id);
  if (builtinKey) return { id, kind, path, title: '', titleKey: builtinKey };
  const base: WorkspaceTab = { id, kind, path, title: '' };
  if (titleKey) base.titleKey = titleKey;
  if (entityTitle) base.entityTitle = entityTitle;
  if (entityId) base.entityId = entityId;
  if (navOptions) base.navOptions = navOptions;
  if (titleKey || entityTitle || entityId) {
    if (legacyTitle) base.fallbackTitle = legacyTitle;
    else if (fallbackTitle) base.fallbackTitle = fallbackTitle;
    return base;
  }
  const draftId = id.startsWith('draft:') ? id.slice('draft:'.length) : '';
  if (draftId) { base.titleKey = 'workspace.tabs.draft'; base.entityId = draftId; if (legacyTitle) base.fallbackTitle = legacyTitle; return base; }
  if (kind === 'triage' && id.startsWith('triage:')) { const eid = id.slice('triage:'.length); base.titleKey = 'workspace.tabs.triage'; base.entityId = eid; if (legacyTitle) base.fallbackTitle = legacyTitle; return base; }
  // Legacy entity tabs: a loaded entity title is kept as entityTitle; a
  // 'Kind \u00b7 hint' placeholder re-derives its label from the id at display.
  const colon = id.indexOf(':');
  const idEntityId = colon > 0 ? id.slice(colon + 1) : '';
  const entityKinds = ['note','card','question','questionGroup','examSet','session','triage'];
  if (idEntityId && entityKinds.includes(kind) && legacyTitle) {
    const hint = routeIdHint(idEntityId);
    const labelPart = hint && legacyTitle.endsWith(TITLE_JOINER + hint) ? legacyTitle.slice(0, legacyTitle.length - (TITLE_JOINER.length + hint.length)) : '';
    const knownLabels = ['Note','Knowledge','Question','Question group','Exam','Review','Triage','Draft','\u7b46\u8a18','\u77e5\u8b58\u9ede','\u984c\u76ee','\u984c\u7d44','\u8003\u5377','\u8907\u7fd2','\u5be9\u6838','\u8349\u7a3f'];
    if (labelPart && knownLabels.includes(labelPart)) { base.entityId = idEntityId; base.fallbackTitle = legacyTitle; return base; }
    if (kind === 'session') {
      const prefixes = ['Review ','\u8907\u7fd2 '];
      for (const p of prefixes) { if (legacyTitle.startsWith(p)) { base.entityId = idEntityId; base.fallbackTitle = legacyTitle; return base; } }
    }
    base.entityTitle = legacyTitle; base.fallbackTitle = legacyTitle; return base;
  }
  if (id === 'triage' && kind === 'triage') { base.titleKey = 'workspace.tabs.triage'; if (legacyTitle) base.fallbackTitle = legacyTitle; return base; }
  if (legacyTitle) base.fallbackTitle = legacyTitle;
  return base;
}

export function migrateLegacyTabs(raw: unknown): WorkspaceTab[] {
  if (!Array.isArray(raw)) return [];
  const out: WorkspaceTab[] = [];
  for (const item of raw) { const tab = migrateLegacyTab(item); if (tab) out.push(tab); }
  return out;
}
export function routeToTabDescriptor(
  pathname: string,
): WorkspaceTab {
  if (pathname === '/' || pathname === '') {
    return { id: 'home', kind: 'home', path: '/', title: '', titleKey: 'workspace.tabs.home' }
  }
  const noteMatch = pathname.match(/^\/notes\/([^/]+)$/)
  if (noteMatch) { const id = decodeURIComponent(noteMatch[1]); return { id: 'note:' + id, kind: 'note', path: pathname, title: '', entityId: id } }
  const cardMatch = pathname.match(/^\/cards\/([^/]+)$/)
  if (cardMatch) { const id = decodeURIComponent(cardMatch[1]); return { id: 'card:' + id, kind: 'card', path: pathname, title: '', entityId: id } }
  const questionMatch = pathname.match(/^\/questions\/([^/]+)$/)
  if (questionMatch) { const id = decodeURIComponent(questionMatch[1]); return { id: 'question:' + id, kind: 'question', path: pathname, title: '', entityId: id } }
  const questionGroupMatch = pathname.match(/^\/question-groups\/([^/]+)$/)
  if (questionGroupMatch) { const id = decodeURIComponent(questionGroupMatch[1]); return { id: 'questionGroup:' + id, kind: 'questionGroup', path: pathname, title: '', entityId: id } }
  const examSetMatch = pathname.match(/^\/exam-sets\/([^/]+)$/)
  if (examSetMatch) { const id = decodeURIComponent(examSetMatch[1]); return { id: 'examSet:' + id, kind: 'examSet', path: pathname, title: '', entityId: id } }
  const sessionMatch = pathname.match(/^\/study\/session\/([^/]+)$/)
  if (sessionMatch) { const id = decodeURIComponent(sessionMatch[1]); return { id: 'session:' + id, kind: 'session', path: pathname, title: '', entityId: id } }
  if (pathname === '/study' || pathname === '/practical') return { id: 'study', kind: 'study', path: pathname, title: '', titleKey: 'workspace.tabs.study' }
  if (pathname === '/analytics') return { id: 'analytics', kind: 'analytics', path: '/analytics', title: '', titleKey: 'workspace.tabs.analytics' }
  if (pathname === '/triage') return { id: 'triage', kind: 'triage', path: '/triage', title: '', titleKey: 'workspace.tabs.triage' }
  if (pathname.startsWith('/triage/')) { const id = decodeURIComponent(pathname.slice('/triage/'.length)); return { id: 'triage:' + id, kind: 'triage', path: pathname, title: '', entityId: id } }
  if (pathname === '/requests') return { id: 'requests', kind: 'requests', path: '/requests', title: '', titleKey: 'workspace.tabs.requests' }
  const draftMatch = pathname.match(/^\/drafts\/([^/]+)$/)
  if (draftMatch) { const id = decodeURIComponent(draftMatch[1]); return { id: 'draft:' + id, kind: 'triage', path: pathname, title: '', entityId: id, titleKey: 'workspace.tabs.draft' } }
  if (pathname === '/export') return { id: 'export', kind: 'export', path: '/export', title: '', titleKey: 'workspace.tabs.export' }
  if (pathname === '/manage/agents') return { id: 'agents', kind: 'agents', path: pathname, title: '', titleKey: 'nav.agents' }
  if (pathname === '/manage/access') return { id: 'access', kind: 'access', path: pathname, title: '', titleKey: 'nav.access' }
  if (pathname === '/settings') return { id: 'settings', kind: 'settings', path: '/settings', title: '', titleKey: 'workspace.tabs.settings' }
  if (pathname === '/login') return { id: 'login', kind: 'login', path: '/login', title: '', titleKey: 'nav.signIn' }
  return { id: 'route:' + pathname, kind: 'home', path: pathname, title: '', titleKey: 'workspace.tabs.home' }
}
export function mergeTabTitleFields(existing: WorkspaceTab, incoming: WorkspaceTabTitleInput): WorkspaceTab {
  const next: WorkspaceTab = { ...existing };
  if (incoming.entityTitle !== undefined) next.entityTitle = incoming.entityTitle;
  if (incoming.titleKey !== undefined) next.titleKey = incoming.titleKey;
  if (incoming.entityId !== undefined) next.entityId = incoming.entityId;
  if (incoming.fallbackTitle !== undefined) next.fallbackTitle = incoming.fallbackTitle;
  if (incoming.navOptions !== undefined) next.navOptions = incoming.navOptions;
  if (incoming.title !== undefined && incoming.title.trim()) next.title = incoming.title;
  return next;
}

export function openOrFocusTab(
  tabs: WorkspaceTab[],
  incoming: WorkspaceTab,
): { tabs: WorkspaceTab[]; activeId: string } {
  const byId = tabs.find((t) => t.id === incoming.id)
  if (byId) {
    const nextTabs = tabs.map((t) =>
      t.id === incoming.id ? mergeTabTitleFields({ ...t, path: incoming.path }, incoming) : t,
    )
    return { tabs: nextTabs, activeId: incoming.id }
  }
  const byPath = tabs.find((t) => t.path === incoming.path)
  if (byPath) {
    const nextTabs = tabs.map((t) =>
      t.id === byPath.id ? mergeTabTitleFields(t, incoming) : t,
    )
    return { tabs: nextTabs, activeId: byPath.id }
  }
  return { tabs: [...tabs, incoming], activeId: incoming.id }
}

/** What a caller of the workspace `openTab` asks for. */
export interface OpenTabRequest extends WorkspaceTabTitleInput {
  id: string
  kind: WorkspaceTabKind
  path: string
}

/** The language-independent title fields an `openTab` request stores on its tab. */
export function openTabTitleInput(tab: OpenTabRequest): WorkspaceTabTitleInput {
  // Callers pass a built-in page's translated label as `title`; the key alone
  // names the page, so the label is never stored.
  const builtinKey = builtinTabTitleKey(tab.id)
  if (builtinKey) return { titleKey: builtinKey }
  // Any other `title` is the entity's own name. An untitled entity passes its
  // fallback as `titleKey` instead, so it is translated at display time.
  const title = tab.title?.trim() ?? ''
  return {
    ...(tab.entityTitle !== undefined ? { entityTitle: tab.entityTitle } : {}),
    ...(tab.titleKey !== undefined ? { titleKey: tab.titleKey } : {}),
    ...(tab.entityId !== undefined ? { entityId: tab.entityId } : {}),
    ...(tab.fallbackTitle !== undefined ? { fallbackTitle: tab.fallbackTitle } : {}),
    ...(tab.navOptions !== undefined ? { navOptions: tab.navOptions } : {}),
    ...(title && !tab.titleKey && !tab.entityTitle
      ? { entityTitle: title }
      : title
        ? { fallbackTitle: title }
        : {}),
  }
}

/** Opens (or focuses) the tab an `openTab` request names. */
export function openWorkspaceTab(
  tabs: WorkspaceTab[],
  tab: OpenTabRequest,
): { tabs: WorkspaceTab[]; activeId: string } {
  const route = routeToTabDescriptor(tab.path)
  const merged = mergeTabTitleFields(
    { ...route, id: tab.id, kind: tab.kind, path: tab.path, title: '' },
    openTabTitleInput(tab),
  )
  return openOrFocusTab(tabs, { ...merged, id: tab.id, kind: tab.kind, path: tab.path })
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
    if (t.id === tabId && t.entityTitle !== trimmed) {
      changed = true
      return { ...t, entityTitle: trimmed, title: trimmed }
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
