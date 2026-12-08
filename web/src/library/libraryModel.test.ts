import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { LibraryEntry, LibraryFolder, LibraryTree } from '../api/types.ts'
import { buildMineTree, mineFolderIds } from './libraryModel.ts'

const owner = { id: 'u1', display_name: 'Avery' }

function entry(partial: Partial<LibraryEntry> & Pick<LibraryEntry, 'kind' | 'id' | 'subject'>): LibraryEntry {
  return {
    title: partial.id,
    visibility: 'private',
    owner,
    updated_at: '2026-01-01T00:00:00Z',
    exam_set_id: null,
    ...partial,
  }
}

function folder(partial: Partial<LibraryFolder> & Pick<LibraryFolder, 'id' | 'name'>): LibraryFolder {
  return {
    parent_id: null,
    sort_order: 0,
    subjects: [],
    created_at: '',
    updated_at: '',
    ...partial,
  }
}

describe('buildMineTree', () => {
  it('reports an empty library', () => {
    const model = buildMineTree({ folders: [], entries: [] })
    assert.equal(model.isEmpty, true)
    assert.deepEqual(model.folders, [])
    assert.deepEqual(model.ungrouped, [])
  })

  it('places subjects in folders, nests folders and keeps empty subjects', () => {
    const model = buildMineTree({
      folders: [
        folder({ id: 'f1', name: 'Term 1', subjects: ['biology', 'chemistry'] }),
        folder({ id: 'f2', name: 'Labs', parent_id: 'f1', sort_order: 1, subjects: ['biology'] }),
      ],
      entries: [
        entry({ kind: 'note', id: 'n1', subject: 'biology' }),
        entry({ kind: 'knowledge_card', id: 'c1', subject: 'biology' }),
        entry({ kind: 'note', id: 'n2', subject: 'history' }),
      ],
    })
    assert.equal(model.isEmpty, false)
    assert.equal(model.folders.length, 1)
    assert.deepEqual(
      model.folders[0].subjects.map((s) => s.name),
      ['biology', 'chemistry'],
    )
    assert.equal(model.folders[0].children[0].folder.id, 'f2')
    // biology is already placed in the first folder that lists it.
    assert.deepEqual(model.folders[0].children[0].subjects, [])
    assert.deepEqual(model.folders[0].subjects[1].notes, [])
    assert.deepEqual(model.ungrouped.map((s) => s.name), ['history'])
    assert.deepEqual(mineFolderIds(model.folders), ['f1', 'f2'])
  })

  it('groups questions under their exam set and collects practice ids', () => {
    const model = buildMineTree({
      folders: [],
      entries: [
        entry({ kind: 'exam_set', id: 'e1', subject: 'biology' }),
        entry({ kind: 'question_card', id: 'q1', subject: 'biology', exam_set_id: 'e1' }),
        entry({ kind: 'question_card', id: 'q2', subject: 'biology' }),
      ],
    })
    const subject = model.ungrouped[0]
    assert.deepEqual(subject.exams[0].questions.map((q) => q.id), ['q1'])
    assert.deepEqual(subject.questions.map((q) => q.id), ['q2'])
    assert.deepEqual(subject.questionIds.sort(), ['q1', 'q2'])
  })

  it('treats missing folders and entries as an empty library', () => {
    const missing = buildMineTree({} as LibraryTree)
    assert.equal(missing.isEmpty, true)
    assert.deepEqual(missing.folders, [])
    assert.deepEqual(missing.ungrouped, [])
    assert.deepEqual(missing.subjectNames, [])

    const onlyEntries = buildMineTree({
      folders: undefined,
      entries: [entry({ kind: 'note', id: 'n1', subject: 'biology' })],
    } as unknown as LibraryTree)
    assert.equal(onlyEntries.isEmpty, false)
    assert.deepEqual(onlyEntries.folders, [])
    assert.deepEqual(onlyEntries.ungrouped.map((s) => s.name), ['biology'])
    assert.deepEqual(onlyEntries.ungrouped[0].notes.map((n) => n.id), ['n1'])

    const onlyFolders = buildMineTree({
      folders: [folder({ id: 'f1', name: 'Term 1', subjects: ['biology'] })],
      entries: undefined,
    } as unknown as LibraryTree)
    assert.equal(onlyFolders.isEmpty, false)
    assert.deepEqual(onlyFolders.folders[0].subjects.map((s) => s.name), ['biology'])

    const wrongTypes = buildMineTree({
      folders: null,
      entries: 'not-an-array',
    } as unknown as LibraryTree)
    assert.equal(wrongTypes.isEmpty, true)
    assert.deepEqual(wrongTypes.folders, [])
    assert.deepEqual(wrongTypes.ungrouped, [])
  })

  it('survives a null tree input', () => {
    const model = buildMineTree(null as unknown as LibraryTree)
    assert.equal(model.isEmpty, true)
    assert.deepEqual(model.folders, [])
    assert.deepEqual(model.ungrouped, [])
  })

  it('survives a folder cycle without recursing forever', () => {
    const model = buildMineTree({
      folders: [
        folder({ id: 'a', name: 'A', parent_id: 'b' }),
        folder({ id: 'b', name: 'B', parent_id: 'a' }),
      ],
      entries: [],
    })
    assert.deepEqual(model.folders, [])
  })
})
