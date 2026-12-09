import {
  ChevronDown,
  ChevronRight,
  FolderPlus,
  MoreHorizontal,
  Pencil,
  Play,
  Plus,
  Trash2,
} from 'lucide-react'
import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import {
  useCreateSubjectGroup,
  useDeleteSubjectGroup,
  useUpdateSubjectGroup,
} from '../api/hooks/useSubjectGroups'
import type { SubjectGroup } from '../api/types'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import {
  buildSubjectFolders,
  flattenSubjectFolders,
  visibleSubjectFolderIds,
  type SubjectFolderNode,
} from '../workspace/subjectTree'
import { applyTreeKey, focusedTreeRowId } from '../workspace/treeKeyboard'
import { isDescendantOrSelf } from '../workspace/workspaceLogic'
import { Notice } from './Notice'
import { PillRow, PillToggle } from './Pill'

/**
 * The "all subjects" filter is a row of the tree too, so the arrow keys can
 * reach it and Enter clears the filter like any other row's action.
 */
const ALL_GROUPS_ROW_ID = 'all-subject-groups'

interface SubjectGroupTreeProps {
  groups: SubjectGroup[]
  availableSubjects: string[]
  selectedGroupId: string | null
  onSelectGroup: (groupId: string | null) => void
  onReviewGroup?: (group: SubjectGroup, subjects: string[]) => void
  editable?: boolean
  compact?: boolean
}

interface EditorState {
  mode: 'create' | 'edit'
  groupId?: string
  parentId: string | null
  name: string
  subjects: string[]
}

/**
 * The subject groups as one WAI-ARIA tree. Keys go through the same module the
 * home reading tree uses, so both trees move and open alike:
 *
 * - Up/Down walk the visible rows, Home/End jump to the ends.
 * - Right opens a group or steps into it, Left closes it or steps out.
 * - Enter opens the group's subjects, Space folds the group's children.
 * - Shift+F10 (or the menu key) opens the focused row's actions, which is how
 *   a keyboard reaches "review this group" beside create, rename and delete.
 *
 * Only the row that holds the keyboard is in the tab sequence; a roving
 * tabindex keeps the tree one tab stop wide.
 */
/**
 * The tree sits in a sidebar padded by 12px (`p-3`). It bleeds through that
 * padding (`-mx-3`) so selected and hovered rows reach both edges, and each
 * row puts the 12px back inside so its text stays where it was.
 */
const TREE_ROW_INSET = 12

