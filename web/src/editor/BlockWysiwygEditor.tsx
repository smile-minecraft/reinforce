import { useCallback, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { MarkdownBlock } from '../blocks/MarkdownBlock'
import { serializeEditableBlocks, type EditableMarkdownBlock } from './markdownBlocks'
import {
  applyBlockAction,
  blocksFromMarkdown,
  markdownFromBlocks,
  type BlockAction,
  type BlockKind,
} from './markdownEditorState.ts'

const BLOCK_TARGETS: BlockKind[] = [
  'paragraph',
  'heading',
  'callout',
  'list',
  'table',
  'code',
  'quote',
]

function replaceAt(
  blocks: EditableMarkdownBlock[],
  index: number,
  next: EditableMarkdownBlock,
): EditableMarkdownBlock[] {
  return blocks.map((block, i) => (i === index ? next : block))
}

function BlockFields({
  block,
  disabled,
  onChange,
  onAction,
}: {
  block: EditableMarkdownBlock
  disabled: boolean
  onChange: (next: EditableMarkdownBlock) => void
  onAction: (action: BlockAction) => void
}) {
  const { t } = useTranslation()
  const inputClass = 'mt-1 min-h-10 w-full rounded-block border border-border bg-canvas px-2.5 py-2 text-sm text-ink'
  const labelClass = 'block text-xs font-medium text-ink-muted'

  switch (block.type) {
    case 'heading':
      return (
        <div className="space-y-2">
          <label className={labelClass}>
            {t('editor.fields.headingLevel')}
            <select
              value={block.level}
              disabled={disabled}
              onChange={(e) =>
                onChange({
                  ...block,
                  level: Number(e.target.value) as 1 | 2 | 3 | 4 | 5 | 6,
                })
              }
              className={inputClass}
            >
              {[1, 2, 3, 4, 5, 6].map((level) => (
                <option key={level} value={level}>
                  H{level}
                </option>
              ))}
            </select>
          </label>
          <textarea
            aria-label={t('editor.fields.text')}
            rows={2}
            value={block.text}
            disabled={disabled}
            onChange={(e) => onChange({ ...block, text: e.target.value })}
            className={inputClass}
          />
        </div>
      )

    case 'paragraph':
    case 'quote':
      return (
        <textarea
          aria-label={t('editor.fields.text')}
          rows={3}
          value={block.text}
          disabled={disabled}
          onChange={(e) => onChange({ ...block, text: e.target.value })}
          className={inputClass}
        />
      )

    case 'callout':
      return (
        <div className="space-y-2">
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
            <label className={labelClass}>
              {t('editor.fields.calloutKind')}
              <input
                value={block.kind}
                disabled={disabled}
                onChange={(e) => onChange({ ...block, kind: e.target.value })}
                className={inputClass}
              />
            </label>
            <label className={labelClass}>
              {t('editor.fields.title')}
              <input
                value={block.title}
                disabled={disabled}
                onChange={(e) => onChange({ ...block, title: e.target.value })}
                className={inputClass}
              />
            </label>
            <label className={labelClass}>
              {t('editor.fields.fold')}
              <select
                value={block.fold ?? 'none'}
                disabled={disabled}
                onChange={(e) =>
                  onChange({
                    ...block,
                    fold:
                      e.target.value === 'open'
                        ? 'open'
                        : e.target.value === 'closed'
                          ? 'closed'
                          : null,
                  })
                }
                className={inputClass}
              >
                <option value="none">{t('editor.fold.none')}</option>
                <option value="open">{t('editor.fold.open')}</option>
                <option value="closed">{t('editor.fold.closed')}</option>
              </select>
            </label>
          </div>
          <textarea
            aria-label={t('editor.fields.body')}
            rows={3}
            value={block.body}
            disabled={disabled}
            onChange={(e) => onChange({ ...block, body: e.target.value })}
            className={inputClass}
          />
        </div>
      )

    case 'code':
      return (
        <div className="space-y-2">
          <label className={labelClass}>
            {t('editor.fields.language')}
            <input
              value={block.language ?? ''}
              disabled={disabled}
              onChange={(e) => onChange({ ...block, language: e.target.value || null })}
              className={inputClass}
            />
          </label>
          <textarea
            aria-label={t('editor.fields.code')}
            rows={4}
            value={block.code}
            disabled={disabled}
            onChange={(e) => onChange({ ...block, code: e.target.value })}
            className={`${inputClass} font-mono text-xs`}
          />
        </div>
      )

    case 'list':
      return (
        <div className="space-y-2">
          <div className="flex flex-wrap items-center gap-4">
            <label className="inline-flex min-h-10 items-center gap-2 text-xs text-ink">
              <input
                type="checkbox"
                checked={block.ordered}
                disabled={disabled}
                onChange={() => onAction({ type: 'toggleOrdered' })}
                className="h-4 w-4 accent-accent"
              />
              {t('editor.fields.ordered')}
            </label>
            {block.ordered && (
              <label className={labelClass}>
                {t('editor.fields.start')}
                <input
                  type="number"
                  value={block.start}
                  disabled={disabled}
                  onChange={(e) => onChange({ ...block, start: Number(e.target.value) })}
                  className="mt-1 w-20 rounded-block border border-border bg-canvas px-2 py-1 text-sm text-ink"
                />
              </label>
            )}
          </div>
          {block.items.map((item, itemIndex) => (
            <div key={itemIndex} className="flex items-start gap-2">
              <input
                aria-label={`${t('editor.fields.items')} ${itemIndex + 1}`}
                value={item}
                disabled={disabled}
                onChange={(e) => {
                  const items = [...block.items]
                  items[itemIndex] = e.target.value
                  onChange({ ...block, items })
                }}
                className={inputClass}
              />
              <button
                type="button"
                disabled={disabled || block.items.length <= 1}
                onClick={() => onAction({ type: 'listRemoveItem', itemIndex })}
                className="rf-btn rf-btn-ghost rf-btn-sm"
              >
                {t('editor.fields.removeItem')}
              </button>
            </div>
          ))}
          <button
            type="button"
            disabled={disabled}
            onClick={() => onAction({ type: 'listAddItem' })}
            className="rf-btn rf-btn-quiet rf-btn-sm"
          >
            {t('editor.fields.addItem')}
          </button>
        </div>
      )

    case 'table':
      return (
        <div className="space-y-2">
          <div className="grid gap-2" style={{ gridTemplateColumns: `repeat(${block.headers.length}, minmax(0, 1fr))` }}>
            {block.headers.map((header, col) => (
              <input
                key={`h-${col}`}
                aria-label={`${t('editor.fields.headers')} ${col + 1}`}
                value={header}
                disabled={disabled}
                onChange={(e) => {
                  const headers = [...block.headers]
                  headers[col] = e.target.value
                  onChange({ ...block, headers })
                }}
                className={inputClass}
              />
            ))}
          </div>
          {block.rows.map((row, rowIndex) => (
            <div
              key={`r-${rowIndex}`}
              className="grid gap-2"
              style={{ gridTemplateColumns: `repeat(${block.headers.length}, minmax(0, 1fr))` }}
            >
              {block.headers.map((_, col) => (
                <input
                  key={`c-${rowIndex}-${col}`}
                  aria-label={`${t('editor.fields.rows')} ${rowIndex + 1}, ${col + 1}`}
                  value={row[col] ?? ''}
                  disabled={disabled}
                  onChange={(e) => {
                    const rows = block.rows.map((cells, r) =>
                      r === rowIndex ? cells.map((cell, c) => (c === col ? e.target.value : cell)) : cells,
                    )
                    onChange({ ...block, rows })
                  }}
                  className={inputClass}
                />
              ))}
            </div>
          ))}
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              disabled={disabled}
              onClick={() => onAction({ type: 'tableAddRow' })}
              className="rf-btn rf-btn-quiet rf-btn-sm"
            >
              {t('editor.fields.addRow')}
            </button>
            <button
              type="button"
              disabled={disabled}
              onClick={() => onAction({ type: 'tableAddColumn' })}
              className="rf-btn rf-btn-quiet rf-btn-sm"
            >
              {t('editor.fields.addColumn')}
            </button>
            {block.rows.length > 0 && (
              <button
                type="button"
                disabled={disabled}
                onClick={() => onAction({ type: 'tableRemoveRow' })}
                className="rf-btn rf-btn-ghost rf-btn-sm"
              >
                {t('editor.fields.removeRow')}
              </button>
            )}
          </div>
        </div>
      )

    case 'rule':
      return <div className="border-t border-border pt-2 text-xs text-ink-muted">{t('editor.targets.rule')}</div>
  }
}

export function BlockWysiwygEditor({
  value,
  onChange,
  label,
  readOnly = false,
  rows = 6,
}: {
  value: string
  onChange: (text: string) => void
  label?: string
  readOnly?: boolean
  rows?: number
}) {
  const { t } = useTranslation()
  const [blocks, setBlocks] = useState<EditableMarkdownBlock[]>(() => blocksFromMarkdown(value))
  const [rawText, setRawText] = useState(value)
  const [mode, setMode] = useState<'blocks' | 'text'>('blocks')
  const [activeIndex, setActiveIndex] = useState(0)
  const [syncedValue, setSyncedValue] = useState(value)

  if (syncedValue !== value) {
    setSyncedValue(value)
    if (mode === 'blocks') {
      setBlocks(blocksFromMarkdown(value))
    } else {
      setRawText(value)
    }
  }

  const commit = useCallback(
    (next: EditableMarkdownBlock[]) => {
      const markdown = markdownFromBlocks(next)
      setSyncedValue(markdown)
      setBlocks(next)
      onChange(markdown)
    },
    [onChange],
  )

  const run = useCallback(
    (action: BlockAction) => {
      const result = applyBlockAction(blocks, activeIndex, action)
      setActiveIndex(result.activeIndex)
      commit(result.blocks)
    },
    [activeIndex, blocks, commit],
  )

  function switchMode(next: 'blocks' | 'text') {
    if (next === mode) return
    if (next === 'text') {
      const text = markdownFromBlocks(blocks)
      setRawText(text)
      setMode('text')
      return
    }
    const parsed = blocksFromMarkdown(rawText)
    const markdown = markdownFromBlocks(parsed)
    setSyncedValue(markdown)
    setBlocks(parsed)
    setActiveIndex(0)
    setMode('blocks')
    if (!readOnly && markdown !== value) {
      onChange(markdown)
    }
  }

  const blockPreview = (block: EditableMarkdownBlock, index: number) => (
    <div
      key={`${block.type}-${index}`}
      role={readOnly ? undefined : 'button'}
      tabIndex={readOnly ? undefined : 0}
      onClick={readOnly ? undefined : () => setActiveIndex(index)}
      onKeyDown={
        readOnly
          ? undefined
          : (e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault()
                setActiveIndex(index)
              }
            }
      }
      className={`rounded-block border px-3 py-2 transition-colors ${
        !readOnly && activeIndex === index
          ? 'border-accent bg-accent-soft/40'
          : 'border-border bg-surface hover:border-accent/60'
      } ${readOnly ? '' : 'cursor-text'}`}
    >
      <div className="mb-1 text-[10px] font-semibold tracking-wide text-ink-muted uppercase">
        {index + 1} · {t(`editor.targets.${block.type}`)}
      </div>
      <MarkdownBlock text={serializeEditableBlocks([block])} />
    </div>
  )

  return (
    <div data-no-swipe="true" className="space-y-2">
      {label && <div className="text-xs font-medium text-ink">{label}</div>}

      <div className="flex flex-wrap items-center gap-1.5 rounded-block border border-border bg-subtle/50 p-2">
        {!readOnly &&
          BLOCK_TARGETS.map((target) => (
            <button
              key={target}
              type="button"
              onClick={() => {
                const result = applyBlockAction(blocks, activeIndex, { type: 'add', target })
                setActiveIndex(result.activeIndex)
                commit(result.blocks)
              }}
              className="rf-btn rf-btn-ghost rf-btn-sm"
            >
              + {t(`editor.targets.${target}`)}
            </button>
          ))}
        {!readOnly && blocks.length > 0 && (
          <>
            <button
              type="button"
              onClick={() => run({ type: 'move', delta: -1 })}
              disabled={activeIndex === 0}
              className="rf-btn rf-btn-ghost rf-btn-sm"
            >
              {t('editor.moveUp')}
            </button>
            <button
              type="button"
              onClick={() => run({ type: 'move', delta: 1 })}
              disabled={activeIndex >= blocks.length - 1}
              className="rf-btn rf-btn-ghost rf-btn-sm"
            >
              {t('editor.moveDown')}
            </button>
            <button type="button" onClick={() => run({ type: 'delete' })} className="rf-btn rf-btn-ghost rf-btn-sm text-bad">
              {t('editor.deleteBlock')}
            </button>
          </>
        )}
        <button
          type="button"
          onClick={() => switchMode(mode === 'blocks' ? 'text' : 'blocks')}
          className="rf-btn rf-btn-quiet rf-btn-sm"
        >
          {mode === 'blocks' ? t('editor.textMode') : t('editor.blockMode')}
        </button>
      </div>

      {mode === 'text' ? (
        <textarea
          aria-label={label ?? t('editor.fields.rawMarkdown')}
          rows={rows}
          value={rawText}
          readOnly={readOnly}
          onChange={(e) => {
            setRawText(e.target.value)
            setSyncedValue(e.target.value)
            onChange(e.target.value)
          }}
          className="w-full rounded-block border border-border bg-canvas p-3 font-mono text-xs leading-relaxed text-ink"
        />
      ) : blocks.length === 0 ? (
        <div className="rounded-block border border-dashed border-border px-3 py-6 text-center text-sm text-ink-muted">
          {t('editor.empty')}
        </div>
      ) : (
        <div className="space-y-2">
          {blocks.map((block, index) =>
            !readOnly && activeIndex === index ? (
              <div key={`${block.type}-${index}`} className="rounded-block border border-accent bg-surface p-3">
                <div className="mb-2 text-[10px] font-semibold tracking-wide text-accent uppercase">
                  {index + 1} · {t(`editor.targets.${block.type}`)}
                </div>
                <BlockFields
                  block={block}
                  disabled={readOnly}
                  onChange={(next) => commit(replaceAt(blocks, index, next))}
                  onAction={run}
                />
              </div>
            ) : (
              blockPreview(block, index)
            ),
          )}
        </div>
      )}
    </div>
  )
}
