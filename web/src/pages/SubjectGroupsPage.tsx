import { ChevronDown, ChevronRight, FolderPlus, GripVertical, Plus, Trash2 } from 'lucide-react'
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react'
import { useTranslation } from 'react-i18next'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import { useKnowledgeCards } from '../api/hooks/useKnowledgeCards'
import { useNotes } from '../api/hooks/useNotes'
import { useQuestions } from '../api/hooks/useQuestions'
import {
  subjectGroupKeys,
  useCreateSubjectGroup,
  useDeleteSubjectGroup,
  useSubjectGroups,
  useUpdateSubjectGroup,
} from '../api/hooks/useSubjectGroups'
import type { SubjectGroup } from '../api/types'
import { Notice } from '../components/Notice'
import { PageHeader } from '../components/PageHeader'
import { deriveManageAccess } from '../lib/authLogic'
import { buildSubjectFolders, type SubjectFolderNode } from '../workspace/subjectTree'
import { useQueryClient } from '@tanstack/react-query'
import {
  addSubjectToGroup,
  canMoveGroupUnder,
  moveGroup,
  moveGroupDown,
  moveGroupUp,
  removeSubjectFromGroup,
  siblingGroups,
  ungroupedSubjects,
  type MoveResult,
} from './subjectGroupAdmin'

type Selection = { kind: 'group'; id: string } | { kind: 'subject'; subject: string } | null
type DragPayload = { kind: 'group'; id: string } | { kind: 'subject'; subject: string }

interface DropTarget {
  type: 'group'
  parentId: string | null
  index: number
  groupId: string
}

function countsText(
  t: (key: string, opts?: Record<string, unknown>) => string,
  notes: number,
  cards: number,
  questions: number,
) {
  return t('workspace.groups.admin.subjectCounts', { notes, cards, questions })
}

