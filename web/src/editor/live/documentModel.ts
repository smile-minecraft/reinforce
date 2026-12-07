/**
 * The live editor's data flow:
 *
 *   KnowledgeCard.blocks (blocks_json) ── blocksToMarkdown ──▶ Markdown ──▶ CodeMirror doc
 *   CodeMirror doc ──▶ Markdown ── markdownToBlocks ──▶ ContentBlock[]
 *
 *   Note.outline ── outlineToMarkdown ──▶ Markdown (headings = sections, ![[card]] = card_ref)
 *   Markdown ── markdownToOutline ──▶ OutlineNode[]
 *
 * One line scanner (`scanDocument`) drives both the conversion and the live
 * preview, so what the editor draws as a structured block is exactly what is
 * saved as one. Everything here is pure and has no browser dependency.
 *
 * The existing `markdownBlocks.ts` splits the text *inside* one markdown block
 * into paragraphs, lists and tables for the old block editor; this module sits
 * one level up and maps whole documents to the stored block list.
 */
import type { ContentBlock, DiagramSyntax, OutlineNode } from '../../api/types.ts'

export type SegmentKind =
  | 'text'
  | 'heading'
  | 'fence'
  | 'math'
  | 'inlineMath'
  | 'image'
  | 'embed'

interface SegmentBase {
  /** First and last line of the segment, 0-based and inclusive. */
  startLine: number
  endLine: number
  raw: string
}

export type Segment =
  | (SegmentBase & { kind: 'text' })
  | (SegmentBase & { kind: 'heading'; level: number; text: string })
  | (SegmentBase & { kind: 'fence'; lang: string; body: string })
  | (SegmentBase & { kind: 'math'; latex: string })
  | (SegmentBase & { kind: 'inlineMath'; latex: string })
  | (SegmentBase & { kind: 'image'; resourceId: string; alt: string; caption: string | null })
  | (SegmentBase & { kind: 'embed'; target: string })

export type DocIssueCode =
  | 'invalid_structured'
  | 'unresolved_embed'
  | 'text_outside_section'
  | 'text_after_embed'

export interface DocIssue {
  /** 0-based line where the problem starts. */
  line: number
  code: DocIssueCode
  detail?: string
}

export const DIAGRAM_LANGS: readonly DiagramSyntax[] = ['mermaid', 'tikz', 'svg']
export const OCCLUSION_LANG = 'reinforce-occlusion'
export const PINS_LANG = 'reinforce-pins'

