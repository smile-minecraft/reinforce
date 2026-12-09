import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { QuestionCard, QuestionGroup, SubjectGroup } from '../api/types.ts'
import {
  buildGroupedQuestionSidebar,
  buildQuestionUnits,
  buildSubjectGroupTree,
  closeWorkspaceTab,
  documentTitleFor,
  findUnitIndexBySessionIndex,
  isDescendantOrSelf,
  localizedBuiltinTitle,
  migrateLegacyTab,
  migrateLegacyTabs,
  persistedTab,
  resolveTabTitle,
  mapConfidence5ToCore,
  openOrFocusTab,
  questionTitle,
  resolveGroupSubjects,
  routeIdHint,
  routeToTabDescriptor,
  type WorkspaceTab,
} from './workspaceLogic.ts'

function makeGroup(
  id: string,
  name: string,
  parent_id: string | null,
  subjects: string[],
  sort_order = 0,
): SubjectGroup {
  return {
    id,
    parent_id,
    name,
    sort_order,
    subjects,
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  }
}

function makeQuestion(
  id: string,
  overrides: Partial<QuestionCard> = {},
): QuestionCard {
  return {
    id,
    exam_set_id: 'exam-1',
    question_group_id: null,
    question_no: 1,
    subject: 'physics',
    topics: ['thermo'],
    stem_blocks: [{ type: 'markdown', text: 'Stem' }],
    anchor_ids: [],
    question_type: 'single_choice',
    grading_mode: 'exact',
    options: [],
    answer_source_kind: 'official',
    status: 'published',
    verification: 'verified',
    unsure_count: 0,
    metadata: {},
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
    ...overrides,
  }
}

