import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { ContentBlock, DiagramSyntax } from '../api/types.ts'
import { BlockRenderer } from '../blocks/BlockRenderer.tsx'
import { defaultBlock } from './markdownEditorState.ts'
import { serializeEditableBlocks } from './markdownBlocks.ts'
import { BlockShell, EditIconButton } from './InlineControls.tsx'
import { InlineMarkdownEditor } from './InlineMarkdownEditor.tsx'
import { InlinePinsEditor } from './InlinePinsEditor.tsx'
import { InlineOcclusionEditor } from './InlineOcclusionEditor.tsx'
import {
  InlineDiagramEditor,
  InlineImageEditor,
  InlineMathEditor,
} from './InlineSourceEditors.tsx'
import { InlineUploadEditor } from './InlineUploadEditor.tsx'
import { UploadTargetsMenu } from './InlineUploadMenu.tsx'
import { useCanUpload } from './useCanUpload.ts'
import type { UploadTarget } from './uploadModel.ts'
import { setMarkdownText } from './inlineEntityModel.ts'

const MARKDOWN_TARGETS = ['paragraph', 'heading', 'list', 'table', 'code', 'quote', 'callout', 'rule'] as const
type MarkdownTarget = (typeof MARKDOWN_TARGETS)[number]
type InsertTarget = MarkdownTarget | 'math' | 'diagram'

function newBlock(target: InsertTarget): ContentBlock {
  if (target === 'math') return { type: 'math', latex: '', display: true }
  if (target === 'diagram') {
    return { type: 'diagram', source: '', syntax: 'mermaid' as DiagramSyntax, svg_cache: null, node_bindings: [] }
  }
  return { type: 'markdown', text: serializeEditableBlocks([defaultBlock(target)]) }
}

