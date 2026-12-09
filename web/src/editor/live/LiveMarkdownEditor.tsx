import { autocompletion, completionKeymap, startCompletion } from '@codemirror/autocomplete'
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands'
import { markdown, markdownKeymap, markdownLanguage } from '@codemirror/lang-markdown'
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language'
import { EditorState } from '@codemirror/state'
import { EditorView, keymap, placeholder } from '@codemirror/view'
import { tags } from '@lezer/highlight'
import {
  Heading2,
  Link2,
  List,
  ListOrdered,
  Network,
  Sigma,
  Table,
  Upload,
  X,
} from 'lucide-react'
import { useEffect, useId, useRef, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { useTranslation } from 'react-i18next'
import type { ContentBlock } from '../../api/types.ts'
import { BlockRenderer } from '../../blocks/BlockRenderer.tsx'
import { InlineOcclusionEditor } from '../InlineOcclusionEditor.tsx'
import { InlinePinsEditor } from '../InlinePinsEditor.tsx'
import { InlineDiagramEditor, InlineImageEditor, InlineMathEditor } from '../InlineSourceEditors.tsx'
import { InlineUploadEditor } from '../InlineUploadEditor.tsx'
import { UploadTargetsMenu } from '../InlineUploadMenu.tsx'
import type { UploadTarget } from '../uploadModel.ts'
import { useCanUpload } from '../useCanUpload.ts'
import { cardCompletionSource, type CardCandidate } from './cardCompletion.ts'
import { blockToMarkdown } from './documentModel.ts'
import { livePreviewField, livePreviewHost, type LiveDocumentKind, type LivePreviewHost } from './livePreview.ts'

interface Mounted {
  id: number
  dom: HTMLElement
  content: { type: 'block'; block: ContentBlock } | { type: 'embed'; target: string }
}

/** A dedicated editor open over the document; `from..to` is replaced on done. */
type StructuredEdit =
  | { mode: 'replace'; from: number; to: number; block: ContentBlock }
  | { mode: 'insert'; block: ContentBlock }
  | { mode: 'upload'; target: UploadTarget }

const highlight = HighlightStyle.define([
  { tag: tags.strong, fontWeight: '600' },
  { tag: tags.emphasis, fontStyle: 'italic' },
  { tag: tags.strikethrough, textDecoration: 'line-through' },
  { tag: tags.link, color: 'var(--rf-accent)' },
  { tag: tags.url, color: 'var(--rf-ink-muted)' },
  { tag: tags.monospace, fontFamily: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace' },
  { tag: tags.processingInstruction, color: 'var(--rf-ink-muted)' },
  { tag: tags.meta, color: 'var(--rf-ink-muted)' },
  { tag: tags.quote, color: 'var(--rf-ink-muted)' },
])

/** Puts `text` on its own paragraph at the cursor and selects `select` inside it. */
function insertParagraph(view: EditorView, text: string, selectFrom?: number, selectTo?: number) {
  const { state } = view
  const head = state.selection.main.head
  const line = state.doc.lineAt(head)
  const atEmptyLine = line.text.trim() === ''
  const from = atEmptyLine ? line.from : line.to
  const to = line.to
  const before = from === 0 ? '' : atEmptyLine ? (state.doc.lineAt(from - 1).text.trim() ? '\n' : '') : '\n\n'
  const nextLine = line.number < state.doc.lines ? state.doc.line(line.number + 1) : null
  const after = nextLine && nextLine.text.trim() !== '' ? '\n\n' : nextLine ? '\n' : ''
  const insert = `${before}${text}${after}`
  const start = from + before.length
  view.dispatch({
    changes: { from, to, insert },
    selection:
      selectFrom === undefined
        ? { anchor: start + text.length }
        : { anchor: start + selectFrom, head: start + (selectTo ?? selectFrom) },
    scrollIntoView: true,
    userEvent: 'input',
  })
  view.focus()
}

function prefixLine(view: EditorView, prefix: string) {
  const line = view.state.doc.lineAt(view.state.selection.main.head)
  const stripped = line.text.replace(/^(#{1,6}\s+|[-*+]\s+|\d+\.\s+)/, '')
  view.dispatch({
    changes: { from: line.from, to: line.to, insert: `${prefix}${stripped}` },
    selection: { anchor: line.from + prefix.length + stripped.length },
    userEvent: 'input',
  })
  view.focus()
}

export interface LiveMarkdownEditorProps {
  kind: LiveDocumentKind
  /** Markdown the editor opens with; remount (change `key`) to load another. */
  initialValue: string
  onChange: (markdown: string) => void
  label: string
  placeholderText?: string
  /** Cards `[[` can embed; notes only. */
  cards?: CardCandidate[]
  onCreateCard?: (title: string) => Promise<CardCandidate | null>
  /** Draws an `![[target]]` embed; notes only. */
  renderEmbed?: (target: string) => ReactNode
}

/**
 * Obsidian-style live preview Markdown editor. The CodeMirror view owns the
 * text; rich previews (blocks, embeds) are React portals into the widget DOM
 * that CodeMirror creates, so they keep the app's providers and theme.
 */
export function LiveMarkdownEditor({
  kind,
  initialValue,
  onChange,
  label,
  placeholderText,
  cards = [],
  onCreateCard,
  renderEmbed,
}: LiveMarkdownEditorProps) {
  const { t } = useTranslation()
  const labelId = useId()
  const parentRef = useRef<HTMLDivElement | null>(null)
  const viewRef = useRef<EditorView | null>(null)
  const [mounts, setMounts] = useState<Mounted[]>([])
  const [structured, setStructured] = useState<StructuredEdit | null>(null)
  const [uploadMenu, setUploadMenu] = useState(false)
  const canUpload = useCanUpload()

  // Callbacks and data CodeMirror reads lazily; refs keep the view stable.
  const latest = useRef({ onChange, cards, onCreateCard, t })
  useEffect(() => {
    latest.current = { onChange, cards, onCreateCard, t }
  })
  // What the view is built from; later prop changes need a remount (`key`).
  const [config] = useState(() => ({ kind, initialValue, placeholderText: placeholderText ?? '', labelId }))

  useEffect(() => {
    const parent = parentRef.current
    if (!parent) return
    const { kind, initialValue, placeholderText, labelId } = config
    let nextId = 0
    const mount = (dom: HTMLElement, content: Mounted['content']) => {
      nextId += 1
      const id = nextId
      setMounts((current) => [...current, { id, dom, content }])
      return () => setMounts((current) => current.filter((item) => item.id !== id))
    }
    const host: LivePreviewHost = {
      kind,
      mountBlock: (dom, block) => mount(dom, { type: 'block', block }),
      mountEmbed: (dom, target) => mount(dom, { type: 'embed', target }),
      editStructured: ({ from, to, block }) => setStructured({ mode: 'replace', from, to, block }),
      labels: {
        get edit() {
          return latest.current.t('editor.live.editBlock')
        },
      },
    }
    const completion =
      kind === 'note'
        ? [
            autocompletion({
              override: [
                cardCompletionSource({
                  cards: () => latest.current.cards,
                  createLabel: (title) => latest.current.t('editor.live.createCard', { title }),
                  onCreate: (title) =>
                    latest.current.onCreateCard?.(title) ?? Promise.resolve(null),
                }),
              ],
              icons: false,
            }),
          ]
        : []
    const view = new EditorView({
      parent,
      state: EditorState.create({
        doc: initialValue,
        extensions: [
          history(),
          markdown({ base: markdownLanguage }),
          syntaxHighlighting(highlight),
          EditorView.lineWrapping,
          // The default theme sets the completion list in a monospace font.
          EditorView.theme({
            '.cm-tooltip.cm-tooltip-autocomplete > ul': { fontFamily: 'inherit' },
            '.cm-tooltip.cm-tooltip-autocomplete > ul > li': { minHeight: '2.75rem' },
          }),
          EditorView.contentAttributes.of({
            'aria-labelledby': labelId,
            'aria-multiline': 'true',
            spellcheck: 'true',
          }),
          placeholder(placeholderText),
          livePreviewHost.of(host),
          livePreviewField,
          ...completion,
          keymap.of([
            ...completionKeymap,
            ...markdownKeymap,
            ...historyKeymap,
            ...defaultKeymap,
            indentWithTab,
          ]),
          EditorView.updateListener.of((update) => {
            if (update.docChanged) latest.current.onChange(update.state.doc.toString())
          }),
        ],
      }),
    })
    viewRef.current = view
    return () => {
      view.destroy()
      viewRef.current = null
      setMounts([])
    }
  }, [config])

  function withView(run: (view: EditorView) => void) {
    const view = viewRef.current
    if (view) run(view)
  }

  function finishStructured(block: ContentBlock | null) {
    const edit = structured
    setStructured(null)
    if (!edit || !block) return
    withView((view) => {
      const text = blockToMarkdown(block)
      if (edit.mode === 'replace') {
        view.dispatch({
          changes: { from: edit.from, to: edit.to, insert: text },
          selection: { anchor: edit.from + text.length },
          userEvent: 'input',
        })
        view.focus()
      } else {
        insertParagraph(view, text)
      }
    })
  }

  const toolButton =
    'inline-flex h-11 min-w-11 shrink-0 items-center justify-center gap-1.5 rounded-control px-2.5 text-sm text-ink-muted transition-colors hover:bg-subtle hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent'

  return (
    <div className="rf-live-editor" data-no-swipe="true">
      <span id={labelId} className="sr-only">
        {label}
      </span>
      <div
        role="toolbar"
        aria-label={t('editor.live.toolbar')}
        className="rf-live-toolbar sticky top-0 z-20 -mx-1 flex flex-wrap items-center gap-0.5 border-b border-border bg-canvas/95 px-1 py-1 backdrop-blur"
      >
        <button type="button" className={toolButton} title={t('editor.live.heading')} aria-label={t('editor.live.heading')} onClick={() => withView((view) => prefixLine(view, '## '))}>
          <Heading2 className="h-4 w-4" />
        </button>
        <button type="button" className={toolButton} title={t('editor.live.bulletList')} aria-label={t('editor.live.bulletList')} onClick={() => withView((view) => prefixLine(view, '- '))}>
          <List className="h-4 w-4" />
        </button>
        <button type="button" className={toolButton} title={t('editor.live.numberedList')} aria-label={t('editor.live.numberedList')} onClick={() => withView((view) => prefixLine(view, '1. '))}>
          <ListOrdered className="h-4 w-4" />
        </button>
        <button
          type="button"
          className={toolButton}
          title={t('editor.live.table')}
          aria-label={t('editor.live.table')}
          onClick={() =>
            withView((view) => {
              const head = t('editor.live.tableColumn')
              insertParagraph(view, `| ${head} 1 | ${head} 2 |\n| --- | --- |\n|  |  |`, 2, 2 + head.length + 2)
            })
          }
        >
          <Table className="h-4 w-4" />
        </button>
        <button
          type="button"
          className={toolButton}
          title={t('editor.live.math')}
          aria-label={t('editor.live.math')}
          onClick={() =>
            kind === 'card'
              ? setStructured({ mode: 'insert', block: { type: 'math', latex: '', display: true } })
              : withView((view) => insertParagraph(view, '$$\n\n$$', 3))
          }
        >
          <Sigma className="h-4 w-4" />
        </button>
        <span aria-hidden className="mx-1 h-6 w-px bg-border" />
        {kind === 'card' && (
          <>
            <button
              type="button"
              className={toolButton}
              title={t('editor.live.diagram')}
              aria-label={t('editor.live.diagram')}
              onClick={() =>
                setStructured({
                  mode: 'insert',
                  block: { type: 'diagram', syntax: 'mermaid', source: '', svg_cache: null, node_bindings: [] },
                })
              }
            >
              <Network className="h-4 w-4" />
            </button>
            <div className="relative">
              <button
                type="button"
                className={toolButton}
                aria-label={t('editor.live.image')}
                title={t('editor.live.image')}
                aria-expanded={uploadMenu}
                aria-haspopup="menu"
                onClick={() => setUploadMenu((open) => !open)}
              >
                <Upload className="h-4 w-4" />
                <span className="hidden sm:inline">{t('editor.live.image')}</span>
              </button>
              {uploadMenu && (
                <div role="menu" className="absolute left-0 top-12 z-40 flex w-max max-w-[calc(100vw-2rem)] flex-wrap gap-1 rounded-control border border-border bg-surface p-2 shadow-lg">
                  <UploadTargetsMenu
                    canUpload={canUpload}
                    onPick={(target) => {
                      setUploadMenu(false)
                      setStructured({ mode: 'upload', target })
                    }}
                  />
                </div>
              )}
            </div>
          </>
        )}
        {kind === 'note' && (
          <button
            type="button"
            className={toolButton}
            aria-label={t('editor.live.embedCard')}
            title={t('editor.live.embedCard')}
            onClick={() =>
              withView((view) => {
                insertParagraph(view, '![[]]', 3)
                startCompletion(view)
              })
            }
          >
            <Link2 className="h-4 w-4" />
            <span className="hidden whitespace-nowrap sm:inline">{t('editor.live.embedCard')}</span>
          </button>
        )}
      </div>

      <div ref={parentRef} className="rf-live-surface" />

      {mounts.map((item) =>
        createPortal(
          item.content.type === 'block' ? (
            <BlockRenderer block={item.content.block} />
          ) : (
            (renderEmbed?.(item.content.target) ?? null)
          ),
          item.dom,
          `m-${item.id}`,
        ),
      )}

      {structured && (
        <StructuredDialog
          title={
            structured.mode === 'upload'
              ? t('editor.live.uploadTitle')
              : t('editor.live.blockTitle')
          }
          onCancel={() => setStructured(null)}
        >
          {structured.mode === 'upload' ? (
            <InlineUploadEditor
              target={structured.target}
              canUpload={canUpload}
              onInsert={(block) => finishStructured(block)}
              onCancel={() => setStructured(null)}
            />
          ) : (
            <StructuredBlockEditor
              initial={structured.block}
              onDone={(block) => finishStructured(block)}
            />
          )}
        </StructuredDialog>
      )}
    </div>
  )
}

function StructuredBlockEditor({
  initial,
  onDone,
}: {
  initial: ContentBlock
  onDone: (block: ContentBlock) => void
}) {
  const [block, setBlock] = useState<ContentBlock>(initial)
  switch (block.type) {
    case 'math':
      return <InlineMathEditor block={block} onChange={setBlock} onDone={() => onDone(block)} />
    case 'diagram':
      return <InlineDiagramEditor block={block} onChange={setBlock} onDone={() => onDone(block)} />
    case 'image':
      return <InlineImageEditor block={block} onChange={setBlock} onDone={() => onDone(block)} />
    case 'interactive_pins':
      return <InlinePinsEditor block={block} onChange={setBlock} onDone={() => onDone(block)} />
    case 'image_occlusion':
      return <InlineOcclusionEditor block={block} onChange={setBlock} onDone={() => onDone(block)} />
    case 'markdown':
      return null
  }
}

function StructuredDialog({
  title,
  onCancel,
  children,
}: {
  title: string
  onCancel: () => void
  children: ReactNode
}) {
  const { t } = useTranslation()
  const headingId = useId()
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === 'Escape') onCancel()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onCancel])
  return (
    <div
      className="fixed inset-0 z-50 flex items-end justify-center sm:items-center sm:p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby={headingId}
      data-no-swipe="true"
    >
      <button type="button" aria-label={t('common.close')} onClick={onCancel} className="rf-scrim fixed inset-0" />
      <div className="relative z-10 flex max-h-[92dvh] w-full max-w-2xl flex-col rounded-t-block border border-border bg-surface shadow-2xl sm:rounded-block">
        <div className="flex items-center justify-between gap-3 px-5 pt-4">
          <h2 id={headingId} className="text-base font-semibold text-ink">
            {title}
          </h2>
          <button type="button" onClick={onCancel} aria-label={t('common.close')} className="rf-icon-btn h-11 w-11 shrink-0">
            <X className="h-5 w-5" />
          </button>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto px-5 pb-5 pt-3">{children}</div>
      </div>
    </div>
  )
}
