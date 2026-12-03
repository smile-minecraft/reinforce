/**
 * State layer for in-place Markdown block editing.
 *
 * It deliberately holds EditableMarkdownBlock leaves and delegates all
 * serialization to markdownBlocks.ts, so the editor cannot drift from the
 * canonical Markdown model used by the rest of the app.
 */
import { applyBlockAction, type BlockAction, type BlockKind } from './markdownEditorState.ts'
import {
  parseEditableBlocks,
  serializeEditableBlocks,
  type EditableMarkdownBlock,
} from './markdownBlocks.ts'

export interface InlineEditorState {
  blocks: EditableMarkdownBlock[]
  activeIndex: number | null
  activeItemIndex: number | null
}

export function stateFromMarkdown(markdown: string): InlineEditorState {
  return { blocks: parseEditableBlocks(markdown), activeIndex: null, activeItemIndex: null }
}

export function markdownFromState(state: InlineEditorState): string {
  return serializeEditableBlocks(state.blocks)
}

export function selectBlock(state: InlineEditorState, index: number): InlineEditorState {
  if (index < 0 || index >= state.blocks.length) return state
  return { ...state, activeIndex: index, activeItemIndex: null }
}

/**
 * In-place editing always needs a concrete active leaf: without one every text
 * edit would be a no-op, so opening a block starts on its first leaf.
 */
export function activated(state: InlineEditorState): InlineEditorState {
  if (state.activeIndex !== null) return state
  return selectBlock(state, 0)
}

export function deactivateBlock(state: InlineEditorState): InlineEditorState {
  return { ...state, activeIndex: null, activeItemIndex: null }
}

export function replaceBlock(
  state: InlineEditorState,
  index: number,
  block: EditableMarkdownBlock,
): InlineEditorState {
  if (index < 0 || index >= state.blocks.length) return state
  return {
    ...state,
    blocks: state.blocks.map((item, i) => (i === index ? block : item)),
  }
}

export function editBlockText(
  state: InlineEditorState,
  text: string,
  itemIndex?: number,
): InlineEditorState {
  const { activeIndex } = state
  if (activeIndex === null) return state
  const block = state.blocks[activeIndex]
  if (!block) return state

  let next: EditableMarkdownBlock
  switch (block.type) {
    case 'heading':
    case 'paragraph':
    case 'quote':
      next = { ...block, text }
      break
    case 'code':
      next = { ...block, code: text }
      break
    case 'callout':
      next = { ...block, title: text }
      break
    case 'list': {
      const at = itemIndex ?? state.activeItemIndex ?? 0
      if (at < 0 || at >= block.items.length) return state
      next = { ...block, items: block.items.map((item, i) => (i === at ? text : item)) }
      break
    }
    default:
      return state
  }

  return {
    ...state,
    blocks: state.blocks.map((item, index) => (index === activeIndex ? next : item)),
    activeItemIndex: block.type === 'list' ? (itemIndex ?? state.activeItemIndex ?? 0) : null,
  }
}

/** Text leaves that can be bound straight to an auto-growing input. */
export function editableTextValue(block: EditableMarkdownBlock): string | null {
  switch (block.type) {
    case 'heading':
    case 'paragraph':
    case 'quote':
      return block.text
    case 'code':
      return block.code
    case 'callout':
      return block.title
    default:
      return null
  }
}

/** List structure changes reuse the production reducer instead of re-implementing it. */
export function addListItem(state: InlineEditorState): InlineEditorState {
  const { activeIndex } = state
  if (activeIndex === null || state.blocks[activeIndex]?.type !== 'list') return state
  const result = applyBlockAction(state.blocks, activeIndex, { type: 'listAddItem' })
  const list = result.blocks[activeIndex]
  return {
    ...state,
    blocks: result.blocks,
    activeItemIndex: list?.type === 'list' ? list.items.length - 1 : null,
  }
}

/** Inserts an item directly after the given list row (Enter on that row). */
export function addListItemAt(state: InlineEditorState, itemIndex: number): InlineEditorState {
  const { activeIndex } = state
  if (activeIndex === null) return state
  const block = state.blocks[activeIndex]
  if (block?.type !== 'list' || itemIndex < 0 || itemIndex >= block.items.length) return state
  const items = [...block.items]
  items.splice(itemIndex + 1, 0, '')
  return {
    ...state,
    blocks: state.blocks.map((item, i) => (i === activeIndex ? { ...block, items } : item)),
    activeItemIndex: itemIndex + 1,
  }
}

export function removeListItem(state: InlineEditorState, itemIndex: number): InlineEditorState {
  const { activeIndex } = state
  if (activeIndex === null || state.blocks[activeIndex]?.type !== 'list') return state
  const result = applyBlockAction(state.blocks, activeIndex, {
    type: 'listRemoveItem',
    itemIndex,
  })
  return { ...state, blocks: result.blocks, activeItemIndex: null }
}

/** Every toolbar action funnels through the same reducer as the old editor. */
export function runBlockAction(state: InlineEditorState, action: BlockAction): InlineEditorState {
  const requested = state.activeIndex ?? 0
  const result = applyBlockAction(state.blocks, requested, action)
  return {
    blocks: result.blocks,
    activeIndex: state.blocks.length === 0 ? null : result.activeIndex,
    activeItemIndex: null,
  }
}

export function convertActive(state: InlineEditorState, target: BlockKind): InlineEditorState {
  return runBlockAction(state, { type: 'convert', target })
}

export interface EnterKeyLike {
  key: string
  shiftKey?: boolean
  isComposing?: boolean
  keyCode?: number
}

/** IME composition must never be treated as a command key. */
export function isComposingKey(event: EnterKeyLike): boolean {
  return (
    event.isComposing === true ||
    event.key === 'Process' ||
    event.keyCode === 229
  )
}

export function shouldCreateBlockOnEnter(event: EnterKeyLike): boolean {
  return event.key === 'Enter' && !event.shiftKey && !isComposingKey(event)
}

export interface SelectionEdit {
  text: string
  start: number
  end: number
}

/** Wraps the selected range with inline Markdown markers, or inserts a placeholder. */
export function wrapInlineSelection(
  text: string,
  from: number,
  to: number,
  before: string,
  after: string,
  placeholder: string,
): SelectionEdit {
  const start = Math.min(Math.max(0, from), text.length)
  const end = Math.min(Math.max(start, to), text.length)
  const selected = text.slice(start, end) || placeholder
  const next = `${text.slice(0, start)}${before}${selected}${after}${text.slice(end)}`
  return {
    text: next,
    start: start + before.length,
    end: start + before.length + selected.length,
  }
}

/** Inserts a Markdown link and leaves the URL selected for immediate typing. */
export function insertMarkdownLink(text: string, from: number, to: number): SelectionEdit {
  const start = Math.min(Math.max(0, from), text.length)
  const end = Math.min(Math.max(start, to), text.length)
  const label = text.slice(start, end) || 'link'
  const url = 'url'
  const next = `${text.slice(0, start)}[${label}](${url})${text.slice(end)}`
  const urlStart = start + label.length + 3
  return { text: next, start: urlStart, end: urlStart + url.length }
}
