/**
 * How a WAI-ARIA tree reacts to a key press.
 *
 * The reading tree on the home page and the subject-group tree in the right
 * sidebar both run through this module, so a reader who learned one tree can
 * drive the other. Only what a row *does* when it is activated differs, and
 * that arrives through `TreeKeyHandlers`.
 *
 * The rules follow the WAI-ARIA tree pattern:
 *
 * - Up/Down move between visible rows, Home/End jump to the ends.
 * - Right opens a row or steps into it, Left closes it or steps out.
 * - Enter runs the row's own action (and opens a plain folder when it has none).
 * - Space opens or closes a row, and acts on a leaf that opens nothing.
 */

/** One row a reader can currently see, in reading order. */
export interface TreeRow {
  id: string
  /** 1-based depth, as `aria-level` reports it. */
  level: number
  hasChildren: boolean
  isExpanded: boolean
  /** Whether the row opens something of its own, so Enter knows what to run. */
  hasAction: boolean
}

/** What one key press asks the tree to do; a `null` field means "nothing". */
export interface TreeKeyIntent {
  /** Row that takes focus. */
  focus: string | null
  /** Row whose open state flips. */
  toggle: string | null
  /** Row whose own action runs. */
  activate: string | null
}

function focusRow(id: string | null | undefined): TreeKeyIntent | null {
  return id ? { focus: id, toggle: null, activate: null } : null
}

function toggleRow(id: string): TreeKeyIntent {
  return { focus: null, toggle: id, activate: null }
}

function activateRow(id: string): TreeKeyIntent {
  return { focus: null, toggle: null, activate: id }
}

/**
 * The parent of `index`: the closest row above it that sits one level out.
 * Because collapsed subtrees are not in the list at all, that row is the one a
 * reader sees as the parent.
 */
function parentIndex(rows: readonly TreeRow[], index: number): number {
  for (let at = index - 1; at >= 0; at -= 1) {
    if (rows[at].level < rows[index].level) return at
  }
  return -1
}

/**
 * What `key` does to `rows` while `currentId` holds focus. `null` means the
 * key is not a tree key here (or there is nothing to do), so the caller should
 * leave the browser's default behaviour alone.
 */
export function resolveTreeKey(
  rows: readonly TreeRow[],
  currentId: string | null,
  key: string,
): TreeKeyIntent | null {
  if (rows.length === 0) return null

  const index = currentId === null ? -1 : rows.findIndex((row) => row.id === currentId)
  const current = index === -1 ? null : rows[index]

  switch (key) {
    case 'ArrowDown':
      return focusRow(rows[Math.min(Math.max(index + 1, 0), rows.length - 1)].id)
    case 'ArrowUp':
      return focusRow(rows[Math.max(index - 1, 0)].id)
    case 'Home':
      return focusRow(rows[0].id)
    case 'End':
      return focusRow(rows[rows.length - 1].id)
    case 'ArrowRight': {
      if (!current?.hasChildren) return null
      if (!current.isExpanded) return toggleRow(current.id)
      // An open row renders its first child directly after itself.
      const child = rows[index + 1]
      return child && child.level > current.level ? focusRow(child.id) : null
    }
    case 'ArrowLeft': {
      if (!current) return null
      if (current.hasChildren && current.isExpanded) return toggleRow(current.id)
      const parent = parentIndex(rows, index)
      return parent === -1 ? null : focusRow(rows[parent].id)
    }
    case 'Enter': {
      if (!current) return null
      if (current.hasAction) return activateRow(current.id)
      return current.hasChildren ? toggleRow(current.id) : null
    }
    case ' ': {
      if (!current) return null
      if (current.hasChildren) return toggleRow(current.id)
      return current.hasAction ? activateRow(current.id) : null
    }
    default:
      return null
  }
}

/** What a tree does with the rows a key press reaches. */
export interface TreeKeyHandlers {
  /** Flips a row's open state. */
  toggle: (id: string) => void
  /** Runs a row's own action. */
  activate: (id: string) => void
}

/** The treeitem that holds focus, when focus is inside this tree at all. */
export function focusedTreeRowId(root: HTMLElement): string | null {
  const active = document.activeElement
  if (!(active instanceof HTMLElement) || active === root || !root.contains(active)) return null
  return active.closest<HTMLElement>('[role="treeitem"]')?.dataset.treeId ?? null
}

/**
 * Reads the rows the tree under `root` renders right now. Closed folders keep
 * their children out of the DOM, so this list is exactly what a reader sees.
 */
function readRows(root: HTMLElement): { rows: TreeRow[]; elements: Map<string, HTMLElement> } {
  const rows: TreeRow[] = []
  const elements = new Map<string, HTMLElement>()
  for (const element of root.querySelectorAll<HTMLElement>('[role="treeitem"]')) {
    const id = element.dataset.treeId
    if (!id) continue
    const expanded = element.getAttribute('aria-expanded')
    elements.set(id, element)
    rows.push({
      id,
      level: Number(element.getAttribute('aria-level') ?? '1'),
      hasChildren: expanded !== null,
      isExpanded: expanded === 'true',
      hasAction: element.dataset.treeAction === 'true',
    })
  }
  return { rows, elements }
}

/**
 * Runs one key press against the tree under `root`. Returns `true` when the
 * tree used the key, so the caller knows to swallow the browser's default.
 */
export function applyTreeKey(
  root: HTMLElement,
  key: string,
  handlers: TreeKeyHandlers,
): boolean {
  const { rows, elements } = readRows(root)
  const intent = resolveTreeKey(rows, focusedTreeRowId(root), key)
  if (!intent) return false
  if (intent.toggle) handlers.toggle(intent.toggle)
  if (intent.activate) handlers.activate(intent.activate)
  if (intent.focus) elements.get(intent.focus)?.focus()
  return true
}