const FENCE_OPEN_RE = /^[ ]{0,3}(`{3,}|~{3,})[ \t]*([^\s`~]*)[^`]*$/
const HEADING_RE = /^(#{1,6})[ \t]+(.*?)[ \t]*#*[ \t]*$/
const EMBED_RE = /^[ \t]*!\[\[([^\]\n]+)\]\][ \t]*$/
const IMAGE_RE = /^[ \t]*!\[([^\]\n]*)\]\(resource:([^\s)"]+)(?:[ \t]+"((?:[^"\\]|\\.)*)")?\)[ \t]*$/
const INLINE_MATH_RE = /^[ \t]*\$([^\s$](?:[^\n$]*[^\s$])?)\$[ \t]*$/
const ONE_LINE_DISPLAY_RE = /^[ \t]*\$\$([^\n$]+?)\$\$[ \t]*$/
const DISPLAY_FENCE_RE = /^[ \t]*\$\$[ \t]*$/

export function splitLines(src: string): string[] {
  return src.replace(/\r\n?/g, '\n').split('\n')
}

function isBlank(line: string | undefined): boolean {
  return line === undefined || line.trim() === ''
}

/** A line that stands alone as its own paragraph. */
function standsAlone(lines: string[], index: number): boolean {
  return isBlank(lines[index - 1]) && isBlank(lines[index + 1])
}

/**
 * Splits a document into the segments the editor treats specially. Lines that
 * belong to none of them collect into `text` segments, blank lines included.
 * With `headings: false` (knowledge cards) a heading is ordinary text.
 */
export function scanDocument(src: string, options: { headings: boolean }): Segment[] {
  const lines = splitLines(src)
  const segments: Segment[] = []
  let textStart = -1

  function flushText(end: number) {
    if (textStart < 0) return
    segments.push({
      kind: 'text',
      startLine: textStart,
      endLine: end,
      raw: lines.slice(textStart, end + 1).join('\n'),
    })
    textStart = -1
  }

  function push(segment: Segment) {
    flushText(segment.startLine - 1)
    segments.push(segment)
  }

  let index = 0
  while (index < lines.length) {
    const line = lines[index]

    const fence = FENCE_OPEN_RE.exec(line)
    if (fence) {
      const marker = fence[1]
      let close = index + 1
      while (close < lines.length) {
        const candidate = lines[close].trim()
        if (
          candidate.length >= marker.length &&
          candidate[0] === marker[0] &&
          /^(`+|~+)$/.test(candidate)
        ) {
          break
        }
        close += 1
      }
      if (close < lines.length) {
        push({
          kind: 'fence',
          startLine: index,
          endLine: close,
          raw: lines.slice(index, close + 1).join('\n'),
          lang: fence[2].toLowerCase(),
          body: lines.slice(index + 1, close).join('\n'),
        })
        index = close + 1
        continue
      }
      // An unclosed fence is still being typed: keep it as text.
    }

    const paragraphStart = isBlank(lines[index - 1]) || textStart < 0
    if (paragraphStart && DISPLAY_FENCE_RE.test(line)) {
      let close = index + 1
      while (close < lines.length && !DISPLAY_FENCE_RE.test(lines[close])) close += 1
      if (close < lines.length) {
        push({
          kind: 'math',
          startLine: index,
          endLine: close,
          raw: lines.slice(index, close + 1).join('\n'),
          latex: lines.slice(index + 1, close).join('\n'),
        })
        index = close + 1
        continue
      }
    }

    const oneLine = ONE_LINE_DISPLAY_RE.exec(line)
    if (oneLine && standsAlone(lines, index)) {
      push({ kind: 'math', startLine: index, endLine: index, raw: line, latex: oneLine[1] })
      index += 1
      continue
    }

    const inline = INLINE_MATH_RE.exec(line)
    if (inline && standsAlone(lines, index)) {
      push({ kind: 'inlineMath', startLine: index, endLine: index, raw: line, latex: inline[1] })
      index += 1
      continue
    }

    const embed = EMBED_RE.exec(line)
    if (embed) {
      push({ kind: 'embed', startLine: index, endLine: index, raw: line, target: embed[1].trim() })
      index += 1
      continue
    }

    const image = IMAGE_RE.exec(line)
    if (image && standsAlone(lines, index)) {
      push({
        kind: 'image',
        startLine: index,
        endLine: index,
        raw: line,
        alt: image[1],
        resourceId: image[2],
        caption: image[3] === undefined ? null : image[3].replace(/\\(.)/g, '$1'),
      })
      index += 1
      continue
    }

    if (options.headings) {
      const heading = HEADING_RE.exec(line)
      if (heading) {
        push({
          kind: 'heading',
          startLine: index,
          endLine: index,
          raw: line,
          level: heading[1].length,
          text: heading[2].trim(),
        })
        index += 1
        continue
      }
    }

    if (textStart < 0) textStart = index
    index += 1
  }
  flushText(lines.length - 1)
  return segments
}

/** Drops blank lines at both ends while keeping the text in between exactly. */
export function trimBlankLines(text: string): string {
  return text.replace(/^(?:[ \t]*\n)+/, '').replace(/(?:\n[ \t]*)+$/, '').replace(/^[ \t]+$/, '')
}

function longestRun(text: string, char: '`' | '~'): number {
  let longest = 0
  let current = 0
  for (const c of text) {
    current = c === char ? current + 1 : 0
    longest = Math.max(longest, current)
  }
  return longest
}

export function fenced(lang: string, body: string): string {
  const marker = '`'.repeat(Math.max(3, longestRun(body, '`') + 1))
  return `${marker}${lang}\n${body}\n${marker}`
}

