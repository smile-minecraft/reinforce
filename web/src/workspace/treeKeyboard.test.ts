import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { JSDOM } from 'jsdom'
import {
  applyTreeKey,
  resolveTreeKey,
  type TreeKeyHandlers,
  type TreeRow,
} from './treeKeyboard.ts'

/** Only the rows a reader can see: the children of a closed folder are absent. */
const ROWS: TreeRow[] = [
  { id: 'basic', level: 1, hasChildren: true, isExpanded: true, hasAction: false },
  { id: 'anatomy', level: 2, hasChildren: true, isExpanded: false, hasAction: false },
  { id: 'physiology', level: 2, hasChildren: false, isExpanded: false, hasAction: false },
  { id: 'exams', level: 1, hasChildren: true, isExpanded: false, hasAction: false },
]

const FOCUS = (id: string) => ({ focus: id, toggle: null, activate: null })
const TOGGLE = (id: string) => ({ focus: null, toggle: id, activate: null })
const ACTIVATE = (id: string) => ({ focus: null, toggle: null, activate: id })

function key(rows: readonly TreeRow[], currentId: string | null, pressed: string) {
  return resolveTreeKey(rows, currentId, pressed)
}

describe('resolveTreeKey: moving between rows', () => {
  it('steps down and up through the visible rows', () => {
    assert.deepEqual(key(ROWS, 'basic', 'ArrowDown'), FOCUS('anatomy'))
    assert.deepEqual(key(ROWS, 'anatomy', 'ArrowDown'), FOCUS('physiology'))
    assert.deepEqual(key(ROWS, 'physiology', 'ArrowDown'), FOCUS('exams'))
    assert.deepEqual(key(ROWS, 'exams', 'ArrowUp'), FOCUS('physiology'))
    assert.deepEqual(key(ROWS, 'anatomy', 'ArrowUp'), FOCUS('basic'))
  })

  it('stays put at either end of the list', () => {
    assert.deepEqual(key(ROWS, 'exams', 'ArrowDown'), FOCUS('exams'))
    assert.deepEqual(key(ROWS, 'basic', 'ArrowUp'), FOCUS('basic'))
  })

  it('jumps to the first and last row', () => {
    assert.deepEqual(key(ROWS, 'physiology', 'Home'), FOCUS('basic'))
    assert.deepEqual(key(ROWS, 'physiology', 'End'), FOCUS('exams'))
  })

  it('starts from the first row when no row holds focus yet', () => {
    assert.deepEqual(key(ROWS, null, 'ArrowDown'), FOCUS('basic'))
    assert.deepEqual(key(ROWS, null, 'ArrowUp'), FOCUS('basic'))
    assert.deepEqual(key(ROWS, null, 'End'), FOCUS('exams'))
  })

  it('ignores a focus id that is no longer on screen', () => {
    assert.deepEqual(key(ROWS, 'deleted-group', 'ArrowDown'), FOCUS('basic'))
  })

  it('does nothing for an empty tree', () => {
    for (const pressed of ['ArrowDown', 'ArrowUp', 'Home', 'End', 'Enter', ' ']) {
      assert.equal(key([], null, pressed), null, pressed)
    }
  })
})

describe('resolveTreeKey: opening and closing rows', () => {
  it('opens a closed row instead of stepping into it', () => {
    assert.deepEqual(key(ROWS, 'anatomy', 'ArrowRight'), TOGGLE('anatomy'))
    assert.deepEqual(key(ROWS, 'exams', 'ArrowRight'), TOGGLE('exams'))
  })

  it('steps into a row that is already open', () => {
    assert.deepEqual(key(ROWS, 'basic', 'ArrowRight'), FOCUS('anatomy'))
  })

  it('leaves a leaf row alone on Right', () => {
    assert.equal(key(ROWS, 'physiology', 'ArrowRight'), null)
  })

  it('closes an open row instead of stepping out of it', () => {
    assert.deepEqual(key(ROWS, 'basic', 'ArrowLeft'), TOGGLE('basic'))
  })

  it('steps out to the parent row, across closed branches', () => {
    assert.deepEqual(key(ROWS, 'anatomy', 'ArrowLeft'), FOCUS('basic'))
    assert.deepEqual(key(ROWS, 'physiology', 'ArrowLeft'), FOCUS('basic'))
  })

  it('leaves a top-level leaf row alone on Left', () => {
    const topLevelLeaf: TreeRow[] = [
      { id: 'all', level: 1, hasChildren: false, isExpanded: false, hasAction: true },
    ]
    assert.equal(key(topLevelLeaf, 'all', 'ArrowLeft'), null)
  })
})

