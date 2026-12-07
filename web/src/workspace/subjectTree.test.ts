import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type {
  ExamSet,
  KnowledgeCard,
  Note,
  OutlineNode,
  QuestionCard,
  SubjectGroup,
} from '../api/types.ts'
import {
  browserStore,
  buildSubjectExamTree,
  buildSubjectFolders,
  buildSubjectTree,
  flattenSubjectFolders,
  noteCardIds,
  readExpandedIds,
  visibleSubjectFolderIds,
  writeExpandedIds,
  SUBJECT_TREE_STORAGE_KEY,
  type KeyValueStore,
  type SubjectTreeFolder,
  type SubjectTreeModel,
} from './subjectTree.ts'
import { buildSubjectGroupTree, flattenSubjectGroupTree } from './workspaceLogic.ts'

function makeGroup(
  id: string,
  name: string,
  parentId: string | null,
  subjects: string[],
  sortOrder = 0,
): SubjectGroup {
  return {
    id,
    parent_id: parentId,
    name,
    sort_order: sortOrder,
    subjects,
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  }
}

function makeNote(id: string, subject: string, title: string, outline: OutlineNode[]): Note {
  return {
    id,
    subject,
    title,
    outline,
    view_settings: {},
    status: 'published',
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  }
}

function makeCard(id: string, subject: string, title: string): KnowledgeCard {
  return {
    id,
    subject,
    topics: [],
    title,
    blocks: [],
    anchor_ids: [],
    status: 'published',
    verification: 'verified',
    unsure_count: 0,
    metadata: {},
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  }
}

function makeExamSet(
  id: string,
  subject: string,
  title: string,
  examYear: number | null,
): ExamSet {
  return {
    id,
    subject,
    title,
    source_kind: 'original',
    exam_year: examYear,
    source_resource_id: null,
    expected_questions: null,
    metadata: {},
    is_complete: false,
  }
}

function makeQuestion(
  id: string,
  subject: string,
  examSetId: string | null,
  groupId: string | null,
): QuestionCard {
  return {
    id,
    exam_set_id: examSetId,
    question_group_id: groupId,
    question_no: null,
    subject,
    topics: [],
    stem_blocks: [{ type: 'markdown', text: id }],
    anchor_ids: [],
    question_type: 'single_choice',
    grading_mode: 'exact',
    options: [],
    answer_source_kind: 'original_authored',
    status: 'published',
    verification: 'verified',
    unsure_count: 0,
    metadata: {},
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  }
}

function emptyModel(subjects: string[], groups: SubjectGroup[] = []): SubjectTreeModel {
  return buildSubjectTree({ groups, subjects, notes: [], cards: [] })
}

function folderSubjects(folders: SubjectTreeFolder[]): Map<string, string[]> {
  const map = new Map<string, string[]>()
  const walk = (list: SubjectTreeFolder[]) => {
    for (const folder of list) {
      map.set(folder.id, folder.subjects.map((subject) => subject.subject))
      walk(folder.children)
    }
  }
  walk(folders)
  return map
}

describe('subject folders', () => {
  it('keeps the sidebar order and only the subjects the reader can see', () => {
    const groups = [
      makeGroup('g-b', 'Later group', null, ['math'], 2),
      makeGroup('g-a', 'First group', null, ['physics', 'gone'], 1),
      makeGroup('g-a1', 'Child group', 'g-a', ['physics', 'chemistry'], 0),
    ]

    const folders = buildSubjectFolders(groups, ['physics', 'math'])
    const sidebar = flattenSubjectGroupTree(buildSubjectGroupTree(groups))

    assert.deepEqual(
      flattenSubjectFolders(folders).map((folder) => folder.id),
      sidebar.map((node) => node.group.id),
    )
    assert.deepEqual(
      flattenSubjectFolders(folders).map((folder) => folder.subjects),
      [
        ['physics'],
        ['physics', 'chemistry'].filter((subject) => subject !== 'chemistry'),
        ['math'],
      ].map((subjects) => [...subjects].sort()),
    )
    // A group naming a subject that no longer exists keeps no ghost folder.
    assert.deepEqual(folders[0].children[0].subjects, ['physics'])
    // A dangling parent id reads as a root, exactly like the sidebar does.
    const orphanParent = buildSubjectFolders(
      [makeGroup('g-x', 'Dangling', 'missing-parent', ['physics'])],
      ['physics'],
    )
    assert.deepEqual(orphanParent.map((folder) => [folder.id, folder.depth]), [['g-x', 0]])
  })

  it('lists the folders a reader can open right now, in reading order', () => {
    const groups = [
      makeGroup('g-a', 'First group', null, ['physics'], 1),
      makeGroup('g-a1', 'Child group', 'g-a', ['physics'], 0),
      makeGroup('g-a1a', 'Grandchild group', 'g-a1', ['physics'], 0),
      makeGroup('g-b', 'Later group', null, ['math'], 2),
    ]
    const folders = buildSubjectFolders(groups, ['physics', 'math'])

    assert.deepEqual(visibleSubjectFolderIds(folders, () => false), [
      'g-a',
      'g-a1',
      'g-a1a',
      'g-b',
    ])
    // A closed folder hides its whole branch, as the sidebar renders it.
    assert.deepEqual(visibleSubjectFolderIds(folders, (id) => id === 'g-a1'), ['g-a', 'g-a1', 'g-b'])
    assert.deepEqual(visibleSubjectFolderIds(folders, () => true), ['g-a', 'g-b'])
  })
})