describe('workspace route descriptors', () => {
  const t = (key: string) => key

  it('opens /manage/site as the localized site settings tab', () => {
    assert.deepEqual(routeToTabDescriptor('/manage/site'), {
      id: 'site',
      kind: 'site',
      path: '/manage/site',
      title: '',
      titleKey: 'nav.siteSettings',
    })
    assert.equal(localizedBuiltinTitle('site', t), 'nav.siteSettings')
  })

  it('opens /manage/access as the localized access tab', () => {
    assert.deepEqual(routeToTabDescriptor('/manage/access'), {
      id: 'access',
      kind: 'access',
      path: '/manage/access',
      title: '',
      titleKey: 'nav.access',
    })
    assert.equal(localizedBuiltinTitle('access', t), 'nav.access')
  })
  it('opens /manage/subjects as the localized subjects tab', () => {
    assert.deepEqual(routeToTabDescriptor('/manage/subjects'), {
      id: 'subjects',
      kind: 'subjects',
      path: '/manage/subjects',
      title: '',
      titleKey: 'nav.subjects',
    })
    assert.equal(localizedBuiltinTitle('subjects', t), 'nav.subjects')
  })

  it('describes /drafts/:id as the proposal draft being read', () => {
    const tab = routeToTabDescriptor(
      '/drafts/01a21714-d100-7000-8000-000000000101',
    )
    assert.equal(tab.kind, 'triage')
    assert.equal(tab.id, 'draft:01a21714-d100-7000-8000-000000000101')
    assert.equal(tab.titleKey, 'workspace.tabs.draft')
    assert.equal(tab.entityId, '01a21714-d100-7000-8000-000000000101')
    assert.equal(resolveTabTitle(tab, t), 'workspace.tabs.draft · 00000101')
  })

  it('does not keep an /edit tab for the retired editor route', () => {
    const tab = routeToTabDescriptor('/edit/knowledge_card/01a21714-d100-7000-8000-000000000201')
    assert.equal(tab.id, 'route:/edit/knowledge_card/01a21714-d100-7000-8000-000000000201')
    assert.equal(tab.kind, 'home')
  })

  it('keeps several /triage/:id tabs distinguishable', () => {
    const first = routeToTabDescriptor('/triage/01a21714-d100-7000-8000-000000000101')
    const second = routeToTabDescriptor('/triage/01a21714-d100-7000-8000-000000000102')
    assert.equal(first.kind, 'triage')
    assert.notEqual(first.id, second.id)
    assert.notEqual(resolveTabTitle(first, t), resolveTabTitle(second, t))
    assert.equal(resolveTabTitle(first, t), 'workspace.tabs.triage · 00000101')
    assert.equal(resolveTabTitle(second, t), 'workspace.tabs.triage · 00000102')
  })

  it('never leaves an entity tab as a bare kind label', () => {
    const note = routeToTabDescriptor('/notes/01a21714-c98d-769f-be7a-f92b11e5cc60')
    const card = routeToTabDescriptor('/cards/01a21714-c98d-716e-9b53-ead7c8ee810f')
    const session = routeToTabDescriptor('/study/session/01a21714-c98d-769f-be7a-f92b11e5cc60')
    assert.equal(resolveTabTitle(note, t), 'workspace.tabs.note · 11e5cc60')
    assert.equal(resolveTabTitle(card, t), 'workspace.tabs.card · c8ee810f')
    assert.equal(resolveTabTitle(session, t), 'workspace.tabs.review · 11e5cc60')
  })

  it('keeps a short entity id as the whole hint', () => {
    assert.equal(routeIdHint('abc123'), 'abc123')
    assert.equal(routeIdHint('  01a21714-c98d-7000-8000-000000001001  '), '00001001')
  })

  it('opens the three question routes as their own tabs', () => {
    const question = routeToTabDescriptor('/questions/01a21714-c98d-70f7-90ba-1bced11dd072')
    const group = routeToTabDescriptor('/question-groups/01a21714-c98d-7931-a48a-6a1d5cd39901')
    const examSet = routeToTabDescriptor('/exam-sets/01a21714-c98d-7931-a48a-6a1d5cd348bd')

    assert.deepEqual(question, {
      id: 'question:01a21714-c98d-70f7-90ba-1bced11dd072',
      kind: 'question',
      path: '/questions/01a21714-c98d-70f7-90ba-1bced11dd072',
      title: '',
      entityId: '01a21714-c98d-70f7-90ba-1bced11dd072',
    })
    assert.equal(group.kind, 'questionGroup')
    assert.equal(resolveTabTitle(group, t), 'workspace.tabs.questionGroup · 5cd39901')
    assert.equal(examSet.kind, 'examSet')
    assert.equal(resolveTabTitle(examSet, t), 'workspace.tabs.examSet · 5cd348bd')
  })

  it('names a question tab after its stem once the question is loaded', () => {
    assert.equal(questionTitle(makeQuestion('q-1')), 'Stem')
    assert.equal(
      questionTitle(
        makeQuestion('q-2', {
          question_no: 7,
          stem_blocks: [{ type: 'markdown', text: '**沸點**是什麼？' }],
        }),
      ),
      '沸點是什麼？',
    )
    assert.equal(questionTitle(makeQuestion('q-3', { stem_blocks: [], question_no: 3 })), '#3')
    assert.equal(
      questionTitle(makeQuestion('q-4', { stem_blocks: [], question_no: null })),
      'q-4',
    )
    assert.equal(
      questionTitle(
        makeQuestion('q-5', { stem_blocks: [{ type: 'markdown', text: '長'.repeat(90) }] }),
      ).length,
      73,
    )
  })
})

describe('workspace document title', () => {
  it('suffixes the active page title with the app name', () => {
    assert.equal(documentTitleFor('Home', 'Reinforce'), 'Home · Reinforce')
    assert.equal(documentTitleFor('Review 相位變化入門', 'Reinforce'), 'Review 相位變化入門 · Reinforce')
  })

  it('falls back to the app name when the page has no title', () => {
    assert.equal(documentTitleFor('   ', 'Reinforce'), 'Reinforce')
  })
})

