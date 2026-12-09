import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, it } from 'node:test'
import {
  beginClosingTab,
  cancelClosingTabs,
  finishClosingTab,
  mergeTabsWithClosing,
  type ClosingTabGhost,
} from './tabStripMotion.ts'
import type { WorkspaceTab } from './workspaceLogic.ts'

const appShellSource = readFileSync(
  join(import.meta.dirname, '..', 'components', 'AppShell.tsx'),
  'utf8',
)

function makeTab(id: string): WorkspaceTab {
  return { id, kind: 'home', path: '/' + id, title: id }
}

function ghost(tab: WorkspaceTab, index: number, width = 120): ClosingTabGhost<WorkspaceTab> {
  return { tab, index, width }
}

/** Simulates one close click: ghost seeded from the merged strip, tab removed. */
function closeTabAt(
  tabs: WorkspaceTab[],
  closing: ClosingTabGhost<WorkspaceTab>[],
  tabId: string,
): { tabs: WorkspaceTab[]; closing: ClosingTabGhost<WorkspaceTab>[] } {
  const merged = mergeTabsWithClosing(tabs, closing)
  const index = merged.findIndex((entry) => entry.tab.id === tabId)
  assert.ok(index >= 0, 'tab ' + tabId + ' should be rendered before closing')
  const tab = merged[index].tab
  return {
    tabs: tabs.filter((entry) => entry.id !== tabId),
    closing: beginClosingTab(closing, ghost(tab, index)),
  }
}

describe('mergeTabsWithClosing', () => {
  it('passes live tabs through when nothing is closing', () => {
    const tabs = [makeTab('a'), makeTab('b')]
    assert.deepEqual(mergeTabsWithClosing(tabs, []), [
      { tab: tabs[0], closing: false },
      { tab: tabs[1], closing: false },
    ])
  })

  it('reinserts a closing ghost at its original index', () => {
    const a = makeTab('a')
    const b = makeTab('b')
    const c = makeTab('c')
    const merged = mergeTabsWithClosing([a, c], [ghost(b, 1, 96)])
    assert.deepEqual(merged.map((entry) => [entry.tab.id, entry.closing]), [
      ['a', false],
      ['b', true],
      ['c', false],
    ])
    const ghostEntry = merged[1]
    if (!ghostEntry.closing) assert.fail('expected the middle entry to be a closing ghost')
    assert.equal(ghostEntry.width, 96)
  })

  it('clamps a ghost index past the end of the strip', () => {
    const a = makeTab('a')
    const b = makeTab('b')
    const merged = mergeTabsWithClosing([a], [ghost(b, 7)])
    assert.deepEqual(merged.map((entry) => entry.tab.id), ['a', 'b'])
  })

  it('keeps relative order when several tabs close at once', () => {
    let tabs: WorkspaceTab[] = [makeTab('a'), makeTab('b'), makeTab('c'), makeTab('d')]
    let closing: ClosingTabGhost<WorkspaceTab>[] = []
    let step = closeTabAt(tabs, closing, 'c')
    tabs = step.tabs
    closing = step.closing
    step = closeTabAt(tabs, closing, 'b')
    tabs = step.tabs
    closing = step.closing
    const merged = mergeTabsWithClosing(tabs, closing)
    assert.deepEqual(merged.map((entry) => entry.tab.id), ['a', 'b', 'c', 'd'])
    assert.deepEqual(merged.map((entry) => entry.closing), [false, true, true, false])
  })

  it('lets a live tab win over a stale ghost with the same id', () => {
    const a = makeTab('a')
    const b = makeTab('b')
    const merged = mergeTabsWithClosing([a, b], [ghost(b, 1)])
    assert.deepEqual(merged.map((entry) => [entry.tab.id, entry.closing]), [
      ['a', false],
      ['b', false],
    ])
  })
})

describe('closing ghost lifecycle', () => {
  it('begins closing once, in strip order, ignoring duplicates', () => {
    const b = makeTab('b')
    const c = makeTab('c')
    let closing: ClosingTabGhost<WorkspaceTab>[] = beginClosingTab([], ghost(c, 2))
    closing = beginClosingTab(closing, ghost(b, 1))
    const again = beginClosingTab(closing, ghost(b, 1, 999))
    assert.equal(again, closing)
    assert.deepEqual(closing.map((entry) => entry.tab.id), ['b', 'c'])
  })

  it('finishes only the targeted ghost and ignores unknown ids', () => {
    const closing: ClosingTabGhost<WorkspaceTab>[] = [ghost(makeTab('b'), 1), ghost(makeTab('c'), 2)]
    assert.equal(finishClosingTab(closing, 'missing'), closing)
    assert.deepEqual(finishClosingTab(closing, 'b').map((entry) => entry.tab.id), ['c'])
    assert.deepEqual(finishClosingTab(finishClosingTab(closing, 'b'), 'c'), [])
  })

  it('cancels closing when the tab is re-opened before finishing', () => {
    const b = makeTab('b')
    const closing: ClosingTabGhost<WorkspaceTab>[] = [ghost(b, 1), ghost(makeTab('c'), 2)]
    const cancelled = cancelClosingTabs(closing, [makeTab('a'), b])
    assert.deepEqual(cancelled.map((entry) => entry.tab.id), ['c'])
    assert.equal(cancelClosingTabs(cancelled, [makeTab('a')]), cancelled)
  })
})

