import { syntaxTree } from '@codemirror/language'
import {
  type EditorState,
  Facet,
  type Range,
  StateEffect,
  StateField,
  type Transaction,
} from '@codemirror/state'
import { Decoration, type DecorationSet, EditorView, WidgetType } from '@codemirror/view'
import DOMPurify from 'dompurify'
import katex from 'katex'
import type { ContentBlock } from '../../api/types.ts'
import { MARKDOWN_SANITIZE_CONFIG, renderMarkdownHtml } from '../../blocks/markdownMath.ts'
import {
  isDiagramLang,
  isStructuredLang,
  parseStructuredFence,
  scanDocument,
  type Segment,
} from './documentModel.ts'

export type LiveDocumentKind = 'card' | 'note'

/** The React side of the editor: draws rich previews and opens dedicated editors. */
export interface LivePreviewHost {
  kind: LiveDocumentKind
  /** Renders a stored block into `dom`; returns the cleanup. */
  mountBlock: (dom: HTMLElement, block: ContentBlock) => () => void
  /** Renders an embedded card into `dom`; returns the cleanup. */
  mountEmbed: (dom: HTMLElement, target: string) => () => void
  /** Opens the dedicated editor for a structured block at `from..to`. */
  editStructured: (request: { from: number; to: number; block: ContentBlock }) => void
  labels: { edit: string }
}

export const livePreviewHost = Facet.define<LivePreviewHost, LivePreviewHost | null>({
  combine: (values) => values[0] ?? null,
})

/** Bumped when card data arrives, so embed previews redraw with real content. */
export const refreshEmbeds = StateEffect.define<null>()

class ReactBlockWidget extends WidgetType {
  private cleanup = new WeakMap<HTMLElement, () => void>()
  readonly block: ContentBlock
  readonly key: string
  readonly lineCount: number
  readonly editable: boolean

  constructor(block: ContentBlock, key: string, lineCount: number, editable: boolean) {
    super()
    this.block = block
    this.key = key
    this.lineCount = lineCount
    this.editable = editable
  }

  eq(other: ReactBlockWidget): boolean {
    return other.key === this.key && other.editable === this.editable
  }

  toDOM(view: EditorView): HTMLElement {
    const host = view.state.facet(livePreviewHost)
    const wrap = document.createElement('div')
    wrap.className = 'cm-rf-block'
    const body = document.createElement('div')
    body.className = 'cm-rf-block-body'
    wrap.appendChild(body)
    if (host) this.cleanup.set(wrap, host.mountBlock(body, this.block))
    if (this.editable && host) {
      const button = document.createElement('button')
      button.type = 'button'
      button.className = 'cm-rf-block-edit'
      button.textContent = host.labels.edit
      button.addEventListener('mousedown', (event) => event.preventDefault())
      button.addEventListener('click', (event) => {
        event.preventDefault()
        const range = widgetRange(view, wrap, this.lineCount)
        if (range) host.editStructured({ ...range, block: this.block })
      })
      wrap.appendChild(button)
    }
    wrap.addEventListener('mousedown', (event) => {
      if ((event.target as HTMLElement).closest('button, a, input')) return
      const range = widgetRange(view, wrap, this.lineCount)
      if (!range) return
      event.preventDefault()
      view.dispatch({ selection: { anchor: range.from } })
      view.focus()
    })
    return wrap
  }

  destroy(dom: HTMLElement): void {
    this.cleanup.get(dom)?.()
  }

  ignoreEvent(): boolean {
    return true
  }
}

class EmbedWidget extends WidgetType {
  private cleanup = new WeakMap<HTMLElement, () => void>()
  readonly target: string
  readonly version: number

  constructor(target: string, version: number) {
    super()
    this.target = target
    this.version = version
  }

  eq(other: EmbedWidget): boolean {
    return other.target === this.target && other.version === this.version
  }