describe('reading tree', () => {
  it('nests outline sections and puts knowledge cards under them', () => {
    const note = makeNote('n1', 'physics', 'Phase changes', [
      {
        type: 'section',
        heading: 'Reading',
        intro_markdown: null,
        children: [
          { type: 'card_ref', card_id: 'c1' },
          {
            type: 'section',
            heading: 'Deeper',
            intro_markdown: null,
            children: [{ type: 'card_ref', card_id: 'c2' }],
          },
        ],
      },
      { type: 'card_ref', card_id: 'c3' },
    ])
    const cards = [makeCard('c1', 'physics', 'Triple point'), makeCard('c2', 'physics', 'Critical point')]

    const model = buildSubjectTree({
      groups: [makeGroup('g1', 'Science', null, ['physics'])],
      subjects: ['physics'],
      notes: [note],
      cards,
    })

    assert.deepEqual(noteCardIds(note), ['c1', 'c2', 'c3'])
    const subject = model.folders[0].subjects[0]
    const builtNote = subject.notes[0]
    assert.deepEqual(builtNote.sections.map((section) => section.heading), ['Reading'])
    assert.deepEqual(
      builtNote.sections[0].cards.map((card) => [card.cardId, card.title]),
      [['c1', 'Triple point']],
    )
    assert.deepEqual(
      builtNote.sections[0].children[0].cards.map((card) => card.cardId),
      ['c2'],
    )
    // A card linked straight from the note, outside any section, stays with the note.
    assert.deepEqual(builtNote.cards, [{ cardId: 'c3', title: null }])
    assert.equal(builtNote.cardCount, 3)
    assert.equal(subject.cardCount, 3)
    assert.equal(model.cardCount, 3)
    assert.equal(model.noteCount, 1)
  })

  it('collects cards no note links into one folder per subject', () => {
    const note = makeNote('n1', 'physics', 'Phase changes', [
      {
        type: 'section',
        heading: 'Reading',
        intro_markdown: null,
        children: [
          { type: 'card_ref', card_id: 'linked' },
          { type: 'card_ref', card_id: 'linked-other-subject' },
        ],
      },
    ])
    const cards = [
      makeCard('linked', 'physics', 'Linked'),
      makeCard('orphan', 'physics', 'Orphan'),
      makeCard('linked-other-subject', 'math', 'Linked from physics'),
    ]

    const model = buildSubjectTree({
      groups: [makeGroup('g1', 'Science', null, ['physics', 'math'])],
      subjects: ['physics', 'math'],
      notes: [note],
      cards,
    })

    const folders = folderSubjects(model.folders)
    assert.deepEqual([...folders.values()], [['math', 'physics'].sort()])
    const [math, physics] = model.folders[0].subjects
    assert.equal(math.subject, 'math')
    assert.deepEqual(math.notes, [])
    assert.deepEqual(math.orphanCards, [])
    assert.deepEqual(physics.orphanCards.map((card) => card.cardId), ['orphan'])
    // Linked cards appear only under the note; the unlinked one only in its folder.
    const shown = physics.notes
      .flatMap((built) => [
        ...built.cards,
        ...built.sections.flatMap((section) => section.cards),
      ])
      .map((card) => card.cardId)
    assert.deepEqual(shown.sort(), ['linked', 'linked-other-subject'])
  })

  it('puts subjects that no group names into the ungrouped folder', () => {
    const model = emptyModel(
      ['physics', 'history', 'math'],
      [
        makeGroup('g1', 'Science', null, [], 0),
        makeGroup('g1a', 'Physics', 'g1', ['physics'], 0),
      ],
    )
    assert.deepEqual(folderSubjects(model.folders), new Map([['g1', []], ['g1a', ['physics']]]))
    assert.deepEqual(model.ungrouped.map((subject) => subject.subject), ['history', 'math'])
    assert.equal(model.isEmpty, false)
  })

  it('drops groups that would show as empty shells', () => {
    const model = emptyModel(
      ['physics'],
      [
        makeGroup('g1', 'Science', null, []),
        makeGroup('g1a', 'Physics', 'g1', ['physics']),
        makeGroup('g2', 'Empty', null, ['deleted-subject']),
      ],
    )
    assert.deepEqual(model.folders.map((folder) => folder.id), ['g1'])
    assert.deepEqual(model.folders[0].children.map((folder) => folder.id), ['g1a'])
  })

  it('agrees with the sidebar grouping', () => {
    const groups = [
      makeGroup('g2', 'Second', null, ['math', 'history'], 5),
      makeGroup('g1', 'First', null, [], 1),
      makeGroup('g1a', 'First child', 'g1', ['physics'], 0),
      makeGroup('g3', 'Third', null, [], 9),
    ]
    const subjects = ['physics', 'math']
    const model = emptyModel(subjects, groups)

    const home = folderSubjects(model.folders)
    const sidebar = flattenSubjectGroupTree(buildSubjectGroupTree(groups)).filter(
      (node) => home.has(node.group.id),
    )

    assert.deepEqual([...home.keys()], sidebar.map((node) => node.group.id))
    for (const node of sidebar) {
      const expected = node.group.subjects
        .filter((subject) => subjects.includes(subject))
        .sort((a, b) => a.localeCompare(b))
      assert.deepEqual(home.get(node.group.id), expected, node.group.name)
    }
  })

  it('narrows the tree to one group when one is selected', () => {
    const groups = [
      makeGroup('g1', 'Science', null, ['physics']),
      makeGroup('g2', 'Humanities', null, ['history']),
    ]
    const model = buildSubjectTree({
      groups,
      subjects: ['physics', 'history'],
      notes: [],
      cards: [],
      restrictTo: ['physics'],
    })
    assert.deepEqual(model.folders.map((folder) => folder.id), ['g1'])
    assert.deepEqual(model.ungrouped, [])
  })
})

