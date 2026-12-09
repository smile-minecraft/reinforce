import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import type { EditableMarkdownBlock } from './markdownBlocks.ts'
import { MarkdownBlock } from '../blocks/MarkdownBlock.tsx'
import { AutoGrowTextarea, BlockShell, EditIconButton, FloatingToolbar } from './InlineControls.tsx'
import {
  activated,
  addListItem,
  addListItemAt,
  convertActive,
  editBlockText,
  insertMarkdownLink,
  markdownFromState,
  removeListItem,
  replaceBlock,
  runBlockAction,
  selectBlock,
  shouldCreateBlockOnEnter,
  stateFromMarkdown,
  wrapInlineSelection,
  type InlineEditorState,
} from './inlineBlockEditorState.ts'

type InlineFormat = 'bold' | 'italic' | 'link'

const BLOCK_KINDS = ['paragraph', 'heading', 'callout', 'list', 'table', 'code', 'quote'] as const

function headingClass(level: number): string {
  switch (level) {
    case 1:
      return 'text-[1.375rem] font-semibold leading-tight'
    case 2:
      return 'text-[1.1875rem] font-semibold leading-tight'
    case 3:
      return 'text-[1.0625rem] font-semibold leading-tight'
    default:
      return 'text-base font-semibold leading-tight'
  }
}

function emptyState(): InlineEditorState {
  return { blocks: [{ type: 'paragraph', text: '' }], activeIndex: 0, activeItemIndex: null }
}