  toDOM(view: EditorView): HTMLElement {
    const host = view.state.facet(livePreviewHost)
    const wrap = document.createElement('div')
    wrap.className = 'cm-rf-embed'
    if (host) this.cleanup.set(wrap, host.mountEmbed(wrap, this.target))
    wrap.addEventListener('mousedown', (event) => {
      if ((event.target as HTMLElement).closest('button, a, input')) return
      const range = widgetRange(view, wrap, 1)
      if (!range) return
      event.preventDefault()
      view.dispatch({ selection: { anchor: range.to } })
      view.focus()
    })
    return wrap
  }

  destroy(dom: HTMLElement): void {
    this.cleanup.get(dom)?.()
  }

  ignoreEvent(): boolean {
    return true
  }
}

class HtmlBlockWidget extends WidgetType {
  readonly source: string
  readonly lineCount: number

  constructor(source: string, lineCount: number) {
    super()
    this.source = source
    this.lineCount = lineCount
  }

  eq(other: HtmlBlockWidget): boolean {
    return other.source === this.source
  }

  toDOM(view: EditorView): HTMLElement {
    const wrap = document.createElement('div')
    wrap.className = 'cm-rf-html rf-prose'
    wrap.innerHTML = DOMPurify.sanitize(renderMarkdownHtml(this.source), MARKDOWN_SANITIZE_CONFIG)
    wrap.addEventListener('mousedown', (event) => {
      const range = widgetRange(view, wrap, this.lineCount)
      if (!range) return
      event.preventDefault()
      view.dispatch({ selection: { anchor: range.from } })
      view.focus()
    })
    return wrap
  }

  ignoreEvent(): boolean {
    return true
  }
}

class InlineMathWidget extends WidgetType {
  readonly latex: string

  constructor(latex: string) {
    super()
    this.latex = latex
  }

  eq(other: InlineMathWidget): boolean {
    return other.latex === this.latex
  }

  toDOM(): HTMLElement {
    const span = document.createElement('span')
    span.className = 'cm-rf-math-inline'
    span.innerHTML = katex.renderToString(this.latex, {
      displayMode: false,
      output: 'html',
      throwOnError: false,
      strict: false,
      trust: false,
    })
    return span
  }
}

class BulletWidget extends WidgetType {
  eq(): boolean {
    return true
  }

  toDOM(): HTMLElement {
    const span = document.createElement('span')
    span.className = 'cm-rf-bullet'
    span.textContent = '•'
    return span
  }
}

/** The document range a block widget stands for, found from its DOM position. */
function widgetRange(
  view: EditorView,
  dom: HTMLElement,
  lineCount: number,
): { from: number; to: number } | null {
  let pos: number
  try {
    pos = view.posAtDOM(dom)
  } catch {
    return null
  }
  const first = view.state.doc.lineAt(pos)
  const lastNumber = Math.min(view.state.doc.lines, first.number + lineCount - 1)
  return { from: first.from, to: view.state.doc.line(lastNumber).to }
}

/** Focus changes; the source only shows where the cursor is while editing. */
const setFocused = StateEffect.define<boolean>()

const focusedField = StateField.define<boolean>({
  create: () => false,
  update(value, tr) {
    for (const effect of tr.effects) if (effect.is(setFocused)) return effect.value
    return value
  },
})

function selectionTouches(state: EditorState, from: number, to: number): boolean {
  if (!state.field(focusedField, false)) return false
  return state.selection.ranges.some((range) => range.from <= to && range.to >= from)
}

function lineSpan(state: EditorState, segment: Segment): { from: number; to: number } {
  return {
    from: state.doc.line(segment.startLine + 1).from,
    to: state.doc.line(segment.endLine + 1).to,
  }
}

function blockForSegment(segment: Segment, kind: LiveDocumentKind): ContentBlock | null {
  switch (segment.kind) {
    case 'math':
      return { type: 'math', latex: segment.latex, display: true }
    case 'inlineMath':
      return { type: 'math', latex: segment.latex, display: false }
    case 'image':
      return kind === 'card'
        ? {
            type: 'image',
            resource_id: segment.resourceId,
            alt: segment.alt,
            caption: segment.caption,
          }
        : null
    case 'fence':
      if (isDiagramLang(segment.lang)) {
        return {
          type: 'diagram',
          syntax: segment.lang,
          source: segment.body,
          svg_cache: null,
          node_bindings: [],
        }
      }
      if (kind === 'card' && isStructuredLang(segment.lang)) {
        return parseStructuredFence(segment.lang, segment.body)
      }
      return null
    default:
      return null
  }
}

