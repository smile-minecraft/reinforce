import type { SubjectGroup, UpdateSubjectGroupRequest } from '../api/types.ts'
import { isDescendantOrSelf } from '../workspace/workspaceLogic.ts'

/**
 * Pure move math for the subjects admin page.
 *
 * Every function here only reads the groups it is given and returns the
 * PATCH bodies to send (plus the next list, for the on-screen preview).
 * Nothing touches the network, so the rules can be unit tested on their own:
 * - a group may never become its own child, so a move into itself or one of
 *   its descendants is refused before anything is sent;
 * - siblings keep a dense 0-based order after a move, one PATCH per group
 *   whose slot or parent actually changed;
 * - a subject lives on exactly the group that names it, so adding it to one
 *   group removes it from every other group that named it.
 */

export interface GroupPatch {
  id: string
  body: UpdateSubjectGroupRequest
}

export interface MoveResult {
  patches: GroupPatch[]
  nextGroups: SubjectGroup[]
}

function byId(groups: SubjectGroup[]): Map<string, SubjectGroup> {
  return new Map(groups.map((g) => [g.id, g]))
}

/** Siblings under one parent, in tree order (sort_order, then name, then id). */
export function siblingGroups(groups: SubjectGroup[], parentId: string | null): SubjectGroup[] {
  return groups
    .filter((g) => (g.parent_id ?? null) === parentId)
    .sort((a, b) => a.sort_order - b.sort_order || a.name.localeCompare(b.name) || a.id.localeCompare(b.id))
}

/** What the tree shows when a parent id points at a group that no longer exists. */
function knownParent(groups: SubjectGroup[], parentId: string | null): string | null {
  if (!parentId) return null
  return groups.some((g) => g.id === parentId) ? parentId : null
}

/**
 * Renumber one sibling list to 0..n-1 and collect a PATCH for every group
 * whose parent or slot changed. Groups whose place did not move are left out.
 */
function renumberSiblings(
  groups: SubjectGroup[],
  parentId: string | null,
  orderedIds: string[],
  patches: Map<string, UpdateSubjectGroupRequest>,
): void {
  const current = byId(groups)
  orderedIds.forEach((id, index) => {
    const group = current.get(id)
    if (!group) return
    const body: UpdateSubjectGroupRequest = {}
    if ((group.parent_id ?? null) !== parentId) body.parent_id = parentId
    if (group.sort_order !== index) body.sort_order = index
    if (Object.keys(body).length > 0) {
      patches.set(id, { ...patches.get(id), ...body })
    }
  })
}

function applyPatches(groups: SubjectGroup[], patches: Map<string, UpdateSubjectGroupRequest>): SubjectGroup[] {
  return groups.map((g) => {
    const body = patches.get(g.id)
    if (!body) return g
    return {
      ...g,
      parent_id: body.parent_id !== undefined ? body.parent_id : g.parent_id,
      name: body.name !== undefined ? body.name : g.name,
      sort_order: body.sort_order !== undefined ? body.sort_order : g.sort_order,
      subjects: body.subjects !== undefined ? [...body.subjects] : g.subjects,
    }
  })
}

export function toGroupPatches(patches: Map<string, UpdateSubjectGroupRequest>): GroupPatch[] {
  return [...patches.entries()].map(([id, body]) => ({ id, body }))
}

/** Whether a group may be placed under the given parent (null = top level). */
export function canMoveGroupUnder(
  groups: SubjectGroup[],
  groupId: string,
  targetParentId: string | null,
): boolean {
  const known = knownParent(groups, targetParentId)
  if (known === null) return targetParentId === null
  return !isDescendantOrSelf(groups, known, groupId)
}

/**
 * Move a group under a new parent, landing at targetIndex among its new
 * siblings (clamped to the ends). Returns null when the move would create a
 * cycle or the group does not exist.
 */