export function InlineContentEditor({
  blocks,
  onChange,
  label,
}: {
  blocks: ContentBlock[]
  onChange: (blocks: ContentBlock[]) => void
  label?: string
}) {
  const { t } = useTranslation()
  const [activeIndex, setActiveIndex] = useState<number | null>(null)
  const [insertAt, setInsertAt] = useState<number | null>(null)
  const [uploadAt, setUploadAt] = useState<{ target: UploadTarget; at: number } | null>(null)
  const canUpload = useCanUpload()

  function replace(index: number, block: ContentBlock) {
    onChange(blocks.map((item, i) => (i === index ? block : item)))
  }

  function insert(target: InsertTarget, at: number) {
    const next = [...blocks]
    next.splice(at, 0, newBlock(target))
    onChange(next)
    setActiveIndex(at)
    setInsertAt(null)
  }

  /** Pins and masks open straight into their editor once the file is stored. */
  function insertUploaded(block: ContentBlock, at: number) {
    const next = [...blocks]
    next.splice(at, 0, block)
    onChange(next)
    setActiveIndex(at)
    setUploadAt(null)
    setInsertAt(null)
  }

  function remove(index: number) {
    onChange(blocks.filter((_, i) => i !== index))
    setActiveIndex(null)
  }

  function move(index: number, delta: -1 | 1) {
    const target = index + delta
    if (target < 0 || target >= blocks.length) return
    const next = [...blocks]
    const [moved] = next.splice(index, 1)
    next.splice(target, 0, moved)
    onChange(next)
    setActiveIndex(target)
  }

  function insertionPoint(index: number) {
    return (
      <div>
        <div className="relative flex min-h-11 items-center">
          <button
            type="button"
            aria-label={t('editor.inline.insert')}
            title={t('editor.inline.insert')}
            onClick={() => setInsertAt((current) => (current === index ? null : index))}
            className="rf-inline-icon-btn flex min-h-11 min-w-11 items-center justify-center rounded-full border border-dashed border-border bg-surface text-lg text-ink-muted hover:border-accent hover:text-accent"
          >
            +
          </button>
          {insertAt === index && (
            <div
              role="menu"
              className="absolute left-11 top-0 z-40 flex max-w-[calc(100vw-6rem)] flex-wrap gap-1 rounded-control border border-border bg-surface p-2 shadow-lg"
            >
              {MARKDOWN_TARGETS.map((target) => (
                <button
                  key={target}
                  type="button"
                  role="menuitem"
                  onClick={() => insert(target, index)}
                  className="rf-inline-icon-btn min-h-11 rounded-control border border-border bg-canvas px-2.5 text-xs text-ink hover:bg-subtle"
                >
                  {t(`editor.targets.${target}`)}
                </button>
              ))}
              {(['math', 'diagram'] as const).map((target) => (
                <button
                  key={target}
                  type="button"
                  role="menuitem"
                  onClick={() => insert(target, index)}
                  className="rf-inline-icon-btn min-h-11 rounded-control border border-accent bg-accent-soft px-2.5 text-xs text-accent"
                >
                  {t(`editor.inline.${target}`)}
                </button>
              ))}
              <UploadTargetsMenu
                canUpload={canUpload}
                onPick={(target) => {
                  setInsertAt(null)
                  setUploadAt({ target, at: index })
                }}
              />
            </div>
          )}
        </div>
        {uploadAt?.at === index && (
          <div className="py-1">
            <InlineUploadEditor
              target={uploadAt.target}
              canUpload={canUpload}
              onInsert={(block) => insertUploaded(block, index)}
              onCancel={() => setUploadAt(null)}
            />
          </div>
        )}
      </div>
    )
  }

  function blockControls(index: number) {
    return (
      <div className="flex flex-wrap items-center justify-end gap-1.5 py-1">
        <EditIconButton
          label={t('editor.inline.moveUp')}
          onClick={() => move(index, -1)}
          disabled={index === 0}
        >
          ↑
        </EditIconButton>
        <EditIconButton
          label={t('editor.inline.moveDown')}
          onClick={() => move(index, 1)}
          disabled={index === blocks.length - 1}
        >
          ↓
        </EditIconButton>
        <EditIconButton label={t('editor.inline.delete')} onClick={() => remove(index)} danger>
          ×
        </EditIconButton>
      </div>
    )
  }

  function renderActive(block: ContentBlock, index: number) {
    const done = () => setActiveIndex(null)
    switch (block.type) {
      case 'markdown':
        return (
          <InlineMarkdownEditor
            text={block.text}
            label={label ?? t('editor.fields.text')}
            blockLabel={t('editor.inline.blockEdit', { index: index + 1 })}
            active
            onActivate={() => setActiveIndex(index)}
            onDeactivate={done}
            onChange={(text) => replace(index, setMarkdownText({ blocks }, index, text).blocks[index]!)}
            onMove={(delta) => move(index, delta)}
            onDelete={() => remove(index)}
            canMoveUp={index > 0}
            canMoveDown={index < blocks.length - 1}
          />
        )
      case 'math':
        return <InlineMathEditor block={block} onChange={(next) => replace(index, next)} onDone={done} />
      case 'diagram':
        return (
          <InlineDiagramEditor block={block} onChange={(next) => replace(index, next)} onDone={done} />
        )
      case 'image':
        return <InlineImageEditor block={block} onChange={(next) => replace(index, next)} onDone={done} />
      case 'interactive_pins':
        return <InlinePinsEditor block={block} onChange={(next) => replace(index, next)} onDone={done} />
      case 'image_occlusion':
        return (
          <InlineOcclusionEditor block={block} onChange={(next) => replace(index, next)} onDone={done} />
        )
    }
  }

  return (
    <div data-no-swipe="true" className="space-y-1">
      {insertionPoint(0)}
      {blocks.map((block, index) => (
        <div key={`${block.type}-${index}`} className="space-y-1">
          {activeIndex === index ? (
            <>
              {renderActive(block, index)}
              {block.type !== 'markdown' && blockControls(index)}
            </>
          ) : (
            <BlockShell
              active={false}
              onActivate={() => setActiveIndex(index)}
              label={t('editor.inline.blockEdit', { index: index + 1 })}
            >
              <BlockRenderer block={block} />
            </BlockShell>
          )}
          {insertionPoint(index + 1)}
        </div>
      ))}
      {blocks.length === 0 && (
        <div className="rounded-block border border-dashed border-border px-3 py-6 text-center text-sm text-ink-muted">
          {t('editor.inline.empty')}
        </div>
      )}
    </div>
  )
}
