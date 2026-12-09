import { ChevronDown, ChevronRight } from 'lucide-react'
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type KeyboardEvent,
  type ReactNode,
} from 'react'
import { useTranslation } from 'react-i18next'
import {
  browserStore,
  readExpandedIds,
  writeExpandedIds,
  type KeyValueStore,
} from '../workspace/subjectTree'
import { applyTreeKey } from '../workspace/treeKeyboard'

/** What the tree container asks one row when a key runs that row's action. */
interface TreeItemControl {
  activate: (() => void) | null
}

interface TreeContextValue {
  activeId: string | null
  isExpanded: (id: string) => boolean
  toggle: (id: string) => void
  setActiveId: (id: string) => void
  ensureActive: (id: string) => void
  register: (id: string, control: () => TreeItemControl) => void
  unregister: (id: string) => void
  /** Accessible name of a row's expand button, built once for the whole tree. */
  toggleLabel: (name: string) => string
}

const TreeContext = createContext<TreeContextValue | null>(null)

export interface SubjectTreeProps {
  /** Accessible name of the tree. */
  label: string
  children: ReactNode
  className?: string
  /** Where open folders are remembered; without a key they only live in memory. */
  storageKey?: string
  defaultExpandedIds?: readonly string[]
}

/**
 * A single-column WAI-ARIA tree. It owns what is open and where the reader is,
 * so rows only describe themselves:
 *
 * - Up/Down move between visible rows, Home/End jump to the ends.
 * - Right opens a row or steps into it, Left closes it or steps out.
 * - Enter opens the row's page, Space toggles it.
 *
 * Closed children are not rendered at all, which keeps a few hundred rows cheap
 * and keeps the DOM order equal to the order a reader sees.
 */