describe('workspaceLogic: tabs', () => {
  const home: WorkspaceTab = { id: 'home', kind: 'home', path: '/', title: '首頁' }
  const noteA: WorkspaceTab = { id: 'note:a', kind: 'note', path: '/notes/a', title: '筆記 A' }
  const quiz1: WorkspaceTab = { id: 'session:1', kind: 'session', path: '/study/session/1', title: '複習 1' }

  it('opens new tab or focuses existing tab without duplicates', () => {
    const r1 = openOrFocusTab([home], noteA)
    assert.equal(r1.tabs.length, 2)
    assert.equal(r1.activeId, 'note:a')

    const r2 = openOrFocusTab(r1.tabs, { ...noteA, title: '筆記 A（更新）' })
    assert.equal(r2.tabs.length, 2)
    assert.equal(r2.tabs[1].title, '筆記 A（更新）')
    assert.equal(r2.activeId, 'note:a')
  })

  it('closes active tab and focuses adjacent tab, falling back to home if last', () => {
    const r1 = closeWorkspaceTab([home, noteA, quiz1], 'session:1', 'session:1', home)
    assert.equal(r1.tabs.length, 2)
    assert.equal(r1.activeId, 'note:a')
    assert.equal(r1.activePath, '/notes/a')

    const r2 = closeWorkspaceTab([noteA], 'note:a', 'note:a', home)
    assert.equal(r2.tabs.length, 1)
    assert.equal(r2.activeId, 'home')
  })
})