export function SubjectGroupsPage() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const { data: status, isLoading: authLoading } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(status?.authenticated))
  const manage = deriveManageAccess(status, session?.caps)

  const groupsQuery = useSubjectGroups()
  const notesQuery = useNotes()
  const cardsQuery = useKnowledgeCards()
  const { data: allQuestions } = useQuestions()
  const createGroup = useCreateSubjectGroup()
  const updateGroup = useUpdateSubjectGroup()
  const deleteGroup = useDeleteSubjectGroup()

  const serverGroups = useMemo(() => groupsQuery.data ?? [], [groupsQuery.data])
  const [previewGroups, setPreviewGroups] = useState<SubjectGroup[] | null>(null)
  const [selection, setSelection] = useState<Selection>(null)
  const [dragPayload, setDragPayload] = useState<DragPayload | null>(null)
  const [dropTarget, setDropTarget] = useState<DropTarget | null>(null)
  const [closedGroups, setClosedGroups] = useState<Set<string>>(new Set())
  const [notice, setNotice] = useState<string | null>(null)
  const [noticeTone, setNoticeTone] = useState<'bad' | 'ok'>('bad')
  const [draftName, setDraftName] = useState('')
  const [editingNameId, setEditingNameId] = useState<string | null>(null)
  const [newGroupName, setNewGroupName] = useState('')
  const [pendingMove, setPendingMove] = useState<Selection>(null)

  const showNotice = useCallback((message: string, tone: 'bad' | 'ok' = 'bad') => {
    setNotice(message)
    setNoticeTone(tone)
  }, [])

  const groups = previewGroups ?? serverGroups

  const notes = useMemo(
    () => (notesQuery.data ?? []).filter((note) => note.visibility !== 'private'),
    [notesQuery.data],
  )
  const cards = useMemo(
    () => (cardsQuery.data ?? []).filter((card) => card.visibility !== 'private'),
    [cardsQuery.data],
  )
  const questions = useMemo(
    () => (allQuestions ?? []).filter((q) => q.visibility !== 'private'),
    [allQuestions],
  )
  const subjects = useMemo(() => {
    const set = new Set<string>()
    for (const note of notes) set.add(note.subject)
    for (const card of cards) set.add(card.subject)
    for (const q of questions) set.add(q.subject)
    return Array.from(set).sort((a, b) => a.localeCompare(b))
  }, [notes, cards, questions])

  const countsBySubject = useMemo(() => {
    const map = new Map<string, { notes: number; cards: number; questions: number }>()
    const bump = (subject: string, key: 'notes' | 'cards' | 'questions') => {
      const entry = map.get(subject) ?? { notes: 0, cards: 0, questions: 0 }
      entry[key] += 1
      map.set(subject, entry)
    }
    for (const note of notes) bump(note.subject, 'notes')
    for (const card of cards) bump(card.subject, 'cards')
    for (const q of questions) bump(q.subject, 'questions')
    return map
  }, [notes, cards, questions])

  const tree = useMemo(() => buildSubjectFolders(groups, subjects), [groups, subjects])
  const ungrouped = useMemo(() => ungroupedSubjects(groups, subjects), [groups, subjects])
  const groupById = useMemo(() => new Map(groups.map((g) => [g.id, g])), [groups])

  const selectedGroup =
    selection?.kind === 'group' ? (groupById.get(selection.id) ?? null) : null
  const selectedSubject = selection?.kind === 'subject' ? selection.subject : null

  useEffect(() => {
    if (!serverGroups.length || selection) return
    setSelection({ kind: 'group', id: serverGroups[0].id })
  }, [serverGroups, selection])

  useEffect(() => {
    setDraftName(selectedGroup ? selectedGroup.name : '')
  }, [selectedGroup?.id, selectedGroup?.name])

  const runMove = useCallback(
    (result: MoveResult | null, failMessage: string) => {
      if (!result) {
        showNotice(t('workspace.groups.admin.cannotMoveIntoOwn'))
        return
      }
      if (result.patches.length === 0) return
      setPreviewGroups(result.nextGroups)
      let chain: Promise<unknown> = Promise.resolve()
      for (const patch of result.patches) {
        chain = chain.then(() => updateGroup.mutateAsync({ id: patch.id, body: patch.body }))
      }
      void chain
        .then(() => {
          setPreviewGroups(null)
          void queryClient.invalidateQueries({ queryKey: subjectGroupKeys.all })
          showNotice(t('workspace.groups.admin.saved'), 'ok')
        })
        .catch((err) => {
          setPreviewGroups(null)
          showNotice(localizedErrorMessage(err, asApiErrorTranslator(t)) || failMessage)
        })
    },
    [queryClient, serverGroups, showNotice, t, updateGroup],
  )

  function handleGroupDrop() {
    if (!dragPayload || !dropTarget) return
    const target = dropTarget
    setDragPayload(null)
    setDropTarget(null)
    if (dragPayload.kind === 'subject') {
      void runMove(
        addSubjectToGroup(groups, target.groupId, dragPayload.subject),
        t('workspace.groups.admin.saved'),
      )
      setSelection({ kind: 'group', id: target.groupId })
      return
    }
    void runMove(
      moveGroup(groups, dragPayload.id, target.parentId, target.index),
      t('workspace.groups.admin.cannotMoveIntoOwn'),
    )
    setSelection({ kind: 'group', id: dragPayload.id })
  }

  function onRowDragOver(event: DragEvent<HTMLDivElement>, node: SubjectFolderNode) {
    if (!dragPayload) return
    event.preventDefault()
    event.stopPropagation()
    const rect = event.currentTarget.getBoundingClientRect()
    const ratio = rect.height > 0 ? (event.clientY - rect.top) / rect.height : 0.5
    const parentId = node.group.parent_id ?? null
    if (dragPayload.kind === 'subject') {
      setDropTarget({ type: 'group', parentId: node.group.id, index: 0, groupId: node.group.id })
      return
    }
    if (ratio < 0.25) {
      setDropTarget({ type: 'group', parentId, index: siblingIndex(groups, parentId, node.group.id), groupId: node.group.id })
    } else if (ratio > 0.75) {
      setDropTarget({ type: 'group', parentId, index: siblingIndex(groups, parentId, node.group.id) + 1, groupId: node.group.id })
    } else {
      if (!canMoveGroupUnder(groups, dragPayload.id, node.group.id)) {
        setDropTarget(null)
        return
      }
      setDropTarget({ type: 'group', parentId: node.group.id, index: siblingGroups(groups, node.group.id).length, groupId: node.group.id })
    }
  }

  function onRowDragStart(event: DragEvent, payload: DragPayload) {
    setDragPayload(payload)
    event.dataTransfer.effectAllowed = 'move'
    try {
      event.dataTransfer.setData('text/plain', payload.kind === 'group' ? payload.id : payload.subject)
    } catch {
      // Some browsers refuse setData during dragover-adjacent flows; the state above still carries the drag.
    }
  }

  function onDragEnd() {
    setDragPayload(null)
    setDropTarget(null)
  }

  function siblingIndex(list: SubjectGroup[], parentId: string | null, id: string): number {
    return siblingGroups(list, parentId).findIndex((g) => g.id === id)
  }

  function handleNameSave() {
    if (!selectedGroup) return
    const name = draftName.trim()
    if (!name) {
      showNotice(t('workspace.groups.admin.nameEmpty'))
      return
    }
    if (name === selectedGroup.name) {
      setEditingNameId(null)
      return
    }
    const before = selectedGroup.name
    setEditingNameId(null)
    updateGroup.mutate({ id: selectedGroup.id, body: { name } }, {
      onError: (err) => {
        setDraftName(before)
        showNotice(localizedErrorMessage(err, asApiErrorTranslator(t)) || t('workspace.groups.admin.nameFailed'))
      },
      onSuccess: () => showNotice(t('workspace.groups.admin.saved'), 'ok'),
    })
  }

  function handleCreate(parentId: string | null) {
    const name = (parentId === null ? newGroupName : newChildName(parentId)).trim()
    if (!name) {
      showNotice(t('workspace.groups.admin.nameEmpty'))
      return
    }
    createGroup.mutate(
      { parent_id: parentId, name, subjects: [] },
      {
        onSuccess: (created) => {
          if (parentId === null) setNewGroupName('')
          else setChildNames((prev) => ({ ...prev, [parentId]: '' }))
          setSelection({ kind: 'group', id: created.id })
          setClosedGroups((prev) => new Set([...prev].filter((id) => id !== created.id && id !== parentId)))
          showNotice(t('workspace.groups.admin.saved'), 'ok')
        },
        onError: (err) => {
          showNotice(localizedErrorMessage(err, asApiErrorTranslator(t)) || t('workspace.groups.admin.createFailed'))
        },
      },
    )
  }

  const [childNames, setChildNames] = useState<Record<string, string>>({})
  function newChildName(parentId: string) {
    return childNames[parentId] ?? ''
  }

  async function handleDelete() {
    if (!selectedGroup) return
    if (!window.confirm(t('workspace.groups.admin.deleteConfirm'))) return
    const deletedId = selectedGroup.id
    try {
      await deleteGroup.mutateAsync(deletedId)
      setSelection((prev) => (prev?.kind === 'group' && prev.id === deletedId ? null : prev))
      setPreviewGroups(null)
      showNotice(t('workspace.groups.admin.saved'), 'ok')
    } catch (err) {
      setSelection({ kind: 'group', id: deletedId })
      showNotice(localizedErrorMessage(err, asApiErrorTranslator(t)))
    }
  }

  function keyboardMoveGroup(groupId: string, direction: 'up' | 'down' | 'top' | string) {
    if (direction === 'up') void runMove(moveGroupUp(groups, groupId), t('workspace.groups.admin.cannotMoveIntoOwn'))
    else if (direction === 'down') void runMove(moveGroupDown(groups, groupId), t('workspace.groups.admin.cannotMoveIntoOwn'))
    else {
      void runMove(moveGroup(groups, groupId, direction === 'top' ? null : direction), t('workspace.groups.admin.cannotMoveIntoOwn'))
    }
    setPendingMove(null)
  }

  if (authLoading) {
    return (
      <div className="rf-pane-scroll flex-1 overflow-y-auto">
        <div className="rf-page">
          <p className="py-6 text-sm text-ink-muted">{t('common.loading')}</p>
        </div>
      </div>
    )
  }

  if (!manage.subjects) {
    return (
      <div className="rf-pane-scroll flex-1 overflow-y-auto">
        <div className="rf-page">
          <PageHeader title={t('workspace.groups.admin.title')} description={t('workspace.groups.admin.subtitle')} />
          <p className="py-6 text-sm text-ink-muted">{t('settings.noAccess')}</p>
        </div>
      </div>
    )
  }

  const flatNodes = flattenNodes(tree)

  function renderNode(node: SubjectFolderNode) {
    const isClosed = closedGroups.has(node.group.id)
    const isCollapsed = isClosed && node.children.length > 0
    const isOpen = !isCollapsed
    const isSelected = selection?.kind === 'group' && selection.id === node.group.id
    const dropHere = dropTarget?.groupId === node.group.id && dragPayload?.kind === 'group'
    const dropBefore = dropHere && dropTarget.index === siblingIndex(groups, node.group.parent_id ?? null, node.group.id)
    const dropAfter = dropHere && dropTarget.index === siblingIndex(groups, node.group.parent_id ?? null, node.group.id) + 1
    return (
      <div key={node.group.id} className="min-w-0">
        <div
          role="treeitem"
          aria-selected={isSelected}
          aria-expanded={node.children.length ? isOpen : undefined}
          aria-level={node.depth + 1}
          tabIndex={0}
          draggable={dragPayload?.kind === 'group' && dragPayload.id === node.group.id ? false : true}
          onDragStart={(e) => onRowDragStart(e, { kind: 'group', id: node.group.id })}
          onDragEnd={onDragEnd}
          onDragOver={(e) => onRowDragOver(e, node)}
          onDrop={(e) => { e.preventDefault(); handleGroupDrop() }}
          onClick={() => setSelection({ kind: 'group', id: node.group.id })}
          onKeyDown={(e) => groupRowKeys(e, node.group.id)}
          style={{ paddingLeft: `${node.depth * 14}px` }}
          className={`rf-tree-row flex items-center gap-1 pr-2 text-sm ${isSelected ? 'bg-accent-soft text-accent' : 'text-ink hover:bg-subtle'} ${dropHere ? 'ring-1 ring-accent' : ''} ${dropBefore ? 'shadow-[inset_0_2px_0_var(--rf-accent)]' : ''} ${dropAfter ? 'shadow-[inset_0_-2px_0_var(--rf-accent)]' : ''}`}
        >
          {node.children.length > 0 ? (
            <button type="button" tabIndex={-1} aria-label={t('workspace.groups.toggle', { name: node.group.name })} onClick={(e) => { e.stopPropagation(); toggleExpand(node.group.id) }} className="rf-icon-btn">
              {isOpen ? <ChevronDown className="h-4 w-4" /> : <ChevronRight className="h-4 w-4" />}
            </button>
          ) : (
            <span aria-hidden className="w-2.5 shrink-0" />
          )}
          <GripVertical aria-hidden className="h-3.5 w-3.5 shrink-0 text-ink-muted" />
          <span className="min-w-0 flex-1 truncate font-medium">{node.group.name}</span>
          <span className="shrink-0 text-xs text-ink-muted">{node.resolvedSubjects.length}</span>
        </div>
        {node.children.length > 0 && isOpen && <div role="group">{node.children.map(renderNode)}</div>}
      </div>
    )
  }


  function toggleExpand(id: string) {
    setClosedGroups((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  function groupRowKeys(event: ReactKeyboardEvent, groupId: string) {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      const rows = event.currentTarget.closest('[role="tree"]')?.querySelectorAll<HTMLElement>('[role="treeitem"]')
      if (!rows) return
      const list = Array.from(rows)
      const at = list.indexOf(event.currentTarget as HTMLElement)
      const next = (event.key === 'ArrowDown' ? list[at + 1] : list[at - 1]) as HTMLElement | undefined
      next?.focus()
    }
  }

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="rf-page">
        <PageHeader title={t('workspace.groups.admin.title')} description={t('workspace.groups.admin.subtitle')} />
        {notice && (
          <div className="mt-4">
            <Notice tone={noticeTone}>{notice}</Notice>
          </div>
        )}
        <p className="mt-3 max-w-[65ch] text-sm text-ink-muted">{t('workspace.groups.admin.dragHint')}</p>

        <div className="mt-4 grid gap-0 lg:grid-cols-2 lg:border-l lg:border-border">
          <section aria-label={t('workspace.groups.admin.treeHeading')} className="min-w-0 border-t border-b border-border lg:border-t-0 lg:border-b-0 lg:border-r">
            <div role="tree" aria-label={t('workspace.groups.admin.treeHeading')} className="flex flex-col py-2">
              {groupsQuery.isLoading ? (
                <p className="px-3 py-4 text-sm text-ink-muted">{t('common.loading')}</p>
              ) : tree.length === 0 ? (
                <p className="px-3 py-4 text-sm text-ink-muted">{t('workspace.groups.admin.noGroups')}</p>
              ) : (
                tree.map(renderNode)
              )}
            </div>

            <div className="border-t border-border px-3 py-3">
              <h2 className="text-sm font-semibold text-ink">{t('workspace.groups.admin.ungrouped')}</h2>
              <p className="mt-1 text-sm text-ink-muted">{t('workspace.groups.admin.ungroupedHint')}</p>
              {ungrouped.length === 0 ? (
                <p className="mt-2 text-sm text-ink-muted">—</p>
              ) : (
                <ul className="mt-2 flex flex-col">
                  {ungrouped.map((subject) => {
                    const c = countsBySubject.get(subject) ?? { notes: 0, cards: 0, questions: 0 }
                    const isSel = selectedSubject === subject
                    return (
                      <li key={subject}>
                        <div
                          role="treeitem"
                          aria-selected={isSel}
                          tabIndex={0}
                          draggable
                          onDragStart={(e) => onRowDragStart(e, { kind: 'subject', subject })}
                          onDragEnd={onDragEnd}
                          onClick={() => setSelection({ kind: 'subject', subject })}
                          onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); setSelection({ kind: 'subject', subject }) } }}
                          className={`rf-tree-row flex items-center gap-2 px-2 text-sm ${isSel ? 'bg-accent-soft text-accent' : 'text-ink hover:bg-subtle'}`}
                        >
                          <GripVertical aria-hidden className="h-3.5 w-3.5 shrink-0 text-ink-muted" />
                          <span className="min-w-0 flex-1 truncate">{subject}</span>
                          <span className="text-xs text-ink-muted">{countsText(t, c.notes, c.cards, c.questions)}</span>
                        </div>
                      </li>
                    )
                  })}
                </ul>
              )}
            </div>

            <div className="border-t border-border px-3 py-3">
              <h2 className="flex items-center gap-2 text-sm font-semibold text-ink">
                <Plus className="h-4 w-4" /> {t('workspace.groups.admin.newTopGroup')}
              </h2>
              <div className="mt-2 flex flex-wrap gap-2">
                <input
                  value={newGroupName}
                  onChange={(e) => setNewGroupName(e.target.value)}
                  onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); handleCreate(null) } }}
                  placeholder={t('workspace.groups.admin.groupNamePlaceholder')}
                  aria-label={t('workspace.groups.admin.groupName')}
                  className="rf-field min-w-0 flex-1"
                />
                <button type="button" disabled={createGroup.isPending} onClick={() => handleCreate(null)} className="rf-btn rf-btn-primary">
                  {t('workspace.groups.admin.newGroup')}
                </button>
              </div>
            </div>
          </section>

          <section aria-label={t('workspace.groups.admin.detailsHeading')} className="min-w-0 border-t border-b border-border lg:border-t-0 lg:border-b-0 lg:border-l lg:-ml-px px-4 py-4">
            {!selectedGroup && !selectedSubject && (
              <p className="text-sm text-ink-muted">{t('workspace.groups.admin.selectHint')}</p>
            )}

            {selectedSubject && (
              <div className="space-y-3">
                <h2 className="text-xl font-semibold text-ink">{selectedSubject}</h2>
                <p className="text-sm text-ink-muted">
                  {countsText(t, countsBySubject.get(selectedSubject)?.notes ?? 0, countsBySubject.get(selectedSubject)?.cards ?? 0, countsBySubject.get(selectedSubject)?.questions ?? 0)}
                </p>
                <p className="text-sm text-ink-muted">{t('workspace.groups.admin.ungroupedHint')}</p>
                <UngroupedSubjectActions
                  subject={selectedSubject}
                  groups={groups}
                  flatNodes={flatNodes}
                  t={t}
                  onMove={(groupId) => {
                    void runMove(addSubjectToGroup(groups, groupId, selectedSubject), t('workspace.groups.admin.saved'))
                    setSelection({ kind: 'group', id: groupId })
                  }}
                />
              </div>
            )}

            {selectedGroup && (
              <div className="space-y-5">
                <div>
                  {editingNameId === selectedGroup.id ? (
                    <div className="flex flex-wrap items-center gap-2">
                      <input
                        autoFocus
                        value={draftName}
                        onChange={(e) => setDraftName(e.target.value)}
                        onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); handleNameSave() } if (e.key === 'Escape') { setEditingNameId(null); setDraftName(selectedGroup.name) } }}
                        aria-label={t('workspace.groups.admin.groupName')}
                        placeholder={t('workspace.groups.admin.groupNamePlaceholder')}
                        className="rf-field min-w-0 flex-1 text-lg font-semibold"
                      />
                      <button type="button" onClick={handleNameSave} className="rf-btn rf-btn-primary rf-btn-sm">{t('workspace.groups.admin.saveName')}</button>
                      <button type="button" onClick={() => { setEditingNameId(null); setDraftName(selectedGroup.name) }} className="rf-btn rf-btn-quiet rf-btn-sm">{t('workspace.groups.admin.cancelRename')}</button>
                    </div>
                  ) : (
                    <div className="flex flex-wrap items-center gap-2">
                      <h2 className="text-xl font-semibold text-ink">{selectedGroup.name}</h2>
                      <button type="button" onClick={() => setEditingNameId(selectedGroup.id)} className="rf-btn rf-btn-quiet rf-btn-sm">{t('workspace.groups.admin.renameGroup')}</button>
                    </div>
                  )}
                  <p className="mt-1 text-sm text-ink-muted">
                    {t('workspace.groups.admin.parentGroup')}: {selectedGroup.parent_id ? (groupById.get(selectedGroup.parent_id)?.name ?? '—') : t('workspace.groups.admin.topLevel')}
                  </p>
                </div>

                <div className="flex flex-wrap gap-2" aria-label={t('workspace.groups.admin.moveTo')}>
                  <button type="button" onClick={() => keyboardMoveGroup(selectedGroup.id, 'up')} className="rf-btn rf-btn-ghost rf-btn-sm">{t('workspace.groups.admin.moveUp')}</button>
                  <button type="button" onClick={() => keyboardMoveGroup(selectedGroup.id, 'down')} className="rf-btn rf-btn-ghost rf-btn-sm">{t('workspace.groups.admin.moveDown')}</button>
                  <button type="button" aria-haspopup="listbox" aria-expanded={pendingMove?.kind === 'group'} onClick={() => setPendingMove(pendingMove ? null : { kind: 'group', id: selectedGroup.id })} className="rf-btn rf-btn-ghost rf-btn-sm">{t('workspace.groups.admin.moveTo')}</button>
                </div>

                {pendingMove?.kind === 'group' && pendingMove.id === selectedGroup.id && (
                  <ul role="listbox" aria-label={t('workspace.groups.admin.moveTo')} className="flex flex-col border border-border">
                    <li>
                      <button type="button" role="option" aria-selected={false} onClick={() => keyboardMoveGroup(selectedGroup.id, 'top')} className="rf-btn rf-btn-ghost w-full justify-start">{t('workspace.groups.admin.moveToTop')}</button>
                    </li>
                    {flatNodes
                      .filter((n) => canMoveGroupUnder(groups, selectedGroup.id, n.group.id))
                      .map((n) => (
                        <li key={n.group.id}>
                          <button type="button" role="option" aria-selected={false} onClick={() => keyboardMoveGroup(selectedGroup.id, n.group.id)} className="rf-btn rf-btn-ghost w-full justify-start">
                            {'\u3000'.repeat(n.depth)}{n.group.name}
                          </button>
                        </li>
                      ))}
                  </ul>
                )}

                <div>
                  <h3 className="text-sm font-semibold text-ink">{t('workspace.groups.admin.subjectsInGroup')}</h3>
                  {selectedGroup.subjects.length === 0 ? (
                    <p className="mt-2 text-sm text-ink-muted">{t('workspace.groups.admin.noSubjectsInGroup')}</p>
                  ) : (
                    <ul className="mt-2 flex flex-col divide-y divide-border">
                      {[...selectedGroup.subjects].sort((a, b) => a.localeCompare(b)).map((subject) => {
                        const c = countsBySubject.get(subject) ?? { notes: 0, cards: 0, questions: 0 }
                        return (
                          <li key={subject} className="flex flex-wrap items-center gap-2 py-2">
                            <span className="min-w-0 flex-1 truncate text-sm text-ink">{subject}</span>
                            <span className="text-xs text-ink-muted">{countsText(t, c.notes, c.cards, c.questions)}</span>
                            <button type="button" onClick={() => { void runMove(removeSubjectFromGroup(groups, selectedGroup.id, subject), t('workspace.groups.admin.saved')); setSelection({ kind: 'group', id: selectedGroup.id }) }} className="rf-btn rf-btn-quiet rf-btn-sm">{t('workspace.groups.admin.removeSubject')}</button>
                          </li>
                        )
                      })}
                    </ul>
                  )}
                </div>

                <div>
                  <h3 className="text-sm font-semibold text-ink">{t('workspace.groups.admin.subgroups')}</h3>
                  {siblingGroups(groups, selectedGroup.id).length === 0 ? (
                    <p className="mt-2 text-sm text-ink-muted">{t('workspace.groups.admin.noSubgroups')}</p>
                  ) : (
                    <ul className="mt-2 flex flex-col">
                      {siblingGroups(groups, selectedGroup.id).map((child) => (
                        <li key={child.id}>
                          <button type="button" onClick={() => setSelection({ kind: 'group', id: child.id })} className="rf-btn rf-btn-ghost w-full justify-start text-left">
                            {child.name} <span className="text-ink-muted">({child.subjects.length})</span>
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                  <div className="mt-2 flex flex-wrap gap-2">
                    <input
                      value={childNames[selectedGroup.id] ?? ''}
                      onChange={(e) => setChildNames((prev) => ({ ...prev, [selectedGroup.id]: e.target.value }))}
                      onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); handleCreate(selectedGroup.id) } }}
                      placeholder={t('workspace.groups.admin.groupNamePlaceholder')}
                      aria-label={t('workspace.groups.admin.groupName')}
                      className="rf-field min-w-0 flex-1"
                    />
                    <button type="button" disabled={createGroup.isPending} onClick={() => handleCreate(selectedGroup.id)} className="rf-btn rf-btn-primary">
                      <FolderPlus className="h-4 w-4" /> {t('workspace.groups.admin.addSubgroup')}
                    </button>
                  </div>
                </div>

                <div className="border-t border-border pt-4">
                  <button type="button" disabled={deleteGroup.isPending} onClick={() => void handleDelete()} className="rf-btn rf-btn-ghost rf-btn-sm text-bad">
                    <Trash2 className="h-4 w-4" /> {t('workspace.groups.admin.deleteGroup')}
                  </button>
                </div>
              </div>
            )}
          </section>
        </div>
      </div>
    </div>
  )
}

function flattenNodes(nodes: SubjectFolderNode[]): SubjectFolderNode[] {
  const out: SubjectFolderNode[] = []
  const walk = (list: SubjectFolderNode[]) => {
    for (const n of list) {
      out.push(n)
      walk(n.children)
    }
  }
  walk(nodes)
  return out
}


function UngroupedSubjectActions({
  subject,
  groups,
  flatNodes,
  t,
  onMove,
}: {
  subject: string
  groups: SubjectGroup[]
  flatNodes: SubjectFolderNode[]
  t: (key: string, opts?: Record<string, unknown>) => string
  onMove: (groupId: string) => void
}) {
  void groups
  return (
    <div className="flex flex-wrap gap-2">
      {flatNodes.map((n) => (
        <button key={n.group.id} type="button" onClick={() => onMove(n.group.id)} className="rf-btn rf-btn-ghost rf-btn-sm">
          {n.group.name}
        </button>
      ))}
    </div>
  )
}
