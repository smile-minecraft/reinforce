import { ChevronDown, ChevronRight, Play, Settings2 } from 'lucide-react'
import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import type { SubjectGroup } from '../api/types'
import {
  buildSubjectFolders,
  visibleSubjectFolderIds,
  type SubjectFolderNode,
} from '../workspace/subjectTree'
import { NavLink } from 'react-router-dom'
import { applyTreeKey } from '../workspace/treeKeyboard'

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
  /** Shows the link into the subjects admin page (manage_topics). The tree itself never edits. */
  showManageLink?: boolean
  compact?: boolean
}

/**
 * The subject groups as one WAI-ARIA tree. Keys go through the same module the
 * home reading tree uses, so both trees move and open alike:
 *
 * - Up/Down walk the visible rows, Home/End jump to the ends.
 * - Right opens a group or steps into it, Left closes it or steps out.
 * - Enter opens the group's subjects, Space folds the group's children.
 *
 * The tree is read-only: creating, renaming, moving and deleting groups live
 * on the subjects admin page (`/manage/subjects`). People who can manage
 * topics see a link there in the heading row. The only action a row offers
 * besides selecting a group is starting a review of that group.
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
  showManageLink = false,
  compact = false,
}: SubjectGroupTreeProps) {
  const { t } = useTranslation()
  const headingId = useId()

  const [collapsedIds, setCollapsedIds] = useState<Set<string>>(() => new Set())
  const [activeId, setActiveId] = useState<string | null>(null)
  const treeRef = useRef<HTMLDivElement | null>(null)

  // The home reading tree reads its folders from the same helper, so both
  // trees agree on order and on which subjects a group holds.
  const tree = useMemo(() => buildSubjectFolders(groups, availableSubjects), [groups, availableSubjects])

  // Closed branches are not rendered, so the roving tab stop may only land on a
  // row that exists right now.
  const rowIds = useMemo(
    () => [ALL_GROUPS_ROW_ID, ...visibleSubjectFolderIds(tree, (id) => collapsedIds.has(id))],
    [tree, collapsedIds],
  )
  const tabStopId = activeId && rowIds.includes(activeId) ? activeId : rowIds[0]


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

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const root = treeRef.current
    if (!root) return

    const used = applyTreeKey(root, event.key, {
      toggle: toggleCollapse,
      activate: activateRow,
    })
    if (used) event.preventDefault()
  }

  function renderMenu(node: SubjectFolderNode) {
    if (!onReviewGroup || node.resolvedSubjects.length === 0) return null
    return (
      <div data-tree-menu className="my-1 flex flex-wrap gap-1 pl-2.5">
        <button
          type="button"
          onClick={() => onReviewGroup(node.group, node.resolvedSubjects)}
          className="rf-btn rf-btn-ghost"
        >
          <Play className="h-4 w-4" />
          {t('workspace.groups.reviewThisGroup')}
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
    const showReviewMenu = onReviewGroup !== undefined && node.resolvedSubjects.length > 0

    return (
      <div
        key={id}
        role="treeitem"
        data-tree-id={id}
        data-tree-action="true"
        aria-level={node.depth + 1}
        aria-expanded={hasChildren ? !isCollapsed : undefined}
        aria-selected={isSelected}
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

        </div>

        {/* The review entry stays under the row, inside the treeitem, so it does not add a tab stop. */}
        {showReviewMenu && renderMenu(node)}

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
        {showManageLink && (
          <NavLink
            to="/manage/subjects"
            className="rf-btn rf-btn-ghost rf-btn-sm shrink-0"
          >
            <Settings2 className="h-3.5 w-3.5" />
            {t('workspace.groups.manageLink')}
          </NavLink>
        )}
      </div>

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

          </div>
  )
}