export function InlineMarkdownEditor({
  text,
  active,
  onActivate,
  onDeactivate,
  onChange,
  onMove,
  onDelete,
  canMoveUp,
  canMoveDown,
  label,
  blockLabel,
  showArrange = true,
}: {
  text: string
  active: boolean
  onActivate: () => void
  onDeactivate: () => void
  onChange: (text: string) => void
  onMove: (delta: -1 | 1) => void
  onDelete: () => void
  canMoveUp: boolean
  canMoveDown: boolean
  label: string
  /** Accessible name of the read-only shell that opens this editor. */
  blockLabel?: string
  /** Sections and intros have no sibling order of their own. */
  showArrange?: boolean
}) {
  const { t } = useTranslation()
  const [state, setState] = useState<InlineEditorState>(() => {
    const initial = text ? stateFromMarkdown(text) : emptyState()
    // Editing always starts on a concrete leaf, so the first keystroke lands.
    return active ? activated(initial) : initial
  })
  const [syncedValue, setSyncedValue] = useState(text)
  const [syncedActive, setSyncedActive] = useState(active)
  const containerRef = useRef<HTMLDivElement | null>(null)

  if (syncedValue !== text) {
    setSyncedValue(text)
    if (markdownFromState(state) !== text) {
      setState(text ? { ...stateFromMarkdown(text), activeIndex: 0 } : emptyState())
    }
  }

  // Same adjustment as above for the read -> edit transition of a mounted leaf.
  if (syncedActive !== active) {
    setSyncedActive(active)
    if (active && state.activeIndex === null) setState(activated(state))
  }

  function commit(next: InlineEditorState) {
    const markdown = markdownFromState(next)
    setSyncedValue(markdown)
    setState(next)
    onChange(markdown)
  }

  const activeIndex = state.activeIndex ?? 0
  const current = state.blocks[activeIndex]

  /** The active leaf is the only one holding a field, so the first field wins. */
  function activeField(): HTMLTextAreaElement | HTMLInputElement | null {
    const container = containerRef.current
    if (!container) return null
    const focused = document.activeElement
    if (
      (focused instanceof HTMLTextAreaElement || focused instanceof HTMLInputElement) &&
      container.contains(focused)
    ) {
      return focused
    }
    return container.querySelector('textarea, input')
  }

  useEffect(() => {
    if (!active) return
    activeField()?.focus()
  }, [active, state.activeIndex, state.activeItemIndex])

  function commitField(
    value: string,
    options: { itemIndex?: number; field?: 'title' | 'body' } = {},
  ) {
    if (!current) {
      const next = emptyState()
      next.blocks = [{ type: 'paragraph', text: value }]
      commit(next)
      return
    }
    if (current.type === 'list' && options.itemIndex !== undefined) {
      commit(editBlockText(state, value, options.itemIndex))
      return
    }
    if (current.type === 'callout' && options.field === 'body') {
      commit(replaceBlock(state, activeIndex, { ...current, body: value }))
      return
    }
    commit(editBlockText(state, value))
  }

  function applyFormat(format: InlineFormat) {
    const field = activeField()
    if (!field) return
    const value = field.value
    const from = field.selectionStart ?? value.length
    const to = field.selectionEnd ?? from
    const edit =
      format === 'bold'
        ? wrapInlineSelection(value, from, to, '**', '**', t('editor.inline.bold'))
        : format === 'italic'
          ? wrapInlineSelection(value, from, to, '*', '*', t('editor.inline.italic'))
          : insertMarkdownLink(value, from, to)
    commitField(edit.text)
    requestAnimationFrame(() => {
      field.focus()
      field.setSelectionRange(edit.start, edit.end)
    })
  }

  function handleKeyDown(
    event: ReactKeyboardEvent<HTMLTextAreaElement | HTMLInputElement>,
    options: { itemIndex?: number; field?: 'title' | 'body' } = {},
  ) {
    // While an IME composes, Enter commits the candidate instead of a block.
    if (!shouldCreateBlockOnEnter(event.nativeEvent)) return
    const key = event.key.toLowerCase()
    if ((event.ctrlKey || event.metaKey) && (key === 'b' || key === 'i' || key === 'k')) {
      event.preventDefault()
      applyFormat(key === 'b' ? 'bold' : key === 'i' ? 'italic' : 'link')
      return
    }
    if (event.key !== 'Enter' || event.shiftKey) return
    event.preventDefault()
    if (current?.type === 'list' && options.itemIndex !== undefined) {
      const empty = !(current.items[options.itemIndex] ?? '').trim()
      if (empty && current.items.length > 1) {
        commit(removeListItem(state, options.itemIndex))
      } else if (!empty) {
        commit(addListItemAt(state, options.itemIndex))
      }
      if (empty) onDeactivate()
      return
    }
    // An empty leaf serializes to nothing, so it lives in the editor state
    // until the learner types; no extra ContentBlock is needed.
    commit(runBlockAction(state, { type: 'add', target: 'paragraph' }))
  }

  if (!active) {
    return (
      <BlockShell active={false} onActivate={onActivate} label={blockLabel ?? label}>
        {text.trim() ? (
          <MarkdownBlock text={text} />
        ) : (
          <div className="min-h-11 rounded-block border border-dashed border-border px-3 py-2 text-sm text-ink-muted">
            {t('editor.inline.empty')}
          </div>
        )}
      </BlockShell>
    )
  }

  const blocks = state.blocks.length > 0 ? state.blocks : emptyState().blocks

  const toolbar = (
    <FloatingToolbar>
      <select
        aria-label={t('editor.inline.blockType')}
        value={current?.type ?? 'paragraph'}
        onChange={(event) => {
          const target = event.target.value as (typeof BLOCK_KINDS)[number]
          commit(convertActive(state, target))
        }}
        className="rf-inline-input min-h-11 rounded-block border border-border bg-canvas px-2 text-sm text-ink"
      >
        {BLOCK_KINDS.map((kind) => (
          <option key={kind} value={kind}>
            {t(`editor.targets.${kind}`)}
          </option>
        ))}
      </select>
      {current?.type === 'heading' && (
        <select
          aria-label={t('editor.fields.headingLevel')}
          value={current.level}
          onChange={(event) =>
            commit(
              runBlockAction(state, {
                type: 'headingLevel',
                level: Number(event.target.value) as 1 | 2 | 3 | 4 | 5 | 6,
              }),
            )
          }
          className="rf-inline-input min-h-11 rounded-block border border-border bg-canvas px-2 text-sm text-ink"
        >
          {[1, 2, 3, 4, 5, 6].map((level) => (
            <option key={level} value={level}>
              H{level}
            </option>
          ))}
        </select>
      )}
      <EditIconButton label={t('editor.inline.bold')} onClick={() => applyFormat('bold')}>
        <span className="font-bold">B</span>
      </EditIconButton>
      <EditIconButton label={t('editor.inline.italic')} onClick={() => applyFormat('italic')}>
        <span className="italic">I</span>
      </EditIconButton>
      <EditIconButton label={t('editor.inline.link')} onClick={() => applyFormat('link')}>
        <span className="underline">K</span>
      </EditIconButton>
      {showArrange && (
        <EditIconButton
          label={t('editor.inline.moveUp')}
          onClick={() => onMove(-1)}
          disabled={!canMoveUp}
        >
          ↑
        </EditIconButton>
      )}
      {showArrange && (
        <EditIconButton
          label={t('editor.inline.moveDown')}
          onClick={() => onMove(1)}
          disabled={!canMoveDown}
        >
          ↓
        </EditIconButton>
      )}
      {showArrange && (
        <EditIconButton label={t('editor.inline.delete')} onClick={onDelete} danger>
          ×
        </EditIconButton>
      )}
      <button
        type="button"
        onClick={() => commit(runBlockAction(state, { type: 'add', target: 'paragraph' }))}
        className="rf-inline-icon-btn min-h-11 rounded-control border border-border bg-surface px-3 text-sm font-medium text-ink hover:bg-subtle"
      >
        {t('editor.inline.add')}
      </button>
    </FloatingToolbar>
  )

  function renderLeaf(block: EditableMarkdownBlock, index: number) {
    if (state.activeIndex !== null && index !== state.activeIndex) {
      // A Markdown block holds several leaves; the inactive ones stay readable
      // and switch the active leaf instead of showing raw Markdown.
      return (
        <div
          key={`read-${index}`}
          role="button"
          tabIndex={0}
          aria-label={t('editor.inline.partEdit', { index: index + 1 })}
          onClick={() => setState(selectBlock(state, index))}
          onKeyDown={(event) => {
            if (event.key !== 'Enter' && event.key !== ' ') return
            event.preventDefault()
            setState(selectBlock(state, index))
          }}
          className="cursor-text rounded-block px-2 py-1 hover:border-border"
        >
          <MarkdownBlock text={markdownFromState({ ...state, blocks: [block], activeIndex: null })} />
        </div>
      )
    }

    switch (block.type) {
      case 'heading':
      case 'paragraph':
        return (
          <div key={`edit-${index}`} className="px-2 py-1">
            <AutoGrowTextarea
              label={`${label} ${index + 1}`}
              placeholder={t('editor.inline.emptyBlock')}
              value={block.text}
              onChange={(value) => commit(editBlockText(state, value))}
              onKeyDown={handleKeyDown}
              className={block.type === 'heading' ? headingClass(block.level) : ''}
            />
          </div>
        )
      case 'quote':
        return (
          <blockquote key={`edit-${index}`} className="rounded-block bg-subtle px-3 py-2">
            <AutoGrowTextarea
              label={`${label} ${index + 1}`}
              placeholder={t('editor.inline.emptyBlock')}
              value={block.text}
              onChange={(value) => commit(editBlockText(state, value))}
              onKeyDown={handleKeyDown}
              className="text-ink-muted"
            />
          </blockquote>
        )
      case 'code':
        return (
          <div key={`edit-${index}`} className="rounded-block border border-border bg-subtle p-3">
            <AutoGrowTextarea
              label={t('editor.fields.code')}
              value={block.code}
              onChange={(value) => commit(editBlockText(state, value))}
              onKeyDown={handleKeyDown}
              className="font-mono text-xs"
            />
          </div>
        )
      case 'callout':
        return (
          <details key={`edit-${index}`} open className="rf-callout rounded-block border border-border bg-subtle">
            <summary className="flex min-h-11 items-center gap-2 px-3 py-2 font-semibold">
              <AutoGrowTextarea
                label={t('editor.fields.title')}
                value={block.title}
                onChange={(value) => commit(editBlockText(state, value))}
                onKeyDown={handleKeyDown}
              />
            </summary>
            <div className="px-3 pb-3">
              <AutoGrowTextarea
                label={t('editor.fields.body')}
                value={block.body}
                onChange={(value) => commitField(value, { field: 'body' })}
                onKeyDown={(event) => handleKeyDown(event, { field: 'body' })}
              />
            </div>
          </details>
        )
      case 'rule':
        return <hr key={`edit-${index}`} className="my-3 border-border" />
      case 'list':
        return (
          <ul key={`edit-${index}`} className="space-y-1 pl-1">
            {block.items.map((item, itemIndex) => (
              <li key={itemIndex} className="flex items-start gap-2">
                <span className="min-w-6 pt-1 font-mono text-xs text-ink-muted">
                  {block.ordered ? `${block.start + itemIndex}.` : '•'}
                </span>
                <div className="min-w-0 flex-1">
                  <AutoGrowTextarea
                        label={`${t('editor.fields.items')} ${itemIndex + 1}`}
                    value={item}
                    onChange={(value) => commit(editBlockText(state, value, itemIndex))}
                    onKeyDown={(event) => handleKeyDown(event, { itemIndex })}
                  />
                </div>
                <EditIconButton
                  label={t('editor.fields.removeItem')}
                  onClick={() => commit(removeListItem(state, itemIndex))}
                  disabled={block.items.length <= 1}
                  danger
                >
                  ×
                </EditIconButton>
              </li>
            ))}
            <li>
              <button
                type="button"
                onClick={() => commit(addListItem(state))}
                className="rf-inline-icon-btn min-h-11 rounded-control border border-border bg-surface px-3 text-xs text-ink hover:bg-subtle"
              >
                {t('editor.fields.addItem')}
              </button>
            </li>
          </ul>
        )
      case 'table': {
        const columns = Math.max(1, block.headers.length)
        return (
          <div key={`edit-${index}`} className="rf-table-wrap">
            <table>
              <thead>
                <tr>
                  {block.headers.map((header, col) => (
                    <th key={`h-${col}`}>
                      <input
                        aria-label={`${t('editor.fields.headers')} ${col + 1}`}
                        value={header}
                        onChange={(event) => {
                          const headers = [...block.headers]
                          headers[col] = event.target.value
                          commit(replaceBlock(state, index, { ...block, headers }))
                        }}
                        onKeyDown={(event) => handleKeyDown(event)}
                        className="rf-inline-input w-full bg-transparent"
                      />
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {block.rows.map((row, rowIndex) => (
                  <tr key={`r-${rowIndex}`}>
                    {Array.from({ length: columns }, (_, col) => (
                      <td key={`c-${rowIndex}-${col}`}>
                        <input
                            aria-label={`${t('editor.fields.rows')} ${rowIndex + 1}, ${col + 1}`}
                          value={row[col] ?? ''}
                          onChange={(event) => {
                            const rows = block.rows.map((cells, r) =>
                              r === rowIndex
                                ? cells.map((cell, c) => (c === col ? event.target.value : cell))
                                : cells,
                            )
                            commit(replaceBlock(state, index, { ...block, rows }))
                          }}
                          onKeyDown={(event) => handleKeyDown(event)}
                          className="rf-inline-input w-full bg-transparent"
                        />
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
            <div className="flex flex-wrap gap-1.5 px-2 py-2">
              <button
                type="button"
                onClick={() => commit(runBlockAction(state, { type: 'tableAddRow' }))}
                className="rf-inline-icon-btn min-h-11 rounded-control border border-border bg-surface px-3 text-xs"
              >
                {t('editor.fields.addRow')}
              </button>
              <button
                type="button"
                onClick={() => commit(runBlockAction(state, { type: 'tableAddColumn' }))}
                className="rf-inline-icon-btn min-h-11 rounded-control border border-border bg-surface px-3 text-xs"
              >
                {t('editor.fields.addColumn')}
              </button>
              {block.rows.length > 0 && (
                <button
                  type="button"
                  onClick={() => commit(runBlockAction(state, { type: 'tableRemoveRow' }))}
                  className="rf-inline-icon-btn min-h-11 rounded-control border border-border bg-surface px-3 text-xs text-bad"
                >
                  {t('editor.fields.removeRow')}
                </button>
              )}
            </div>
          </div>
        )
      }
    }
  }

  return (
    <div ref={containerRef} className="rf-prose max-w-none">
      {toolbar}
      {blocks.map((block, index) => renderLeaf(block, index))}
      <button
        type="button"
        onClick={onDeactivate}
        className="rf-inline-icon-btn mt-2 min-h-11 rounded-control border border-accent bg-accent-soft px-3 text-xs font-medium text-accent"
      >
        {t('editor.inline.blockDone')}
      </button>
    </div>
  )
}