describe('workspaceLogic: language-independent tab titles', () => {
  const enLabels: Record<string, string> = {
    'workspace.tabs.home': 'Home',
    'workspace.tabs.note': 'Note',
    'workspace.tabs.card': 'Knowledge',
    'workspace.tabs.triage': 'Triage',
    'workspace.tabs.draft': 'Draft',
    'workspace.tabs.review': 'Review',
    'nav.access': 'Access management',
    'workspace.tabs.study': 'Practice',
    'reading.missingTitle': 'Removed or not visible to you',
    'workspace.tabs.reviewWithTitle': 'Review {{title}}',
    'study.modes.daily_due.name': "Today's review",
  }
  const zhLabels: Record<string, string> = {
    'workspace.tabs.home': '\u9996\u9801',
    'workspace.tabs.note': '\u7b46\u8a18',
    'workspace.tabs.card': '\u77e5\u8b58\u9ede',
    'workspace.tabs.triage': '\u5be9\u6838',
    'workspace.tabs.draft': '\u8349\u7a3f',
    'workspace.tabs.review': '\u8907\u7fd2',
    'nav.access': '\u5b58\u53d6\u6b0a\u7ba1\u7406',
    'workspace.tabs.study': '\u7df4\u7fd2',
    'reading.missingTitle': '\u5167\u5bb9\u5df2\u79fb\u9664\u6216\u7121\u6cd5\u6aa2\u8996',
    'workspace.tabs.reviewWithTitle': '\u8907\u7fd2 {{title}}',
    'study.modes.daily_due.name': '\u4eca\u65e5\u8907\u7fd2',
  }
  const makeT = (labels: Record<string, string>) => (key: string, opts?: Record<string, unknown>) => {
    let text = labels[key] ?? key
    if (opts) {
      for (const [k, v] of Object.entries(opts)) {
        if (k === 'titleKey') continue
        text = text.split('{{' + k + '}}').join(String(v))
      }
    }
    return text
  }
  const tEn = makeT(enLabels)
  const tZh = makeT(zhLabels)

  it('re-derives existing tab titles in the current language', () => {
    const tabs = [
      routeToTabDescriptor('/'),
      routeToTabDescriptor('/triage'),
      routeToTabDescriptor('/notes/01a21714-c98d-769f-be7a-f92b11e5cc60'),
      routeToTabDescriptor('/cards/01a21714-c98d-716e-9b53-ead7c8ee810f'),
      routeToTabDescriptor('/triage/01a21714-d100-7000-8000-000000000101'),
      routeToTabDescriptor('/drafts/01a21714-d100-7000-8000-000000000101'),
      { ...routeToTabDescriptor('/study/session/sess-1'), fallbackTitle: 'Review \u76f8\u4f4d\u8b8a\u5316\u5165\u9580' },
      { id: 'card:gone', kind: 'card' as const, path: '/cards/gone', title: '', titleKey: 'reading.missingTitle' },
    ]
    assert.deepEqual(tabs.map((tab) => resolveTabTitle(tab, tEn)), [
      'Home', 'Triage', 'Note \u00b7 11e5cc60', 'Knowledge \u00b7 c8ee810f', 'Triage \u00b7 00000101', 'Draft \u00b7 00000101', 'Review \u76f8\u4f4d\u8b8a\u5316\u5165\u9580', 'Removed or not visible to you',
    ])
    assert.deepEqual(tabs.map((tab) => resolveTabTitle(tab, tZh)), [
      '\u9996\u9801', '\u5be9\u6838', '\u7b46\u8a18 \u00b7 11e5cc60', '\u77e5\u8b58\u9ede \u00b7 c8ee810f', '\u5be9\u6838 \u00b7 00000101', '\u8349\u7a3f \u00b7 00000101', '\u8907\u7fd2 \u76f8\u4f4d\u8b8a\u5316\u5165\u9580', '\u5167\u5bb9\u5df2\u79fb\u9664\u6216\u7121\u6cd5\u6aa2\u8996',
    ])
  })

  it('keeps loaded entity titles language-independent and re-derives session flavours', () => {
    const note: WorkspaceTab = { id: 'note:a', kind: 'note', path: '/notes/a', title: '', entityTitle: 'My note' }
    assert.equal(resolveTabTitle(note, tEn), 'My note')
    assert.equal(resolveTabTitle(note, tZh), 'My note')
    const session: WorkspaceTab = { id: 'session:s1', kind: 'session', path: '/study/session/s1', title: '', titleKey: 'workspace.tabs.reviewWithTitle', navOptions: { titleKey: 'study.modes.daily_due.name' } }
    assert.equal(resolveTabTitle(session, tEn), "Review Today's review")
    assert.equal(resolveTabTitle(session, tZh), '\u8907\u7fd2 \u4eca\u65e5\u8907\u7fd2')
    assert.equal(persistedTab(note).title, '')
    assert.equal(persistedTab(note).entityTitle, 'My note')
  })

  it('migrates legacy stored tabs without crashing', () => {
    const legacy = [
      { id: 'home', kind: 'home', path: '/', title: 'Home' },
      { id: 'triage', kind: 'triage', path: '/triage', title: 'Triage' },
      { id: 'note:01a21714-c98d-769f-be7a-f92b11e5cc60', kind: 'note', path: '/notes/01a21714-c98d-769f-be7a-f92b11e5cc60', title: 'Note \u00b7 11e5cc60' },
      { id: 'card:c1', kind: 'card', path: '/cards/c1', title: '\u77e5\u8b58\u9ede \u00b7 c1' },
      { id: 'note:n1', kind: 'note', path: '/notes/n1', title: 'Loaded note title' },
      { id: 'session:s1', kind: 'session', path: '/study/session/s1', title: 'Review \u76f8\u4f4d\u8b8a\u5316\u5165\u9580' },
      { id: 'draft:d1', kind: 'triage', path: '/drafts/d1', title: '\u8349\u7a3f \u00b7 d1' },
      null, 42, { id: 'broken' }, { id: 'x', path: 1, title: 'bad' },
    ]
    const migrated = migrateLegacyTabs(legacy)
    assert.equal(migrated.length, 7)
    assert.equal(resolveTabTitle(migrated[0], tZh), '\u9996\u9801')
    assert.equal(resolveTabTitle(migrated[1], tZh), '\u5be9\u6838')
    assert.equal(resolveTabTitle(migrated[2], tZh), '\u7b46\u8a18 \u00b7 11e5cc60')
    assert.equal(resolveTabTitle(migrated[3], tEn), 'Knowledge \u00b7 c1')
    assert.equal(resolveTabTitle(migrated[4], tZh), 'Loaded note title')
    assert.equal(resolveTabTitle(migrated[5], tZh), '\u8907\u7fd2 \u76f8\u4f4d\u8b8a\u5316\u5165\u9580')
    assert.equal(resolveTabTitle(migrated[6], tEn), 'Draft \u00b7 d1')
    assert.equal(migrateLegacyTab(null), null)
    assert.equal(migrateLegacyTabs('nope').length, 0)
    assert.equal(migrateLegacyTabs(undefined).length, 0)
  })
})
describe('workspaceLogic: nested subject groups', () => {
  const groups = [
    makeGroup('g-root', '自然科學', null, ['chemistry']),
    makeGroup('g-phys', '物理', 'g-root', ['physics']),
    makeGroup('g-thermo', '熱力學', 'g-phys', ['thermodynamics', 'physics']),
  ]

  it('builds nested tree and recursively resolves descendant subjects', () => {
    const tree = buildSubjectGroupTree(groups)
    assert.equal(tree.length, 1)
    assert.deepEqual(tree[0].resolvedSubjects, ['chemistry', 'physics', 'thermodynamics'])
    assert.deepEqual(resolveGroupSubjects(groups, 'g-phys'), ['physics', 'thermodynamics'])
  })

  it('detects cycles when moving a group under itself or a descendant', () => {
    assert.equal(isDescendantOrSelf(groups, 'g-root', 'g-root'), true)
    assert.equal(isDescendantOrSelf(groups, 'g-thermo', 'g-root'), true)
    assert.equal(isDescendantOrSelf(groups, 'g-root', 'g-thermo'), false)
    assert.equal(isDescendantOrSelf(groups, null, 'g-root'), false)
  })
})