export function moveGroup(
  groups: SubjectGroup[],
  groupId: string,
  targetParentId: string | null,
  targetIndex?: number,
): MoveResult | null {
  const current = byId(groups)
  const group = current.get(groupId)
  if (!group) return null
  const parentId = knownParent(groups, targetParentId)
  if (targetParentId !== null && parentId === null) return null
  if (!canMoveGroupUnder(groups, groupId, parentId)) return null

  const oldParentId = knownParent(groups, group.parent_id)
  const sameParent = oldParentId === parentId
  const oldSiblings = siblingGroups(groups, oldParentId).map((g) => g.id)
  const remaining = oldSiblings.filter((id) => id !== groupId)

  const newSiblings = sameParent ? [...remaining] : siblingGroups(groups, parentId).map((g) => g.id)
  const wanted = targetIndex === undefined ? newSiblings.length : targetIndex
  const index = Math.max(0, Math.min(wanted, newSiblings.length))
  newSiblings.splice(index, 0, groupId)

  const patches = new Map<string, UpdateSubjectGroupRequest>()
  if (!sameParent) {
    renumberSiblings(groups, oldParentId, remaining, patches)
    renumberSiblings(groups, parentId, newSiblings, patches)
  } else {
    renumberSiblings(groups, parentId, newSiblings, patches)
  }
  return { patches: toGroupPatches(patches), nextGroups: applyPatches(groups, patches) }
}

/** Swap a group with the sibling right before it. Null at the top or for an unknown group. */
export function moveGroupUp(groups: SubjectGroup[], groupId: string): MoveResult | null {
  const group = byId(groups).get(groupId)
  if (!group) return null
  const parentId = knownParent(groups, group.parent_id)
  const siblings = siblingGroups(groups, parentId)
  const index = siblings.findIndex((g) => g.id === groupId)
  if (index <= 0) return null
  return moveGroup(groups, groupId, parentId, index - 1)
}

/** Swap a group with the sibling right after it. Null at the bottom or for an unknown group. */
export function moveGroupDown(groups: SubjectGroup[], groupId: string): MoveResult | null {
  const group = byId(groups).get(groupId)
  if (!group) return null
  const parentId = knownParent(groups, group.parent_id)
  const siblings = siblingGroups(groups, parentId)
  const index = siblings.findIndex((g) => g.id === groupId)
  if (index < 0 || index >= siblings.length - 1) return null
  return moveGroup(groups, groupId, parentId, index + 1)
}

/**
 * Put a subject into one group. The subject leaves every other group that
 * named it, so it never sits in two groups at once.
 */
export function addSubjectToGroup(groups: SubjectGroup[], groupId: string, subject: string): MoveResult | null {
  if (!byId(groups).has(groupId)) return null
  const patches = new Map<string, UpdateSubjectGroupRequest>()
  for (const group of groups) {
    const has = group.subjects.includes(subject)
    if (group.id === groupId) {
      if (!has) patches.set(group.id, { subjects: [...group.subjects, subject].sort() })
    } else if (has) {
      patches.set(group.id, { subjects: group.subjects.filter((s) => s !== subject) })
    }
  }
  return { patches: toGroupPatches(patches), nextGroups: applyPatches(groups, patches) }
}

/** Take a subject out of one group, leaving the other groups untouched. */
export function removeSubjectFromGroup(
  groups: SubjectGroup[],
  groupId: string,
  subject: string,
): MoveResult | null {
  const group = byId(groups).get(groupId)
  if (!group) return null
  if (!group.subjects.includes(subject)) return { patches: [], nextGroups: groups }
  const patches = new Map<string, UpdateSubjectGroupRequest>([
    [groupId, { subjects: group.subjects.filter((s) => s !== subject) }],
  ])
  return { patches: toGroupPatches(patches), nextGroups: applyPatches(groups, patches) }
}

/** Subjects that no group names, in name order. */
export function ungroupedSubjects(groups: SubjectGroup[], subjects: string[]): string[] {
  const grouped = new Set<string>()
  for (const group of groups) {
    for (const subject of group.subjects) grouped.add(subject)
  }
  return subjects.filter((s) => !grouped.has(s)).sort((a, b) => a.localeCompare(b))
}
