import type { Config } from 'dompurify'
import { renderToString, type KatexOptions } from 'katex'
import 'katex/contrib/mhchem'
import { Marked, type MarkedExtension, type TokenizerAndRendererExtension } from 'marked'

export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
}

/**
 * MathML annotations would embed the untrusted TeX source verbatim in the DOM.
 * KaTeX's HTML output renders identically and keeps that source out entirely.
 */
const KATEX_OPTIONS: KatexOptions = {
  displayMode: false,
  output: 'html',
  strict: false,
  throwOnError: false,
  trust: false,
}

function renderTex(tex: string, displayMode: boolean): string {
  try {
    return renderToString(tex.trim(), { ...KATEX_OPTIONS, displayMode })
  } catch {
    // throwOnError: false handles parse failures; this keeps the block intact
    // if KaTeX still throws for an unexpected reason.
    return `<span class="katex-error">${escapeHtml(tex)}</span>`
  }
}

/** True when the dollar at `index` is preceded by an odd number of backslashes. */
function isEscaped(src: string, index: number): boolean {
  let backslashes = 0
  for (let i = index - 1; i >= 0 && src[i] === '\\'; i -= 1) backslashes += 1
  return backslashes % 2 === 1
}

function findDollar(src: string, delimiter: '$' | '$$'): number {
  for (let i = 0; i < src.length; i += 1) {
    if (!src.startsWith(delimiter, i) || isEscaped(src, i)) continue
    if (i + delimiter.length < src.length && /\s/.test(src[i + delimiter.length])) continue
    return i
  }
  return -1
}

const mathBlock: TokenizerAndRendererExtension = {
  name: 'mathBlock',
  level: 'block',
  start(src) {
    return /^ {0,3}\$\$/.test(src) ? 0 : -1
  },
  tokenizer(src) {
    const multiline = /^(?: {0,3}\$\$[ \t]*\n)([\s\S]*?)\n? {0,3}\$\$[ \t]*(?:\n|$)/.exec(src)
    if (multiline) {
      return { type: 'mathBlock', raw: multiline[0], text: multiline[1] }
    }
    const inline = /^ {0,3}\$\$([^\n$]+?)\$\$[ \t]*(?:\n|$)/.exec(src)
    if (inline) {
      return { type: 'mathBlock', raw: inline[0], text: inline[1] }
    }
    return undefined
  },
  renderer(token) {
    return `<div class="rf-math-display">${renderTex(String(token.text), true)}</div>\n`
  },
}

const mathDisplayInline: TokenizerAndRendererExtension = {
  name: 'mathDisplayInline',
  level: 'inline',
  start(src) {
    return findDollar(src, '$$')
  },
  tokenizer(src) {
    const match = /^\$\$([^\n$]+?)\$\$/.exec(src)
    if (match) return { type: 'mathDisplayInline', raw: match[0], text: match[1] }
    return undefined
  },
  renderer(token) {
    return renderTex(String(token.text), true)
  },
}

const mathInline: TokenizerAndRendererExtension = {
  name: 'mathInline',
  level: 'inline',
  // Pandoc/KaTeX convention: no whitespace just after the opening `$`, none
  // before the closing `$`, and no digit right after it (so `$5 and $10` stays text).
  start(src) {
    return findDollar(src, '$')
  },
  tokenizer(src) {
    const match = /^\$([^\s$](?:[^\n$]*?[^\s$])?)\$(?!\d)/.exec(src)
    if (match) return { type: 'mathInline', raw: match[0], text: match[1] }
    return undefined
  },
  renderer(token) {
    return renderTex(String(token.text), false)
  },
}

const MARKED_MATH_EXTENSION: MarkedExtension = {
  gfm: true,
  breaks: false,
  extensions: [mathBlock, mathDisplayInline, mathInline],
}

/** Local instance so math extensions never mutate marked's global defaults. */
const markedMath = new Marked(MARKED_MATH_EXTENSION)

/** Parses trusted-until-sanitized markdown; math extensions run during parsing. */
export function parseMarkdown(src: string): string {
  return markedMath.parse(src) as string
}

/**
 * Transforms Obsidian/GitHub-style callout blockquotes (`> [!tip] Title`)
 * into collapsible HTML `<details class="rf-callout">` elements before GFM parsing.
 */
function preprocessCallouts(src: string): string {
  const lines = src.replace(/\r\n/g, '\n').split('\n')
  const out: string[] = []
  let i = 0

  while (i < lines.length) {
    const headerMatch = lines[i].match(/^>\s*\[!([a-zA-Z0-9_-]+)\]([+-])?(?:\s+(.*))?$/)
    if (!headerMatch) {
      out.push(lines[i])
      i += 1
      continue
    }

    const kind = headerMatch[1].toLowerCase()
    const foldSign = headerMatch[2]
    const rawTitle = (headerMatch[3] ?? '').trim()
    const title = rawTitle || kind.charAt(0).toUpperCase() + kind.slice(1)
    const isOpen = foldSign !== '-'

    const bodyLines: string[] = []
    i += 1
    while (i < lines.length && /^>\s?/.test(lines[i])) {
      bodyLines.push(lines[i].replace(/^>\s?/, ''))
      i += 1
    }

    const bodyHtml = parseMarkdown(bodyLines.join('\n'))
    const openAttr = isOpen ? ' open' : ''
    out.push(
      `<details class="rf-callout" data-callout="${kind}"${openAttr}><summary>${escapeHtml(title)}</summary><div class="rf-callout-body">${bodyHtml}</div></details>`,
    )
  }

  return out.join('\n')
}

function wrapTables(html: string): string {
  return html.replace(/<table([\s\S]*?)<\/table>/g, '<div class="rf-table-wrap"><table$1</table></div>')
}

/** Full pre-sanitization pipeline: callouts, math-aware parse, table wrappers. */
export function renderMarkdownHtml(src: string): string {
  return wrapTables(parseMarkdown(preprocessCallouts(src)))
}

/** Keep KaTeX output scoped by DOMPurify's defaults; only callout markup needs additions. */
export const MARKDOWN_SANITIZE_CONFIG: Config = {
  ADD_TAGS: ['details', 'summary'],
  ADD_ATTR: ['open', 'data-callout', 'class'],
}
