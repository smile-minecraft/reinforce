import { Check } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type { ContentBlock, DiagramSyntax } from '../api/types.ts'
import { DiagramBlock } from '../blocks/DiagramBlock.tsx'
import { ImageBlock } from '../blocks/ImageBlock.tsx'
import { MathBlock } from '../blocks/MathBlock.tsx'
import { EditIconButton, EditTextField, FloatingToolbar } from './InlineControls.tsx'

function DoneButton({ onDone }: { onDone: () => void }) {
  const { t } = useTranslation()
  return (
    <>
      <span className="text-xs font-medium text-accent">{t('editor.inline.badge')}</span>
      <EditIconButton label={t('editor.inline.done')} onClick={onDone}>
        <Check className="h-4 w-4" />
      </EditIconButton>
    </>
  )
}

export function InlineMathEditor({
  block,
  onChange,
  onDone,
}: {
  block: Extract<ContentBlock, { type: 'math' }>
  onChange: (next: Extract<ContentBlock, { type: 'math' }>) => void
  onDone: () => void
}) {
  const { t } = useTranslation()
  return (
    <div className="rounded-block border border-accent bg-surface p-3">
      <FloatingToolbar>
        <DoneButton onDone={onDone} />
      </FloatingToolbar>
      <div className="grid gap-2 sm:grid-cols-[1fr_auto]">
        <label className="block min-w-0 space-y-1 text-xs text-ink-muted">
          <span>{t('editor.inline.latex')}</span>
          <textarea
            aria-label={t('editor.inline.latex')}
            rows={2}
            value={block.latex}
            onChange={(event) => onChange({ ...block, latex: event.target.value })}
            className="rf-inline-input w-full rounded-block border border-border bg-canvas px-2.5 py-2 font-mono text-sm text-ink"
          />
        </label>
        <label className="inline-flex min-h-11 items-end gap-2 pb-2 text-xs text-ink">
          <input
            type="checkbox"
            checked={block.display}
            onChange={(event) => onChange({ ...block, display: event.target.checked })}
            className="h-4 w-4 accent-accent"
          />
          {t('editor.inline.displayMath')}
        </label>
      </div>
      <div className="mt-2 rounded-block border border-border bg-subtle/40 p-2">
        <MathBlock latex={block.latex} display={block.display} />
      </div>
    </div>
  )
}

export function InlineDiagramEditor({
  block,
  onChange,
  onDone,
}: {
  block: Extract<ContentBlock, { type: 'diagram' }>
  onChange: (next: Extract<ContentBlock, { type: 'diagram' }>) => void
  onDone: () => void
}) {
  const { t } = useTranslation()
  return (
    <div className="rounded-block border border-accent bg-surface p-3">
      <FloatingToolbar>
        <DoneButton onDone={onDone} />
      </FloatingToolbar>
      <div className="grid gap-2 sm:grid-cols-[auto_1fr]">
        <label className="block space-y-1 text-xs text-ink-muted">
          <span>{t('editor.inline.syntax')}</span>
          <select
            aria-label={t('editor.inline.syntax')}
            value={block.syntax}
            onChange={(event) =>
              onChange({ ...block, syntax: event.target.value as DiagramSyntax, svg_cache: null })
            }
            className="rf-inline-input min-h-11 rounded-block border border-border bg-canvas px-2 text-sm text-ink"
          >
            <option value="mermaid">mermaid</option>
            <option value="tikz">tikz</option>
            <option value="svg">svg</option>
          </select>
        </label>
        <label className="block min-w-0 space-y-1 text-xs text-ink-muted">
          <span>{t('editor.inline.diagramSource')}</span>
          <textarea
            aria-label={t('editor.inline.diagramSource')}
            rows={3}
            value={block.source}
            onChange={(event) => onChange({ ...block, source: event.target.value, svg_cache: null })}
            className="rf-inline-input w-full rounded-block border border-border bg-canvas px-2.5 py-2 font-mono text-xs text-ink"
          />
        </label>
      </div>
      <div className="mt-2">
        <DiagramBlock
          source={block.source}
          syntax={block.syntax}
          svgCache={null}
          nodeBindings={block.node_bindings}
        />
      </div>
    </div>
  )
}

export function InlineImageEditor({
  block,
  onChange,
  onDone,
}: {
  block: Extract<ContentBlock, { type: 'image' }>
  onChange: (next: Extract<ContentBlock, { type: 'image' }>) => void
  onDone: () => void
}) {
  const { t } = useTranslation()
  return (
    <div className="rounded-block border border-accent bg-surface p-3">
      <FloatingToolbar>
        <DoneButton onDone={onDone} />
      </FloatingToolbar>
      <div className="grid gap-2 sm:grid-cols-2">
        <EditTextField
          label={t('editor.inline.caption')}
          value={block.caption ?? ''}
          onChange={(value) => onChange({ ...block, caption: value || null })}
        />
        <EditTextField
          label={t('editor.inline.alt')}
          value={block.alt ?? ''}
          onChange={(value) => onChange({ ...block, alt: value })}
        />
      </div>
      <div className="mt-2">
        <ImageBlock
          resourceId={block.resource_id}
          alt={block.alt ?? ''}
          caption={block.caption ?? null}
        />
      </div>
    </div>
  )
}