export function SubjectGroupTree({
  groups,
  availableSubjects,
  selectedGroupId,
  onSelectGroup,
  onReviewGroup,
  editable = true,
  compact = false,
}: SubjectGroupTreeProps) {
  const { t } = useTranslation()
  const createGroup = useCreateSubjectGroup()
  const updateGroup = useUpdateSubjectGroup()
  const deleteGroup = useDeleteSubjectGroup()
  const headingId = useId()

  const [collapsedIds, setCollapsedIds] = useState<Set<string>>(() => new Set())
  const [activeId, setActiveId] = useState<string | null>(null)
  const [editor, setEditor] = useState<EditorState | null>(null)
  const [formError, setFormError] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [menuId, setMenuId] = useState<string | null>(null)
  const [menuWantsFocus, setMenuWantsFocus] = useState(false)
  const treeRef = useRef<HTMLDivElement | null>(null)
  const menuRef = useRef<HTMLDivElement | null>(null)

  // The home reading tree reads its folders from the same helper, so both
  // trees agree on order and on which subjects a group holds.
  const tree = useMemo(() => buildSubjectFolders(groups, availableSubjects), [groups, availableSubjects])
  const flatNodes = useMemo(() => flattenSubjectFolders(tree), [tree])

  // Closed branches are not rendered, so the roving tab stop may only land on a
  // row that exists right now.
  const rowIds = useMemo(
    () => [ALL_GROUPS_ROW_ID, ...visibleSubjectFolderIds(tree, (id) => collapsedIds.has(id))],
    [tree, collapsedIds],
  )
  const tabStopId = activeId && rowIds.includes(activeId) ? activeId : rowIds[0]

  // A menu opened from the keyboard takes focus; one opened by a click does not.
  useEffect(() => {
    if (!menuId || !menuWantsFocus) return
    const first = menuRef.current?.querySelector<HTMLButtonElement>('button:not(:disabled)')
    first?.focus()
    setMenuWantsFocus(false)
  }, [menuId, menuWantsFocus])

  function rowElement(id: string): HTMLElement | null {
    const root = treeRef.current
    if (!root) return null
    for (const element of root.querySelectorAll<HTMLElement>('[role="treeitem"]')) {
      if (element.dataset.treeId === id) return element
    }
    return null
  }

  function toggleCollapse(id: string) {
    setCollapsedIds((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  /** Enter, Space on a leaf row, and a click all select the row's group. */
  function activateRow(id: string) {
    onSelectGroup(id === ALL_GROUPS_ROW_ID ? null : id)
  }

  function closeMenu(rowId: string | undefined) {
    setMenuId(null)
    setMenuWantsFocus(false)
    if (rowId) rowElement(rowId)?.focus()
  }

  function openCreate(parentId: string | null) {
    setFormError(null)
    setMenuId(null)
    setEditor({
      mode: 'create',
      parentId,
      name: '',
      subjects: [],
    })
  }

  function openEdit(group: SubjectGroup) {
    setFormError(null)
    setMenuId(null)
    setEditor({
      mode: 'edit',
      groupId: group.id,
      parentId: group.parent_id,
      name: group.name,
      subjects: [...group.subjects],
    })
  }

  function toggleEditorSubject(subject: string) {
    setEditor((prev) => {
      if (!prev) return prev
      const exists = prev.subjects.includes(subject)
      return {
        ...prev,
        subjects: exists
          ? prev.subjects.filter((s) => s !== subject)
          : [...prev.subjects, subject],
      }
    })
  }

  async function handleSaveEditor() {
    if (!editor) return
    const trimmed = editor.name.trim()
    if (!trimmed) {
      setFormError(t('workspace.groups.namePlaceholder'))
      return
    }
    setFormError(null)
    try {
      if (editor.mode === 'create') {
        const created = await createGroup.mutateAsync({
          parent_id: editor.parentId,
          name: trimmed,
          subjects: editor.subjects,
        })
        onSelectGroup(created.id)
        setActiveId(created.id)
      } else if (editor.groupId) {
        await updateGroup.mutateAsync({
          id: editor.groupId,
          body: {
            parent_id: editor.parentId,
            name: trimmed,
            subjects: editor.subjects,
          },
        })
      }
      setEditor(null)
    } catch (err) {
      setFormError(localizedErrorMessage(err, asApiErrorTranslator(t)))
    }
  }

  async function handleDelete(group: SubjectGroup) {
    if (!window.confirm(t('workspace.groups.deleteConfirm'))) return
    setActionError(null)
    try {
      await deleteGroup.mutateAsync(group.id)
      setMenuId(null)
      setEditor(null)
      if (selectedGroupId && isDescendantOrSelf(groups, selectedGroupId, group.id)) {
        onSelectGroup(null)
      }
    } catch (err) {
      setActionError(localizedErrorMessage(err, asApiErrorTranslator(t)))
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const root = treeRef.current
    if (!root) return
    const target = event.target instanceof HTMLElement ? event.target : null

    // While focus sits inside an open row menu the tree keeps its hands off the
    // keys; Escape is the way back to the row that opened it.
    if (target?.closest('[data-tree-menu]')) {
      if (event.key !== 'Escape') return
      event.preventDefault()
      closeMenu(target.closest<HTMLElement>('[role="treeitem"]')?.dataset.treeId)
      return
    }

    if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
      const rowId = focusedTreeRowId(root)
      if (!rowId || rowId === ALL_GROUPS_ROW_ID || !editable) return
      event.preventDefault()
      setMenuId(rowId)
      setMenuWantsFocus(true)
      return
    }

    const used = applyTreeKey(root, event.key, {
      toggle: toggleCollapse,
      activate: activateRow,
    })
    if (used) event.preventDefault()
  }

  function renderMenu(node: SubjectFolderNode) {
    return (
      <div ref={menuRef} data-tree-menu className="my-1 flex flex-wrap gap-1 pl-2.5">
        {onReviewGroup && node.resolvedSubjects.length > 0 && (
          <button
            type="button"
            onClick={() => onReviewGroup(node.group, node.resolvedSubjects)}
            className="rf-btn rf-btn-ghost"
          >
            <Play className="h-4 w-4" />
            {t('workspace.groups.reviewThisGroup')}
          </button>
        )}
        <button type="button" onClick={() => openCreate(node.group.id)} className="rf-btn rf-btn-ghost">
          <FolderPlus className="h-4 w-4" />
          {t('workspace.groups.createChild')}
        </button>
        <button type="button" onClick={() => openEdit(node.group)} className="rf-btn rf-btn-ghost">
          <Pencil className="h-4 w-4" />
          {t('workspace.groups.edit')}
        </button>
        <button
          type="button"
          disabled={deleteGroup.isPending}
          onClick={() => void handleDelete(node.group)}
          className="rf-btn rf-btn-ghost text-bad"
        >
          <Trash2 className="h-4 w-4" />
          {t('workspace.groups.delete')}
        </button>
      </div>
    )
  }

  function renderNode(node: SubjectFolderNode) {
    const id = node.group.id
    const isCollapsed = collapsedIds.has(id)
    const isSelected = selectedGroupId === id
    const hasChildren = node.children.length > 0
    const name = node.group.name
    const menuOpen = menuId === id

    return (
      <div
        key={id}
        role="treeitem"
        data-tree-id={id}
        data-tree-action="true"
        aria-level={node.depth + 1}
        aria-expanded={hasChildren ? !isCollapsed : undefined}
        aria-selected={isSelected}
        aria-keyshortcuts={editable ? 'Shift+F10' : undefined}
        tabIndex={tabStopId === id ? 0 : -1}
        onFocus={(event) => {
          // Groups nest, and focus events bubble: only the innermost row that
          // holds focus becomes the tab stop, not every ancestor on the way out.
          event.stopPropagation()
          setActiveId(id)
        }}
        className="min-w-0"
      >
        <div
          style={{ paddingLeft: `${TREE_ROW_INSET + node.depth * 14}px` }}
          className={`rf-tree-row flex items-center pr-3 transition-colors ${
            isSelected ? 'bg-accent-soft text-accent' : 'text-ink hover:bg-subtle'
          }`}
        >
          {hasChildren ? (
            <button
              type="button"
              tabIndex={-1}
              onClick={() => toggleCollapse(id)}
              aria-expanded={!isCollapsed}
              aria-label={t('workspace.groups.toggle', { name })}
              className="rf-icon-btn"
            >
              {isCollapsed ? (
                <ChevronRight className="h-4 w-4" />
              ) : (
                <ChevronDown className="h-4 w-4" />
              )}
            </button>
          ) : (
            <span aria-hidden className="w-2.5 shrink-0" />
          )}

          <button
            type="button"
            tabIndex={-1}
            onClick={() => {
              rowElement(id)?.focus()
              activateRow(id)
            }}
            className={`flex min-w-0 flex-1 items-center gap-2 self-stretch text-left text-sm ${
              compact ? 'min-h-8' : 'min-h-10'
            } ${isSelected ? 'font-semibold' : ''}`}
          >
            <span className="truncate">{name}</span>
          </button>

          {onReviewGroup && node.resolvedSubjects.length > 0 && (
            <button
              type="button"
              tabIndex={-1}
              onClick={() => {
                rowElement(id)?.focus()
                onReviewGroup(node.group, node.resolvedSubjects)
              }}
              aria-label={t('workspace.groups.reviewNamed', { name })}
              title={t('workspace.groups.reviewThisGroup')}
              className="rf-icon-btn"
            >
              <Play className="h-3.5 w-3.5 fill-current" />
            </button>
          )}

          {editable && (
            <button
              type="button"
              tabIndex={-1}
              aria-expanded={menuOpen}
              aria-label={t('workspace.groups.actionsNamed', { name })}
              onClick={() => {
                rowElement(id)?.focus()
                setMenuId(menuOpen ? null : id)
                setMenuWantsFocus(false)
              }}
              className="rf-icon-btn"
            >
              <MoreHorizontal className="h-4 w-4" />
            </button>
          )}
        </div>

        {menuOpen && renderMenu(node)}

        {hasChildren && !isCollapsed && <div role="group">{node.children.map(renderNode)}</div>}
      </div>
    )
  }

  return (
    <div className="flex flex-col">
      <div className="mb-1 flex items-center justify-between gap-2 px-2.5">
        <h2 id={headingId} className="text-sm font-semibold text-ink">
          {t('workspace.groups.title')}
        </h2>
        {editable && (
          <button
            type="button"
            onClick={() => openCreate(null)}
            aria-label={t('workspace.groups.createRoot')}
            title={t('workspace.groups.createRoot')}
            className="rf-icon-btn"
          >
            <Plus className="h-4 w-4" />
          </button>
        )}
      </div>

      {actionError && <Notice tone="bad">{actionError}</Notice>}

      <div
        ref={treeRef}
        role="tree"
        aria-labelledby={headingId}
        onKeyDown={handleKeyDown}
        className="-mx-3 flex flex-col"
      >
        <div
          role="treeitem"
          data-tree-id={ALL_GROUPS_ROW_ID}
          data-tree-action="true"
          aria-level={1}
          aria-selected={selectedGroupId === null}
          tabIndex={tabStopId === ALL_GROUPS_ROW_ID ? 0 : -1}
          onFocus={() => setActiveId(ALL_GROUPS_ROW_ID)}
          className={`rf-tree-row flex items-center px-3 transition-colors ${
            selectedGroupId === null
              ? 'bg-accent-soft font-semibold text-accent'
              : 'text-ink hover:bg-subtle'
          }`}
        >
          <span aria-hidden className="rf-icon-btn" />
          <button
            type="button"
            tabIndex={-1}
            onClick={() => {
              rowElement(ALL_GROUPS_ROW_ID)?.focus()
              activateRow(ALL_GROUPS_ROW_ID)
            }}
            className="flex min-w-0 flex-1 items-center self-stretch pr-2.5 text-left text-sm"
          >
            {t('workspace.groups.allGroups')}
          </button>
        </div>

        {tree.map(renderNode)}
      </div>

      {tree.length === 0 && (
        <p className="px-2.5 py-2 text-sm text-ink-muted">{t('workspace.groups.empty')}</p>
      )}

      {editor && (
        <form
          onSubmit={(event) => {
            event.preventDefault()
            void handleSaveEditor()
          }}
          className="mt-3 space-y-4 border-t border-border px-2.5 pt-4"
        >
          <h3 className="text-sm font-semibold text-ink">
            {editor.mode === 'create'
              ? editor.parentId
                ? t('workspace.groups.createChild')
                : t('workspace.groups.createRoot')
              : t('workspace.groups.edit')}
          </h3>

          <label className="flex flex-col gap-1.5">
            <span className="text-sm text-ink">{t('workspace.groups.nameLabel')}</span>
            <input
              autoFocus
              type="text"
              value={editor.name}
              aria-invalid={Boolean(formError) && !editor.name.trim()}
              onChange={(e) => setEditor({ ...editor, name: e.target.value })}
              placeholder={t('workspace.groups.namePlaceholder')}
              className="rf-field"
            />
          </label>

          <label className="flex flex-col gap-1.5">
            <span className="text-sm text-ink">{t('workspace.groups.parentLabel')}</span>
            <select
              value={editor.parentId ?? ''}
              onChange={(e) => setEditor({ ...editor, parentId: e.target.value || null })}
              className="rf-field"
            >
              <option value="">{t('workspace.groups.parentNone')}</option>
              {flatNodes
                .filter((n) =>
                  editor.groupId ? !isDescendantOrSelf(groups, n.group.id, editor.groupId) : true,
                )
                .map((n) => (
                  <option key={n.group.id} value={n.group.id}>
                    {'\u3000'.repeat(n.depth)}
                    {n.group.name}
                  </option>
                ))}
            </select>
          </label>

          <fieldset>
            <legend className="text-sm text-ink">{t('workspace.groups.subjectsLabel')}</legend>
            {availableSubjects.length === 0 ? (
              <p className="mt-1.5 text-sm text-ink-muted">
                {t('workspace.groups.noSubjectsAvailable')}
              </p>
            ) : (
              <PillRow className="mt-1.5">
                {availableSubjects.map((subject) => (
                  <PillToggle
                    key={subject}
                    pressed={editor.subjects.includes(subject)}
                    onClick={() => toggleEditorSubject(subject)}
                  >
                    {subject}
                  </PillToggle>
                ))}
              </PillRow>
            )}
          </fieldset>

          {formError && (
            <p role="alert" className="text-sm text-bad">
              {formError}
            </p>
          )}

          <div className="flex flex-wrap gap-2">
            <button
              type="submit"
              disabled={createGroup.isPending || updateGroup.isPending}
              className="rf-btn rf-btn-primary"
            >
              {t('workspace.groups.save')}
            </button>
            <button type="button" onClick={() => setEditor(null)} className="rf-btn rf-btn-quiet">
              {t('common.cancel')}
            </button>
          </div>
        </form>
      )}
    </div>
  )
}