export function SubjectTree({
  label,
  children,
  className,
  storageKey,
  defaultExpandedIds,
}: SubjectTreeProps) {
  const { t } = useTranslation()
  const rootRef = useRef<HTMLDivElement | null>(null)
  const controls = useRef(new Map<string, () => TreeItemControl>())
  const [store] = useState<KeyValueStore | null>(() => browserStore())
  const [expandedIds, setExpandedIds] = useState<Set<string>>(() => {
    const stored = storageKey ? readExpandedIds(store, storageKey) : null
    // A saved empty list is a choice ("everything closed"), not a missing key.
    return stored ?? new Set(defaultExpandedIds ?? [])
  })
  const [activeId, setActiveId] = useState<string | null>(null)

  const isExpanded = useCallback((id: string) => expandedIds.has(id), [expandedIds])

  const toggle = useCallback((id: string) => {
    setExpandedIds((previous) => {
      const next = new Set(previous)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }, [])

  useEffect(() => {
    if (!storageKey) return
    writeExpandedIds(store, expandedIds, storageKey)
  }, [expandedIds, storageKey, store])

  // Rows register on mount, in reading order, so the first one becomes the
  // single tab stop without the container having to know the model.
  const ensureActive = useCallback((id: string) => {
    setActiveId((current) => current ?? id)
  }, [])

  const register = useCallback((id: string, control: () => TreeItemControl) => {
    controls.current.set(id, control)
  }, [])

  const unregister = useCallback((id: string) => {
    controls.current.delete(id)
  }, [])

  // Closing a folder can remove the row that held the tab stop.
  useEffect(() => {
    const root = rootRef.current
    if (!root) return
    if (root.querySelector('[role="treeitem"][tabindex="0"]')) return
    const first = root.querySelector<HTMLElement>('[role="treeitem"]')
    setActiveId(first?.dataset.treeId ?? null)
  }, [expandedIds])

  // The sidebar's subject-group tree reads the same keys through this module,
  // so both trees move and open alike.
  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const root = rootRef.current
    if (!root) return
    const used = applyTreeKey(root, event.key, {
      toggle,
      activate: (rowId) => controls.current.get(rowId)?.().activate?.(),
    })
    if (used) event.preventDefault()
  }

  const toggleLabel = useCallback(
    (name: string) => t('home.tree.toggleNamed', { name }),
    [t],
  )

  // One value for the whole tree: rows re-render when what is open or focused
  // changes, not on every container render.
  const value = useMemo(
    () => ({
      activeId,
      isExpanded,
      toggle,
      setActiveId,
      ensureActive,
      register,
      unregister,
      toggleLabel,
    }),
    [activeId, isExpanded, toggle, ensureActive, register, unregister, toggleLabel],
  )

  return (
    <TreeContext.Provider value={value}>
      <div
        ref={rootRef}
        role="tree"
        aria-label={label}
        className={className}
        onKeyDown={handleKeyDown}
      >
        {children}
      </div>
    </TreeContext.Provider>
  )
}

export interface TreeItemProps {
  id: string
  /** 1-based depth, mirrored into `aria-level`. */
  level: number
  label: string
  icon?: ComponentType<{ className?: string }>
  secondary?: string | null
  trailing?: ReactNode
  /** Opens the item's reading page. Folders without one toggle instead. */
  onActivate?: () => void
  /** Set when children arrive from a query that may still be loading. */
  hasChildren?: boolean
  muted?: boolean
  /** Controls beside the row (a menu, a practice button); never inside its button. */
  actions?: ReactNode
  children?: ReactNode
}

export function TreeItem({
  id,
  level,
  label,
  icon: Icon,
  secondary,
  trailing,
  onActivate,
  hasChildren,
  muted = false,
  actions,
  children,
}: TreeItemProps) {
  const tree = useContext(TreeContext)
  const expanded = tree?.isExpanded(id) ?? false
  const canExpand = hasChildren ?? Boolean(children)
  const rowRef = useRef<HTMLDivElement | null>(null)

  // Rolling a few hundred rows means the per-row cost matters: the control is
  // the only thing re-registered, and only when the row actually changed.
  const control = useMemo<TreeItemControl>(() => ({ activate: onActivate ?? null }), [onActivate])

  useEffect(() => {
    if (!tree) return
    tree.register(id, () => control)
    return () => tree.unregister(id)
  }, [tree, id, control])

  useEffect(() => {
    tree?.ensureActive(id)
  }, [tree, id])

  const indent = treeIndent(level)
  const active = tree?.activeId === id
  const rowActive = active && !onActivate && !canExpand

  function runPrimaryAction() {
    rowRef.current?.focus()
    if (onActivate) onActivate()
    else if (canExpand) tree?.toggle(id)
  }

  return (
    <div
      ref={rowRef}
      role="treeitem"
      data-tree-id={id}
      data-tree-action={onActivate ? 'true' : undefined}
      aria-level={level}
      aria-expanded={canExpand ? expanded : undefined}
      tabIndex={active ? 0 : -1}
      onFocus={(event) => {
        // Rows nest, and focus events bubble: only the innermost row that holds
        // focus becomes the tab stop, not every ancestor on the way out.
        event.stopPropagation()
        tree?.setActiveId(id)
      }}
      className="min-w-0"
    >
      <div className="flex min-w-0 items-center gap-1" style={{ paddingLeft: `${indent}px` }}>
        {canExpand ? (
          <button
            type="button"
            tabIndex={-1}
            onClick={() => tree?.toggle(id)}
            aria-label={tree?.toggleLabel(label) ?? label}
            className="rf-icon-btn h-11 w-11 shrink-0"
          >
            {expanded ? (
              <ChevronDown className="h-4 w-4" />
            ) : (
              <ChevronRight className="h-4 w-4" />
            )}
          </button>
        ) : (
          <span aria-hidden className="w-11 shrink-0" />
        )}

        <button
          type="button"
          tabIndex={-1}
          onClick={runPrimaryAction}
          className={`flex min-h-11 min-w-0 flex-1 items-center gap-2.5 px-2 py-1.5 text-left text-base transition-colors hover:bg-subtle ${
            rowActive ? 'bg-accent-soft font-semibold text-accent ' : ''
          }${
            muted ? 'text-ink-muted' : 'text-ink'
          }`}
        >
          {Icon && (
            <Icon className={`h-5 w-5 shrink-0 ${active ? 'text-accent' : 'text-ink-muted'}`} />
          )}
          <span className="min-w-0 flex-1 truncate">{label}</span>
          {secondary && (
            <span className="hidden shrink-0 text-sm text-ink-muted sm:inline">{secondary}</span>
          )}
          {trailing}
        </button>
        {actions}
      </div>

      {canExpand && expanded && <div role="group">{children}</div>}
    </div>
  )
}

/**
 * Row geometry: 16px text on 44px rows. Each level steps in by 18px, and a
 * notice inside a folder starts where that level's icons start (the 44px
 * expand column, the 4px gap and the row's 8px inner padding).
 */
const TREE_INDENT_STEP = 18
const TREE_MAX_INDENT_LEVEL = 7
const TREE_TEXT_INSET = 44 + 4 + 4

function treeIndent(level: number): number {
  return Math.min(level - 1, TREE_MAX_INDENT_LEVEL) * TREE_INDENT_STEP
}

/** A loading, empty, or failed message inside a folder, aligned with its rows. */
export function TreeNotice({
  level,
  tone = 'muted',
  children,
  action,
}: {
  level: number
  tone?: 'muted' | 'bad'
  children: ReactNode
  action?: ReactNode
}) {
  return (
    <div
      role="note"
      className="flex min-h-11 items-center gap-2 py-1.5 pr-2 text-sm"
      style={{ paddingLeft: `${treeIndent(level) + TREE_TEXT_INSET}px` }}
    >
      <span className={`min-w-0 break-words ${tone === 'bad' ? 'text-bad' : 'text-ink-muted'}`}>
        {children}
      </span>
      {action}
    </div>
  )
}
