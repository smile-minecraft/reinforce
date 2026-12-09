/**
 * Presentation-only state for the tab strip's opening/closing motion.
 *
 * The workspace tab list (and its persisted format) is never touched here:
 * this module only tracks which already-removed tabs should stay on screen
 * as fading ghosts while their width transition finishes, and when those
 * ghosts may be dropped. Keeping the logic pure makes rapid open/close
 * sequences unit-testable without a browser.
 */
import type { WorkspaceTab } from './workspaceLogic.ts'

/**
 * A tab removed from the workspace list that is still animating out.
 * `index` is its slot in the merged strip at close time, `width` its
 * measured pixel width so the exit transition can shrink from there to 0.
 */
export interface ClosingTabGhost<Tab extends WorkspaceTab = WorkspaceTab> {
  tab: Tab
  index: number
  width: number
}

/** One row of the strip: a live tab, or a closing ghost still shrinking away. */
export type TabStripEntry<Tab extends WorkspaceTab = WorkspaceTab> =
  | { tab: Tab; closing: false }
  | { tab: Tab; closing: true; index: number; width: number }

/**
 * Start tracking a closing ghost, kept in strip order. Closing an already
 * tracked tab again is a no-op (the original ghost and its timer stand).
 */
export function beginClosingTab<Tab extends WorkspaceTab>(
  closing: readonly ClosingTabGhost<Tab>[],
  ghost: ClosingTabGhost<Tab>,
): ClosingTabGhost<Tab>[] {
  if (closing.some((entry) => entry.tab.id === ghost.tab.id)) {
    return closing as ClosingTabGhost<Tab>[]
  }
  return [...closing, ghost].sort((a, b) => a.index - b.index)
}

/**
 * Drop a ghost once its exit transition finished (or the fallback timer
 * fired). Unknown ids leave the list untouched.
 */
export function finishClosingTab<Tab extends WorkspaceTab>(
  closing: readonly ClosingTabGhost<Tab>[],
  tabId: string,
): ClosingTabGhost<Tab>[] {
  if (!closing.some((ghost) => ghost.tab.id === tabId)) {
    return closing as ClosingTabGhost<Tab>[]
  }
  return closing.filter((ghost) => ghost.tab.id !== tabId)
}

/**
 * Cancel ghosts whose tab is present again (re-opened mid-exit). Ghosts for
 * tabs that stay closed are kept until finishClosingTab drops them.
 */
export function cancelClosingTabs<Tab extends WorkspaceTab>(
  closing: readonly ClosingTabGhost<Tab>[],
  presentTabs: readonly Pick<Tab, 'id'>[],
): ClosingTabGhost<Tab>[] {
  if (closing.length === 0) return closing as ClosingTabGhost<Tab>[]
  const presentIds = new Set(presentTabs.map((tab) => tab.id))
  if (!closing.some((ghost) => presentIds.has(ghost.tab.id))) {
    return closing as ClosingTabGhost<Tab>[]
  }
  return closing.filter((ghost) => !presentIds.has(ghost.tab.id))
}

/**
 * Merge live tabs with closing ghosts into strip order: each ghost is
 * spliced back at the index it occupied when it closed (clamped to the end
 * of the strip), so neighbours slide into the freed space instead of
 * jumping. A ghost whose tab is live again is skipped: the real tab wins
 * and cancelClosingTabs drops the ghost for good.
 */
export function mergeTabsWithClosing<Tab extends WorkspaceTab>(
  tabs: readonly Tab[],
  closing: readonly ClosingTabGhost<Tab>[],
): TabStripEntry<Tab>[] {
  const merged: TabStripEntry<Tab>[] = tabs.map((tab) => ({ tab, closing: false }))
  const ordered = [...closing].sort((a, b) => a.index - b.index)
  for (const ghost of ordered) {
    if (merged.some((entry) => entry.tab.id === ghost.tab.id)) continue
    const at = Math.min(Math.max(ghost.index, 0), merged.length)
    merged.splice(at, 0, {
      tab: ghost.tab,
      closing: true,
      index: ghost.index,
      width: ghost.width,
    })
  }
  return merged
}
