import {
  parseEditableBlocks,
  serializeEditableBlocks,
  type EditableMarkdownBlock,
} from './markdownBlocks.ts'
import { applyVisibleEntityPatch } from '../workspace/workbenchModel.ts'

export { applyVisibleEntityPatch, buildRevisePatch } from '../workspace/workbenchModel.ts'

export type BlockKind =
  | 'paragraph'
  | 'heading'
  | 'callout'
  | 'list'
  | 'table'
  | 'code'
  | 'quote'
  | 'rule'

export type BlockAction =
  | { type: 'convert'; target: BlockKind }
  | { type: 'add'; target: BlockKind; position?: 'before' | 'after' }
  | { type: 'move'; delta: -1 | 1 }
  | { type: 'delete' }
  | { type: 'headingLevel'; level: 1 | 2 | 3 | 4 | 5 | 6 }
  | { type: 'toggleOrdered' }
  | { type: 'listAddItem' }
  | { type: 'listRemoveItem'; itemIndex?: number }
  | { type: 'tableAddRow' }
  | { type: 'tableAddColumn' }
  | { type: 'tableRemoveRow'; rowIndex?: number }

export interface BlockState {
  blocks: EditableMarkdownBlock[]
  activeIndex: number
}

export function blocksFromMarkdown(markdown: string): EditableMarkdownBlock[] {
  return parseEditableBlocks(markdown)
}

export function markdownFromBlocks(blocks: EditableMarkdownBlock[]): string {
  return serializeEditableBlocks(blocks)
}

export function blockText(block: EditableMarkdownBlock): string {
  switch (block.type) {
    case 'heading':
    case 'paragraph':
    case 'quote':
      return block.text
    case 'callout':
      return [block.title, block.body].filter(Boolean).join('\n')
    case 'code':
      return block.code
    case 'list':
      return block.items.join('\n')
    case 'table':
      return [...block.headers, ...block.rows.flat()].join(' ')
    case 'rule':
      return ''
  }
}

export function defaultBlock(target: BlockKind): EditableMarkdownBlock {
  switch (target) {
    case 'paragraph':
      return { type: 'paragraph', text: '' }
    case 'heading':
      return { type: 'heading', level: 2, text: '' }
    case 'callout':
      return { type: 'callout', kind: 'note', fold: null, title: '', body: '' }
    case 'list':
      return { type: 'list', ordered: false, start: 1, items: [''] }
    case 'table':
      return { type: 'table', headers: ['Column 1', 'Column 2'], rows: [['', '']] }
    case 'code':
      return { type: 'code', language: null, code: '' }
    case 'quote':
      return { type: 'quote', text: '' }
    case 'rule':
      return { type: 'rule' }
  }
}

function convertBlock(block: EditableMarkdownBlock, target: BlockKind): EditableMarkdownBlock {
  if (block.type === target) return block
  const text = blockText(block)
  switch (target) {
    case 'paragraph':
      return { type: 'paragraph', text }
    case 'heading':
      return { type: 'heading', level: 2, text }
    case 'quote':
      return { type: 'quote', text }
    case 'callout':
      return { type: 'callout', kind: 'note', fold: null, title: text.split('\n')[0] ?? '', body: '' }
    case 'code':
      return { type: 'code', language: null, code: text }
    case 'list':
      return {
        type: 'list',
        ordered: false,
        start: 1,
        items: text.split('\n').filter((line) => line.trim().length > 0),
      }
    case 'table':
      return { type: 'table', headers: text.split('\n').slice(0, 2), rows: [] }
    case 'rule':
      return { type: 'rule' }
  }
}

function clampIndex(index: number, length: number): number {
  if (length === 0) return 0
  return Math.min(Math.max(0, index), length - 1)
}