function escapeCaption(caption: string): string {
  return caption.replace(/["\\]/g, '\\$&')
}

/** One stored block as Markdown; structured blocks become fenced JSON. */
export function blockToMarkdown(block: ContentBlock): string {
  switch (block.type) {
    case 'markdown':
      return trimBlankLines(block.text)
    case 'math':
      return block.display ? `$$\n${block.latex}\n$$` : `$${block.latex}$`
    case 'diagram':
      return fenced(block.syntax, block.source)
    case 'image': {
      const caption = block.caption ? ` "${escapeCaption(block.caption)}"` : ''
      return `![${(block.alt ?? '').replace(/[[\]]/g, '')}](resource:${block.resource_id}${caption})`
    }
    case 'image_occlusion':
      return fenced(
        OCCLUSION_LANG,
        JSON.stringify({ resource_id: block.resource_id, masks: block.masks }, null, 2),
      )
    case 'interactive_pins':
      return fenced(
        PINS_LANG,
        JSON.stringify(
          {
            resource_id: block.resource_id,
            overlay_resource_id: block.overlay_resource_id,
            pins: block.pins,
          },
          null,
          2,
        ),
      )
  }
}

export function blocksToMarkdown(blocks: ContentBlock[]): string {
  return blocks
    .map(blockToMarkdown)
    .filter((text) => text.length > 0)
    .join('\n\n')
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/** Parses a structured fence body; `null` means it is not valid JSON of that shape. */
export function parseStructuredFence(lang: string, body: string): ContentBlock | null {
  let parsed: unknown
  try {
    parsed = JSON.parse(body)
  } catch {
    return null
  }
  if (!isRecord(parsed) || typeof parsed.resource_id !== 'string') return null
  if (lang === OCCLUSION_LANG) {
    if (!Array.isArray(parsed.masks)) return null
    return {
      type: 'image_occlusion',
      resource_id: parsed.resource_id,
      masks: parsed.masks as Extract<ContentBlock, { type: 'image_occlusion' }>['masks'],
    }
  }
  if (lang === PINS_LANG) {
    if (!Array.isArray(parsed.pins)) return null
    const overlay = parsed.overlay_resource_id
    return {
      type: 'interactive_pins',
      resource_id: parsed.resource_id,
      overlay_resource_id: typeof overlay === 'string' ? overlay : null,
      pins: parsed.pins as Extract<ContentBlock, { type: 'interactive_pins' }>['pins'],
    }
  }
  return null
}

export function isStructuredLang(lang: string): boolean {
  return lang === OCCLUSION_LANG || lang === PINS_LANG
}

export function isDiagramLang(lang: string): lang is DiagramSyntax {
  return (DIAGRAM_LANGS as readonly string[]).includes(lang)
}

/**
 * Turns a knowledge card's Markdown back into stored blocks. `previous` lets a
 * diagram keep the node bindings and render cache it had, which Markdown
 * cannot carry; the cache survives only while the source is unchanged.
 */
export function markdownToBlocks(
  src: string,
  previous: ContentBlock[] = [],
): { blocks: ContentBlock[]; issues: DocIssue[] } {
  const blocks: ContentBlock[] = []
  const issues: DocIssue[] = []
  const previousDiagrams = previous.filter(
    (block): block is Extract<ContentBlock, { type: 'diagram' }> => block.type === 'diagram',
  )
  let diagramIndex = 0
  let pendingText: string[] = []

  function pushText(text: string) {
    const trimmed = trimBlankLines(text)
    if (trimmed) pendingText.push(trimmed)
  }

  function flushText() {
    if (pendingText.length === 0) return
    blocks.push({ type: 'markdown', text: pendingText.join('\n\n') })
    pendingText = []
  }

  for (const segment of scanDocument(src, { headings: false })) {
    switch (segment.kind) {
      case 'fence': {
        if (isDiagramLang(segment.lang)) {
          flushText()
          const before = previousDiagrams[diagramIndex]
          diagramIndex += 1
          blocks.push({
            type: 'diagram',
            syntax: segment.lang,
            source: segment.body,
            svg_cache:
              before && before.source === segment.body && before.syntax === segment.lang
                ? before.svg_cache
                : null,
            node_bindings: before ? structuredClone(before.node_bindings) : [],
          })
        } else if (isStructuredLang(segment.lang)) {
          const block = parseStructuredFence(segment.lang, segment.body)
          if (!block) {
            issues.push({ line: segment.startLine, code: 'invalid_structured', detail: segment.lang })
            pushText(segment.raw)
          } else {
            flushText()
            blocks.push(block)
          }
        } else {
          pushText(segment.raw)
        }
        break
      }
      case 'math':
        flushText()
        blocks.push({ type: 'math', latex: segment.latex, display: true })
        break
      case 'inlineMath':
        flushText()
        blocks.push({ type: 'math', latex: segment.latex, display: false })
        break
      case 'image':
        flushText()
        blocks.push({
          type: 'image',
          resource_id: segment.resourceId,
          ...(segment.alt ? { alt: segment.alt } : {}),
          caption: segment.caption,
        })
        break
      default:
        pushText(segment.raw)
    }
  }
  flushText()
  return { blocks, issues }
}

/**
 * Writes a note outline as Markdown: a section is a heading one level deeper
 * than its parent, its intro follows as text, and each card reference is an
 * `![[target]]` line. `embedTarget` names the card (its title when unique).
 */
export function outlineToMarkdown(
  outline: OutlineNode[],
  embedTarget: (cardId: string) => string,
): string {
  const parts: string[] = []
  function walk(nodes: OutlineNode[], depth: number) {
    for (const node of nodes) {
      if (node.type === 'card_ref') {
        parts.push(`![[${embedTarget(node.card_id)}]]`)
        continue
      }
      parts.push(`${'#'.repeat(Math.min(depth, 6))} ${node.heading}`)
      const intro = node.intro_markdown ? trimBlankLines(node.intro_markdown) : ''
      if (intro) parts.push(intro)
      walk(node.children, depth + 1)
    }
  }
  walk(outline, 1)
  return parts.join('\n\n')
}

type SectionNode = Extract<OutlineNode, { type: 'section' }>

/**
 * Reads a note back into an outline. Text belongs to the heading above it;
 * text with no heading above it, or after a card in the same section, has no
 * place in the outline and is reported instead of being moved silently.
 */
export function markdownToOutline(
  src: string,
  resolveEmbed: (target: string) => string | null,
): { outline: OutlineNode[]; issues: DocIssue[] } {
  const root: OutlineNode[] = []
  const issues: DocIssue[] = []
  const stack: Array<{ level: number; node: SectionNode }> = []

  function container(): OutlineNode[] {
    return stack.length > 0 ? stack[stack.length - 1].node.children : root
  }

  for (const segment of scanDocument(src, { headings: true })) {
    if (segment.kind === 'heading') {
      while (stack.length > 0 && stack[stack.length - 1].level >= segment.level) stack.pop()
      const node: SectionNode = {
        type: 'section',
        heading: segment.text,
        intro_markdown: null,
        children: [],
      }
      container().push(node)
      stack.push({ level: segment.level, node })
      continue
    }
    if (segment.kind === 'embed') {
      const cardId = resolveEmbed(segment.target)
      if (!cardId) {
        issues.push({ line: segment.startLine, code: 'unresolved_embed', detail: segment.target })
        continue
      }
      container().push({ type: 'card_ref', card_id: cardId })
      continue
    }
    const text = trimBlankLines(segment.raw)
    if (!text) continue
    const current = stack[stack.length - 1]?.node
    if (!current) {
      issues.push({ line: segment.startLine, code: 'text_outside_section' })
    } else if (current.children.length > 0) {
      issues.push({ line: segment.startLine, code: 'text_after_embed' })
    } else {
      current.intro_markdown = current.intro_markdown ? `${current.intro_markdown}\n\n${text}` : text
    }
  }
  return { outline: root, issues }
}

/** Card ids referenced by an outline, in reading order. */
export function outlineCardIds(outline: OutlineNode[]): string[] {
  return outline.flatMap((node) =>
    node.type === 'card_ref' ? [node.card_id] : outlineCardIds(node.children),
  )
}