const INLINE_MATH_RE = /(?<![\\$])\$([^\s$](?:[^\n$]*?[^\s$])?)\$(?![\d$])/g
const HIDDEN = Decoration.replace({})
const BULLET = Decoration.replace({ widget: new BulletWidget() })

function buildDecorations(state: EditorState, embedVersion: number): DecorationSet {
  const host = state.facet(livePreviewHost)
  const kind = host?.kind ?? 'card'
  const ranges: Array<Range<Decoration>> = []
  const blocked: Array<{ from: number; to: number }> = []
  // Inside a block widget's lines (not merely overlapping: the document node
  // overlaps everything and must still be walked).
  const insideBlock = (from: number, to: number) =>
    blocked.some((range) => from >= range.from && to <= range.to)

  // 1. Whole-line blocks: math, diagrams, structured blocks, images, embeds.
  for (const segment of scanDocument(state.doc.toString(), { headings: kind === 'note' })) {
    if (segment.kind === 'text' || segment.kind === 'heading') continue
    const span = lineSpan(state, segment)
    if (segment.kind === 'fence') blocked.push(span)
    if (selectionTouches(state, span.from, span.to)) {
      if (segment.kind !== 'embed') {
        for (let line = segment.startLine; line <= segment.endLine; line += 1) {
          ranges.push(
            Decoration.line({ class: 'cm-rf-source' }).range(state.doc.line(line + 1).from),
          )
        }
      } else {
        // Show the `![[target]]` source as typed, brackets included.
        blocked.push(span)
      }
      continue
    }
    if (segment.kind === 'embed') {
      if (kind !== 'note') continue
      blocked.push(span)
      ranges.push(
        Decoration.replace({
          widget: new EmbedWidget(segment.target, embedVersion),
          block: true,
        }).range(span.from, span.to),
      )
      continue
    }
    const block = blockForSegment(segment, kind)
    if (!block) continue
    blocked.push(span)
    const editable =
      block.type === 'image_occlusion' ||
      block.type === 'interactive_pins' ||
      block.type === 'math' ||
      block.type === 'diagram'
    ranges.push(
      Decoration.replace({
        widget: new ReactBlockWidget(
          block,
          `${segment.kind}:${segment.raw}`,
          segment.endLine - segment.startLine + 1,
          editable && kind === 'card',
        ),
        block: true,
      }).range(span.from, span.to),
    )
  }

  // 2. Markdown syntax: styled always, markers hidden away from the cursor.
  const codeRanges: Array<{ from: number; to: number }> = []
  syntaxTree(state).iterate({
    enter(node) {
      if (insideBlock(node.from, node.to)) return false
      const name = node.name
      if (name === 'FencedCode' || name === 'CodeBlock') {
        codeRanges.push({ from: node.from, to: node.to })
        return false
      }
      if (/^ATXHeading[1-6]$/.test(name)) {
        const level = Number(name.slice(-1))
        ranges.push(
          Decoration.line({ class: `cm-rf-heading cm-rf-h${level}` }).range(
            state.doc.lineAt(node.from).from,
          ),
        )
        return
      }
      if (name === 'HeaderMark') {
        const line = state.doc.lineAt(node.from)
        if (!selectionTouches(state, line.from, line.to)) {
          const end = state.doc.sliceString(node.to, node.to + 1) === ' ' ? node.to + 1 : node.to
          ranges.push(HIDDEN.range(node.from, end))
        }
        return
      }
      if (name === 'InlineCode') codeRanges.push({ from: node.from, to: node.to })
      if (
        name === 'EmphasisMark' ||
        name === 'CodeMark' ||
        name === 'StrikethroughMark' ||
        name === 'LinkMark'
      ) {
        const parent = node.node.parent
        if (parent && parent.name !== 'FencedCode' && !selectionTouches(state, parent.from, parent.to)) {
          ranges.push(HIDDEN.range(node.from, node.to))
        }
        return
      }
      if (name === 'URL') {
        const parent = node.node.parent
        if (parent?.name === 'Link' && !selectionTouches(state, parent.from, parent.to)) {
          ranges.push(HIDDEN.range(node.from, node.to))
        }
        return
      }
      if (name === 'Link') {
        ranges.push(Decoration.mark({ class: 'cm-rf-link' }).range(node.from, node.to))
        return
      }
      if (name === 'ListMark') {
        const line = state.doc.lineAt(node.from)
        const mark = state.doc.sliceString(node.from, node.to)
        if (/^[-*+]$/.test(mark) && !selectionTouches(state, line.from, line.to)) {
          ranges.push(BULLET.range(node.from, node.to))
        }
        return
      }
      if (name === 'QuoteMark') {
        const line = state.doc.lineAt(node.from)
        ranges.push(Decoration.line({ class: 'cm-rf-quote' }).range(line.from))
        return
      }
      if (name === 'Table') {
        const first = state.doc.lineAt(node.from)
        const last = state.doc.lineAt(node.to)
        if (!selectionTouches(state, first.from, last.to)) {
          blocked.push({ from: first.from, to: last.to })
          ranges.push(
            Decoration.replace({
              widget: new HtmlBlockWidget(
                state.doc.sliceString(first.from, last.to),
                last.number - first.number + 1,
              ),
              block: true,
            }).range(first.from, last.to),
          )
        }
        return false
      }
    },
  })

  // 3. Inline `$math$` inside ordinary text.
  for (let number = 1; number <= state.doc.lines; number += 1) {
    const line = state.doc.line(number)
    if (!line.text.includes('$') || insideBlock(line.from, line.to)) continue
    for (const match of line.text.matchAll(INLINE_MATH_RE)) {
      const from = line.from + (match.index ?? 0)
      const to = from + match[0].length
      if (codeRanges.some((range) => from < range.to && to > range.from)) continue
      if (selectionTouches(state, from, to)) continue
      ranges.push(Decoration.replace({ widget: new InlineMathWidget(match[1]) }).range(from, to))
    }
  }

  // Replaced blocks own their lines; drop anything else that landed inside.
  const finalRanges = ranges.filter((range) => {
    const deco = range.value as Decoration & { spec: { block?: boolean } }
    if (deco.spec.block) return true
    return !blocked.some((span) => range.from >= span.from && range.to <= span.to && range.from < span.to)
  })
  return Decoration.set(finalRanges, true)
}