describe('exam branch', () => {
  it('orders exam sets by year and splits questions over their groups', () => {
    const exams = [
      makeExamSet('e-old', 'physics', 'Older paper', 2022),
      makeExamSet('e-new', 'physics', 'Newer paper', 2024),
      makeExamSet('e-none', 'physics', 'No year', null),
    ]
    const questions = [
      makeQuestion('q1', 'physics', 'e-new', 'grp-b'),
      makeQuestion('q2', 'physics', 'e-new', null),
      makeQuestion('q3', 'physics', 'e-new', 'grp-a'),
      makeQuestion('q4', 'physics', 'e-new', 'grp-b'),
      makeQuestion('q5', 'physics', null, null),
    ]

    const tree = buildSubjectExamTree(exams, questions)

    assert.deepEqual(tree.branches.map((branch) => branch.examSetId), ['e-new', 'e-old', 'e-none'])
    assert.deepEqual(tree.branches[0].groups, [
      { groupId: 'grp-b', questionIds: ['q1', 'q4'] },
      { groupId: 'grp-a', questionIds: ['q3'] },
    ])
    assert.deepEqual(tree.branches[0].looseQuestionIds, ['q2'])
    assert.equal(tree.branches[0].questionCount, 4)
    assert.deepEqual(tree.branches[1].groups, [])
    assert.equal(tree.branches[1].questionCount, 0)
    assert.deepEqual(tree.looseQuestionIds, ['q5'])
  })
})

describe('expanded folders storage', () => {
  function memoryStore(initial: string | null): KeyValueStore & { value: string | null } {
    return {
      value: initial,
      getItem() {
        return this.value
      },
      setItem(_key: string, value: string) {
        this.value = value
      },
    }
  }

  it('round-trips the open folders', () => {
    const store = memoryStore(null)
    assert.equal(readExpandedIds(store), null)
    writeExpandedIds(store, ['folder:a', 'note:b'])
    assert.deepEqual([...(readExpandedIds(store) ?? [])], ['folder:a', 'note:b'])
  })

  it('separates "nothing saved" from "everything closed"', () => {
    const store = memoryStore(JSON.stringify([]))
    assert.deepEqual(readExpandedIds(store), new Set<string>())
  })

  it('reads garbage as no saved state', () => {
    assert.equal(readExpandedIds(memoryStore('{not json')), null)
    assert.equal(readExpandedIds(memoryStore('{"a":1}')), null)
    assert.equal(readExpandedIds(memoryStore('')), null)
  })

  it('keeps only the ids a list actually holds', () => {
    const store = memoryStore(JSON.stringify([1, 'folder:a', null, 'folder:b']))
    assert.deepEqual([...(readExpandedIds(store) ?? [])], ['folder:a', 'folder:b'])
  })

  it('keeps working when storage throws', () => {
    const broken: KeyValueStore = {
      getItem() {
        throw new Error('denied')
      },
      setItem() {
        throw new Error('denied')
      },
    }
    assert.equal(readExpandedIds(broken), null)
    assert.doesNotThrow(() => writeExpandedIds(broken, ['folder:a']))
    assert.equal(readExpandedIds(null), null)
    assert.doesNotThrow(() => writeExpandedIds(null, ['folder:a']))
  })

  it('writes under the shared key as a JSON list', () => {
    const store = memoryStore(null)
    writeExpandedIds(store, ['folder:a'])
    assert.deepEqual(JSON.parse(store.value ?? '[]'), ['folder:a'])
    assert.equal(typeof SUBJECT_TREE_STORAGE_KEY, 'string')
  })

  it('has no browser storage under node', () => {
    assert.equal(browserStore(), null)
  })
})