describe('resolveTreeKey: acting on the focused row', () => {
  it('runs a row\'s own action on Enter', () => {
    const withAction: TreeRow[] = [
      { id: 'note', level: 1, hasChildren: false, isExpanded: false, hasAction: true },
    ]
    assert.deepEqual(key(withAction, 'note', 'Enter'), ACTIVATE('note'))
  })

  it('opens a folder on Enter when the folder opens no page itself', () => {
    assert.deepEqual(key(ROWS, 'anatomy', 'Enter'), TOGGLE('anatomy'))
    assert.deepEqual(key(ROWS, 'basic', 'Enter'), TOGGLE('basic'))
  })

  it('acts on a leaf row on Space and opens folders on Space', () => {
    const withAction: TreeRow[] = [
      { id: 'note', level: 1, hasChildren: false, isExpanded: false, hasAction: true },
    ]
    assert.deepEqual(key(withAction, 'note', ' '), ACTIVATE('note'))
    assert.deepEqual(key(ROWS, 'anatomy', ' '), TOGGLE('anatomy'))
    assert.deepEqual(key(ROWS, 'basic', ' '), TOGGLE('basic'))
  })

  it('leaves a leaf that opens nothing alone', () => {
    assert.equal(key(ROWS, 'physiology', 'Enter'), null)
    assert.equal(key(ROWS, 'physiology', ' '), null)
  })

  it('ignores keys a tree does not own', () => {
    for (const pressed of ['a', 'Tab', 'Escape', 'Shift+F10', 'PageDown']) {
      assert.equal(key(ROWS, 'basic', pressed), null, pressed)
    }
  })
})

/** A tree as the components render it: one flat row list, children nested. */
const TREE_HTML = `
  <div role="tree" id="tree">
    <div role="treeitem" data-tree-id="basic" aria-level="1" aria-expanded="true" tabindex="0">
      <div role="treeitem" data-tree-id="anatomy" aria-level="2" aria-expanded="false" tabindex="-1">
        <div role="treeitem" data-tree-id="bones" aria-level="3" tabindex="-1"></div>
      </div>
      <div role="treeitem" data-tree-id="physiology" aria-level="2" data-tree-action="true" tabindex="-1"></div>
    </div>
    <div role="treeitem" data-tree-id="exams" aria-level="1" data-tree-action="true" tabindex="-1"></div>
  </div>
`

interface Mounted {
  root: HTMLElement
  element: (id: string) => HTMLElement
}

function mount(): Mounted {
  const dom = new JSDOM(`<body>${TREE_HTML}</body>`)
  Object.defineProperty(globalThis, 'document', {
    value: dom.window.document,
    configurable: true,
    writable: true,
  })
  Object.defineProperty(globalThis, 'HTMLElement', {
    value: dom.window.HTMLElement,
    configurable: true,
    writable: true,
  })
  const root = dom.window.document.getElementById('tree') as HTMLElement
  return {
    root,
    element: (id) => root.querySelector(`[data-tree-id="${id}"]`) as HTMLElement,
  }
}

function recorder(): TreeKeyHandlers & { toggled: string[]; activated: string[] } {
  const toggled: string[] = []
  const activated: string[] = []
  return {
    toggled,
    activated,
    toggle: (id) => toggled.push(id),
    activate: (id) => activated.push(id),
  }
}

describe('applyTreeKey: driving the rendered tree', () => {
  it('moves focus between the rows it can see', () => {
    const { root, element } = mount()
    const handlers = recorder()
    element('basic').focus()

    assert.equal(applyTreeKey(root, 'ArrowDown', handlers), true)
    assert.equal(globalThis.document.activeElement, element('anatomy'))

    assert.equal(applyTreeKey(root, 'End', handlers), true)
    assert.equal(globalThis.document.activeElement, element('exams'))

    assert.equal(applyTreeKey(root, 'Home', handlers), true)
    assert.equal(globalThis.document.activeElement, element('basic'))
    assert.deepEqual(handlers.toggled, [])
    assert.deepEqual(handlers.activated, [])
  })

  it('finds the row a nested control sits in', () => {
    const { root, element } = mount()
    const handlers = recorder()
    element('bones').focus()

    assert.equal(applyTreeKey(root, 'ArrowLeft', handlers), true)
    assert.equal(globalThis.document.activeElement, element('anatomy'))
  })

  it('flips a closed row open and a leaf row\'s action', () => {
    const { root, element } = mount()
    const handlers = recorder()
    element('anatomy').focus()

    assert.equal(applyTreeKey(root, 'ArrowRight', handlers), true)
    assert.deepEqual(handlers.toggled, ['anatomy'])
    assert.equal(globalThis.document.activeElement, element('anatomy'))

    element('physiology').focus()
    assert.equal(applyTreeKey(root, 'Enter', handlers), true)
    assert.deepEqual(handlers.activated, ['physiology'])
  })

  it('reports keys it did not use, so the browser keeps them', () => {
    const { root, element } = mount()
    const handlers = recorder()
    element('physiology').focus()

    assert.equal(applyTreeKey(root, 'ArrowRight', handlers), false)
    assert.equal(applyTreeKey(root, 'x', handlers), false)
    assert.equal(applyTreeKey(root, 'Shift+F10', handlers), false)
    assert.equal(globalThis.document.activeElement, element('physiology'))
  })

  it('starts at the first row when no row holds focus yet', () => {
    const { root, element } = mount()
    const handlers = recorder()

    assert.equal(applyTreeKey(root, 'Shift+F10', handlers), false)
    assert.equal(applyTreeKey(root, 'ArrowDown', handlers), true)
    assert.equal(globalThis.document.activeElement, element('basic'))
  })
})