describe('rapid open/close sequences', () => {
  it('stays consistent across 10 quick open-close-finish cycles', () => {
    const home = makeTab('home')
    let tabs: WorkspaceTab[] = [home]
    let closing: ClosingTabGhost<WorkspaceTab>[] = []
    for (let i = 0; i < 10; i += 1) {
      const tab = makeTab('t' + i)
      tabs = [...tabs, tab]
      const step = closeTabAt(tabs, closing, tab.id)
      tabs = step.tabs
      closing = step.closing
      assert.deepEqual(mergeTabsWithClosing(tabs, closing).map((entry) => entry.tab.id), ['home', tab.id])
      closing = finishClosingTab(closing, tab.id)
      assert.deepEqual(closing, [])
    }
    assert.deepEqual(tabs.map((tab) => tab.id), ['home'])
    assert.deepEqual(closing, [])
    assert.deepEqual(mergeTabsWithClosing(tabs, closing), [{ tab: home, closing: false }])
  })

  it('leaves no residual ghosts after closing 10 tabs before any finishes', () => {
    const home = makeTab('home')
    const opened = Array.from({ length: 10 }, (_, i) => makeTab('t' + i))
    let tabs: WorkspaceTab[] = [home, ...opened]
    let closing: ClosingTabGhost<WorkspaceTab>[] = []
    for (const tab of [...opened].reverse()) {
      const step = closeTabAt(tabs, closing, tab.id)
      tabs = step.tabs
      closing = step.closing
    }
    assert.equal(closing.length, 10)
    const merged = mergeTabsWithClosing(tabs, closing)
    assert.deepEqual(merged.map((entry) => entry.tab.id), ['home', ...opened.map((tab) => tab.id)])
    assert.ok(merged.slice(1).every((entry) => entry.closing))
    for (const tab of opened) {
      closing = finishClosingTab(closing, tab.id)
    }
    assert.deepEqual(closing, [])
    assert.deepEqual(mergeTabsWithClosing(tabs, closing).map((entry) => entry.tab.id), ['home'])
  })

  it('re-opening a tab mid-close cancels its ghost without duplicating it', () => {
    const home = makeTab('home')
    const b = makeTab('b')
    const c = makeTab('c')
    let tabs: WorkspaceTab[] = [home, b, c]
    let closing: ClosingTabGhost<WorkspaceTab>[] = []
    const step = closeTabAt(tabs, closing, 'b')
    tabs = step.tabs
    closing = step.closing
    assert.deepEqual(mergeTabsWithClosing(tabs, closing).map((entry) => [entry.tab.id, entry.closing]), [
      ['home', false],
      ['b', true],
      ['c', false],
    ])
    tabs = [home, b, c]
    closing = cancelClosingTabs(closing, tabs)
    assert.deepEqual(closing, [])
    assert.deepEqual(mergeTabsWithClosing(tabs, closing).map((entry) => [entry.tab.id, entry.closing]), [
      ['home', false],
      ['b', false],
      ['c', false],
    ])
  })
})

describe('AppShell wiring contract', () => {
  it('drives the strip from the pure closing-tab helpers', () => {
    assert.ok(appShellSource.includes('tabStripMotion'))
    assert.ok(appShellSource.includes('mergeTabsWithClosing(tabs, closingTabs)'))
    assert.ok(appShellSource.includes('beginClosingTab(prev, ghost)'))
    assert.ok(appShellSource.includes('cancelClosingTabs(closingTabs, tabs)'))
  })

  it('animates opening from width 0 and disables motion for reduced-motion users', () => {
    assert.ok(appShellSource.includes('starting:max-w-0'))
    assert.ok(appShellSource.includes('starting:opacity-0'))
    assert.ok(appShellSource.includes('motion-reduce:transition-none'))
    assert.ok(appShellSource.includes('prefers-reduced-motion: reduce'))
  })

  it('slides the active indicator and smooth-scrolls the active tab into view', () => {
    assert.ok(appShellSource.includes('translateX('))
    assert.ok(appShellSource.includes('slider.x'))
    assert.ok(appShellSource.includes('ResizeObserver'))
    assert.ok(appShellSource.includes("behavior: reducedMotion ? 'auto' : 'smooth'"))
  })

  it('keeps an exit fallback so ghosts never strand on screen', () => {
    assert.ok(appShellSource.includes('onTransitionEnd'))
    assert.ok(appShellSource.includes('setTimeout(() => finishClosing(tab.id), 220)'))
  })
})