interface PreviewState {
  version: number
  decorations: DecorationSet
}

function needsRebuild(tr: Transaction): boolean {
  return (
    tr.docChanged ||
    Boolean(tr.selection) ||
    syntaxTree(tr.state) !== syntaxTree(tr.startState) ||
    tr.effects.some((effect) => effect.is(refreshEmbeds) || effect.is(setFocused)) ||
    tr.state.facet(livePreviewHost) !== tr.startState.facet(livePreviewHost)
  )
}

/**
 * Obsidian-style live preview: rendered everywhere except where the cursor is,
 * where the Markdown source shows. Block widgets live in a state field because
 * only directly provided decorations may replace line breaks.
 */
export const livePreviewDecorations = StateField.define<PreviewState>({
  create(state) {
    return { version: 0, decorations: buildDecorations(state, 0) }
  },
  update(value, tr) {
    if (!needsRebuild(tr)) return value
    const version = tr.effects.some((effect) => effect.is(refreshEmbeds))
      ? value.version + 1
      : value.version
    return { version, decorations: buildDecorations(tr.state, version) }
  },
  provide: (field) => EditorView.decorations.from(field, (value) => value.decorations),
})

/**
 * The live preview: the decoration field plus focus tracking, so an editor
 * that is not being typed in renders everything, even the cursor's line.
 */
export const livePreviewField = [
  focusedField,
  EditorView.focusChangeEffect.of((_state, focusing) => setFocused.of(focusing)),
  livePreviewDecorations,
]

/** For tests: mark a state as focused, as CodeMirror does on focus. */
export const livePreviewFocus = setFocused
