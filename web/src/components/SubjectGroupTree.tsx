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
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  useCreateSubjectGroup,
  useDeleteSubjectGroup,
  useUpdateSubjectGroup,
} from '../api/hooks/useSubjectGroups'
import type { SubjectGroup } from '../api/types'
import {
  buildSubjectFolders,
  flattenSubjectFolders,
  type SubjectFolderNode,
} from '../workspace/subjectTree'
import { isDescendantOrSelf } from '../workspace/workspaceLogic'
import { Notice } from './Notice'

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

  const [collapsedIds, setCollapsedIds] = useState<Set<string>>(() => new Set())
  const [editor, setEditor] = useState<EditorState | null>(null)
  const [formError, setFormError] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [menuId, setMenuId] = useState<string | null>(null)

  // The home reading tree reads its folders from the same helper, so both
  // trees agree on order and on which subjects a group holds.
  const tree = useMemo(() => buildSubjectFolders(groups, availableSubjects), [groups, availableSubjects])
  const flatNodes = useMemo(() => flattenSubjectFolders(tree), [tree])

  function toggleCollapse(id: string) {
    setCollapsedIds((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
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
      setFormError(err instanceof Error ? err.message : t('common.errorGeneric'))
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
      setActionError(err instanceof Error ? err.message : t('common.errorGeneric'))
    }
  }

  function renderNode(node: SubjectFolderNode) {
    const isCollapsed = collapsedIds.has(node.group.id)
    const isSelected = selectedGroupId === node.group.id
    const hasChildren = node.children.length > 0
    const name = node.group.name

    return (
      <div key={node.group.id}>
        <div
          style={{ paddingLeft: `${node.depth * 14}px` }}
          className={`flex items-center rounded-lg transition-colors ${
            isSelected ? 'bg-accent-soft text-accent' : 'text-ink hover:bg-subtle'
          }`}
        >
          {hasChildren ? (
            <button
              type="button"
              onClick={() => toggleCollapse(node.group.id)}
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
            <span className="w-2.5 shrink-0" />
          )}

          <button
            type="button"
            aria-pressed={isSelected}
            onClick={() => onSelectGroup(node.group.id)}
            className={`flex min-w-0 flex-1 items-center gap-2 text-left text-sm ${
              compact ? 'min-h-8' : 'min-h-10'
            } ${isSelected ? 'font-semibold' : ''}`}
          >
            <span className="truncate">{name}</span>
          </button>

          {onReviewGroup && node.resolvedSubjects.length > 0 && (
            <button
              type="button"
              onClick={() => onReviewGroup(node.group, node.resolvedSubjects)}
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
              aria-expanded={menuId === node.group.id}
              aria-label={t('workspace.groups.actionsNamed', { name })}
              onClick={() => setMenuId((id) => (id === node.group.id ? null : node.group.id))}
              className="rf-icon-btn"
            >
              <MoreHorizontal className="h-4 w-4" />
            </button>
          )}
        </div>

        {menuId === node.group.id && (
          <div className="my-1 flex flex-wrap gap-1 pl-2.5">
            <button
              type="button"
              onClick={() => openCreate(node.group.id)}
              className="rf-btn rf-btn-ghost"
            >
              <FolderPlus className="h-4 w-4" />
              {t('workspace.groups.createChild')}
            </button>
            <button
              type="button"
              onClick={() => openEdit(node.group)}
              className="rf-btn rf-btn-ghost"
            >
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
        )}

        {!isCollapsed && hasChildren && <div>{node.children.map(renderNode)}</div>}
      </div>
    )
  }

  return (
    <div className="flex flex-col gap-1">
      <div className="mb-1 flex items-center justify-between gap-2 pl-2.5">
        <h2 className="text-sm font-semibold text-ink">{t('workspace.groups.title')}</h2>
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

      <button
        type="button"
        aria-pressed={selectedGroupId === null}
        onClick={() => onSelectGroup(null)}
        className={`flex min-h-10 items-center rounded-lg px-2.5 text-left text-sm transition-colors ${
          selectedGroupId === null
            ? 'bg-accent-soft font-semibold text-accent'
            : 'text-ink hover:bg-subtle'
        }`}
      >
        {t('workspace.groups.allGroups')}
      </button>

      {tree.length === 0 ? (
        <p className="px-2.5 py-2 text-sm text-ink-muted">{t('workspace.groups.empty')}</p>
      ) : (
        <div>{tree.map(renderNode)}</div>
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
              <div className="mt-1.5 flex flex-wrap gap-1.5">
                {availableSubjects.map((subject) => (
                  <button
                    key={subject}
                    type="button"
                    aria-pressed={editor.subjects.includes(subject)}
                    onClick={() => toggleEditorSubject(subject)}
                    className="rf-chip"
                  >
                    {subject}
                  </button>
                ))}
              </div>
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
