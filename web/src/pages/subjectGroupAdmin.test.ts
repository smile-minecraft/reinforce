import assert from 'node:assert/strict'
import { describe, test } from 'node:test'
import type { SubjectGroup } from '../api/types.ts'
import {
  addSubjectToGroup,
  canMoveGroupUnder,
  moveGroup,
  moveGroupDown,
  moveGroupUp,
  removeSubjectFromGroup,
  siblingGroups,
  ungroupedSubjects,
} from './subjectGroupAdmin.ts'

function makeGroup(
  id: string,
  name: string,
  parent_id: string | null,
  subjects: string[] = [],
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

const groups: SubjectGroup[] = [
  makeGroup('root-a', 'Root A', null, ['chemistry'], 0),
  makeGroup('root-b', 'Root B', null, [], 1),
  makeGroup('child-a1', 'Child A1', 'root-a', ['physics'], 0),
  makeGroup('child-a2', 'Child A2', 'root-a', [], 1),
  makeGroup('grandchild', 'Grandchild', 'child-a1', [], 0),
  makeGroup('lonely', 'Lonely', null, ['biology'], 2),
]

function patchOf(result: ReturnType<typeof moveGroup>, id: string) {
  return result?.patches.find((p) => p.id === id)?.body
}

describe('subject group moves', () => {
  test('moving a group into another group renumbers both sibling lists', () => {
    const result = moveGroup(groups, 'root-b', 'root-a', 1)
    assert.ok(result)
    // root-b already sat at slot 1, so only its parent changes in the PATCH.
    assert.deepEqual(patchOf(result, 'root-b'), { parent_id: 'root-a' })
    assert.deepEqual(patchOf(result, 'child-a2'), { sort_order: 2 })
    assert.equal(patchOf(result, 'root-a'), undefined)
    assert.equal(patchOf(result, 'child-a1'), undefined)
    const moved = result.nextGroups.find((g) => g.id === 'root-b')
    assert.equal(moved?.parent_id, 'root-a')
    assert.equal(moved?.sort_order, 1)
    assert.deepEqual(siblingGroups(result.nextGroups, 'root-a').map((g) => g.id), [
      'child-a1',
      'root-b',
      'child-a2',
    ])
    assert.deepEqual(siblingGroups(result.nextGroups, null).map((g) => g.id), ['root-a', 'lonely'])
    assert.deepEqual(patchOf(result, 'lonely'), { sort_order: 1 })
  })

  test('moving within the same parent swaps the neighbouring slots', () => {
    const up = moveGroupUp(groups, 'child-a2')
    assert.ok(up)
    assert.deepEqual(patchOf(up, 'child-a2'), { sort_order: 0 })
    assert.deepEqual(patchOf(up, 'child-a1'), { sort_order: 1 })
    assert.equal(up.patches.length, 2)

    const down = moveGroupDown(groups, 'child-a1')
    assert.ok(down)
    assert.deepEqual(patchOf(down, 'child-a1'), { sort_order: 1 })
    assert.deepEqual(patchOf(down, 'child-a2'), { sort_order: 0 })
  })

  test('the first and last siblings cannot move further', () => {
    assert.equal(moveGroupUp(groups, 'child-a1'), null)
    assert.equal(moveGroupDown(groups, 'child-a2'), null)
    assert.equal(moveGroupUp(groups, 'missing'), null)
  })

  test('a group cannot be dragged into itself or its own descendant', () => {
    assert.equal(canMoveGroupUnder(groups, 'root-a', 'root-a'), false)
    assert.equal(canMoveGroupUnder(groups, 'root-a', 'child-a1'), false)
    assert.equal(canMoveGroupUnder(groups, 'root-a', 'grandchild'), false)
    assert.equal(canMoveGroupUnder(groups, 'root-a', 'root-b'), true)
    assert.equal(canMoveGroupUnder(groups, 'root-a', null), true)
    assert.equal(moveGroup(groups, 'root-a', 'grandchild', 0), null)
    assert.equal(moveGroup(groups, 'root-a', 'root-a', 0), null)
  })

  test('moving to the top level clears the parent', () => {
    const result = moveGroup(groups, 'child-a2', null)
    assert.ok(result)
    assert.deepEqual(patchOf(result, 'child-a2'), { parent_id: null, sort_order: 3 })
    assert.deepEqual(siblingGroups(result.nextGroups, null).map((g) => g.id), [
      'root-a',
      'root-b',
      'lonely',
      'child-a2',
    ])
  })

  test('a target index past the end lands last, before the start lands first', () => {
    const last = moveGroup(groups, 'lonely', 'root-a', 99)
    assert.ok(last)
    assert.equal(last.nextGroups.find((g) => g.id === 'lonely')?.sort_order, 2)
    const first = moveGroup(groups, 'lonely', 'root-a', -5)
    assert.ok(first)
    assert.equal(first.nextGroups.find((g) => g.id === 'lonely')?.sort_order, 0)
  })

  test('adding a subject moves it out of the group that held it', () => {
    const result = addSubjectToGroup(groups, 'child-a2', 'physics')
    assert.ok(result)
    assert.deepEqual(patchOf(result, 'child-a2'), { subjects: ['physics'] })
    assert.deepEqual(patchOf(result, 'child-a1'), { subjects: [] })
    assert.equal(result.patches.length, 2)
    assert.deepEqual(result.nextGroups.find((g) => g.id === 'child-a1')?.subjects, [])
  })

  test('adding an ungrouped subject only patches the target group', () => {
    const result = addSubjectToGroup(groups, 'root-b', 'geology')
    assert.ok(result)
    assert.deepEqual(result.patches, [{ id: 'root-b', body: { subjects: ['geology'] } }])
  })

  test('removing a subject patches only its own group', () => {
    const result = removeSubjectFromGroup(groups, 'root-a', 'chemistry')
    assert.ok(result)
    assert.deepEqual(result.patches, [{ id: 'root-a', body: { subjects: [] } }])
    assert.deepEqual(removeSubjectFromGroup(groups, 'root-a', 'physics')?.patches, [])
    assert.equal(removeSubjectFromGroup(groups, 'missing', 'physics'), null)
  })

  test('ungrouped subjects are the ones no group names', () => {
    assert.deepEqual(ungroupedSubjects(groups, ['physics', 'geology', 'chemistry', 'astronomy']), [
      'astronomy',
      'geology',
    ])
  })
})