describe('workspaceLogic: question groups and sidebar', () => {
  const q1 = makeQuestion('q1', { question_no: 1, question_group_id: null })
  const q2 = makeQuestion('q2', { question_no: 2, question_group_id: 'grp-1' })
  const q3 = makeQuestion('q3', { question_no: 3, question_group_id: 'grp-1' })
  const q4 = makeQuestion('q4', { question_no: 4, subject: 'biology', exam_set_id: 'exam-2' })

  const groups: Record<string, QuestionGroup> = {
    'grp-1': {
      id: 'grp-1',
      exam_set_id: 'exam-1',
      title: '實驗情境題組',
      shared_stem_blocks: [{ type: 'markdown', text: '共用題幹' }],
    },
  }

  const examSets = {
    'exam-1': { id: 'exam-1', title: '114 物理期中', exam_year: 2025, subject: 'physics' },
    'exam-2': { id: 'exam-2', title: '生物練習', exam_year: null, subject: 'biology' },
  }

  it('merges questions sharing question_group_id into a single QuestionUnit', () => {
    const units = buildQuestionUnits([q1, q2, q3, q4], groups, examSets)
    assert.equal(units.length, 3)
    assert.equal(units[0].items.length, 1)
    assert.equal(units[1].groupId, 'grp-1')
    assert.equal(units[1].items.length, 2)
    assert.deepEqual(
      units[1].items.map((i) => i.sessionIndex),
      [1, 2],
    )
    assert.equal(findUnitIndexBySessionIndex(units, 2), 1)
    assert.equal(findUnitIndexBySessionIndex(units, 3), 2)
  })

  it('groups units hierarchically by subject and exam year/title for right sidebar', () => {
    const units = buildQuestionUnits([q1, q2, q3, q4], groups, examSets)
    const buckets = buildGroupedQuestionSidebar(units, '綜合題目')
    assert.equal(buckets.length, 2)
    assert.equal(buckets[0].subject, 'physics')
    assert.equal(buckets[0].exams[0].label, '2025')
    assert.equal(buckets[0].exams[0].units.length, 2)
    assert.equal(buckets[1].subject, 'biology')
    assert.equal(buckets[1].exams[0].label, '生物練習')
  })

  it('preserves real server index via indexOffset for legacy single-question snapshots', () => {
    const units = buildQuestionUnits([q2], groups, examSets, 4)
    assert.equal(units.length, 1)
    assert.equal(units[0].items[0].sessionIndex, 4)
  })
})

describe('workspaceLogic: 5-level confidence mapping', () => {
  it('maps 5 sketch buttons cleanly onto core 3-level confidence', () => {
    assert.deepEqual(mapConfidence5ToCore('certain'), { confidence: 'certain', impliedErrorTag: null })
    assert.deepEqual(mapConfidence5ToCore('fairly_sure'), { confidence: 'certain', impliedErrorTag: null })
    assert.deepEqual(mapConfidence5ToCore('hesitant'), { confidence: 'split', impliedErrorTag: null })
    assert.deepEqual(mapConfidence5ToCore('unfamiliar'), {
      confidence: 'split',
      impliedErrorTag: 'concept_gap',
    })
    assert.deepEqual(mapConfidence5ToCore('guessed'), { confidence: 'guessed', impliedErrorTag: null })
  })
})