/** Every toolbar control funnels through one pure reducer so the block list stays canonical. */
export function applyBlockAction(
  blocks: EditableMarkdownBlock[],
  requestedIndex: number,
  action: BlockAction,
): BlockState {
  const index = clampIndex(requestedIndex, blocks.length)
  const replace = (next: EditableMarkdownBlock, at = index): BlockState => ({
    blocks: blocks.map((block, i) => (i === at ? next : block)),
    activeIndex: at,
  })

  switch (action.type) {
    case 'convert':
      return replace(convertBlock(blocks[index] ?? defaultBlock('paragraph'), action.target))

    case 'add': {
      const at = blocks.length === 0 ? 0 : action.position === 'before' ? index : index + 1
      const next = [...blocks]
      next.splice(at, 0, defaultBlock(action.target))
      return { blocks: next, activeIndex: at }
    }

    case 'move': {
      const target = index + action.delta
      if (target < 0 || target >= blocks.length) return { blocks, activeIndex: index }
      const next = [...blocks]
      const [moved] = next.splice(index, 1)
      next.splice(target, 0, moved)
      return { blocks: next, activeIndex: target }
    }

    case 'delete': {
      if (blocks.length === 0) return { blocks, activeIndex: 0 }
      const next = blocks.filter((_, i) => i !== index)
      return { blocks: next, activeIndex: clampIndex(index, next.length) }
    }

    case 'headingLevel': {
      const block = blocks[index]
      if (block?.type === 'heading') return replace({ ...block, level: action.level })
      return replace({ type: 'heading', level: action.level, text: blockText(block ?? defaultBlock('paragraph')) })
    }

    case 'toggleOrdered': {
      const block = blocks[index]
      if (block?.type === 'list') return replace({ ...block, ordered: !block.ordered })
      return replace({
        type: 'list',
        ordered: true,
        start: 1,
        items: blockText(block ?? defaultBlock('paragraph'))
          .split('\n')
          .filter((line) => line.trim().length > 0),
      })
    }

    case 'listAddItem': {
      const block = blocks[index]
      if (block?.type !== 'list') return { blocks, activeIndex: index }
      return replace({ ...block, items: [...block.items, ''] })
    }

    case 'listRemoveItem': {
      const block = blocks[index]
      if (block?.type !== 'list' || block.items.length <= 1) return { blocks, activeIndex: index }
      const at = clampIndex(action.itemIndex ?? block.items.length - 1, block.items.length)
      return replace({ ...block, items: block.items.filter((_, i) => i !== at) })
    }

    case 'tableAddRow': {
      const block = blocks[index]
      if (block?.type !== 'table') return { blocks, activeIndex: index }
      return replace({
        ...block,
        rows: [...block.rows, block.headers.map(() => '')],
      })
    }

    case 'tableAddColumn': {
      const block = blocks[index]
      if (block?.type !== 'table') return { blocks, activeIndex: index }
      return replace({
        ...block,
        headers: [...block.headers, ''],
        rows: block.rows.map((row) => [...row, '']),
      })
    }

    case 'tableRemoveRow': {
      const block = blocks[index]
      if (block?.type !== 'table' || block.rows.length === 0) return { blocks, activeIndex: index }
      const at = clampIndex(action.rowIndex ?? block.rows.length - 1, block.rows.length)
      return replace({ ...block, rows: block.rows.filter((_, i) => i !== at) })
    }
  }
}

/** Editing a Markdown leaf keeps every non-Markdown block and hidden field intact. */
export function updateContentBlockText<T extends Record<string, unknown>>(
  data: T,
  field: string,
  index: number,
  text: string,
): T {
  const current = data[field]
  if (!Array.isArray(current)) return data
  const next = current.map((block, i) => {
    if (i !== index) return block
    const record = block as { type?: unknown }
    return record?.type === 'markdown' ? { ...record, text } : block
  })
  return applyVisibleEntityPatch(data, { [field]: next } as Partial<T>)
}

export function replaceMarkdownBlockText(_original: string, next: string): string {
  return next
}
