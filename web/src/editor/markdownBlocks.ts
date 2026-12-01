/** Editable block model shared by the Markdown editor and the domain layer. */
export type EditableMarkdownBlock =
  | { type: 'heading'; level: 1 | 2 | 3 | 4 | 5 | 6; text: string }
  | { type: 'paragraph'; text: string }
  | { type: 'list'; ordered: boolean; start: number; items: string[] }
  | { type: 'table'; headers: string[]; rows: string[][] }
  | {
      type: 'callout'
      kind: string
      fold: 'open' | 'closed' | null
      title: string
      body: string
    }
  | { type: 'code'; language: string | null; code: string }
  | { type: 'quote'; text: string }
  | { type: 'rule' }

type HeadingLevel = 1 | 2 | 3 | 4 | 5 | 6

const HEADING_RE = /^(#{1,6})[ \t]+(.*)$/
const RULE_RE = /^(?:-{3,}|\*{3,}|_{3,})$/
const FENCE_RE = /^(`{3,}|~{3,})[ \t]*([^\s`~]+)?[ \t]*$/
const CLOSING_FENCE_RE = /^(`{3,}|~{3,})[ \t]*$/
const BULLET_RE = /^[-*+][ \t]+(.*)$/
const ORDERED_RE = /^(\d+)[.)][ \t]+(.*)$/
const CALLOUT_RE = /^\[!([A-Za-z0-9_-]+)\]([+-]?)(?:[ \t]+(.*))?$/
const TABLE_CELL_RE = /^:?-+:?$/

function splitLines(src: string): string[] {
  return src.replace(/\r\n?/g, '\n').split('\n')
}

function stripQuotePrefix(line: string): string {
  const trimmed = line.trim()
  if (!trimmed.startsWith('>')) return trimmed
  return trimmed.slice(1).replace(/^[ \t]+/, '')
}

function splitTableRow(line: string): string[] {
  const trimmed = line.trim()
  const cells: string[] = []
  let current = ''

  for (let i = 0; i < trimmed.length; i += 1) {
    const char = trimmed[i]
    if (char === '\\' && trimmed[i + 1] === '|') {
      current += '\\|'
      i += 1
      continue
    }
    if (char === '|') {
      cells.push(current.trim())
      current = ''
      continue
    }
    current += char
  }
  cells.push(current.trim())

  if (cells[0] === '') cells.shift()
  if (cells[cells.length - 1] === '') cells.pop()
  return cells
}

function escapeTableCell(value: string): string {
  let escaped = ''
  for (let i = 0; i < value.length; i += 1) {
    const char = value[i]
    if (char === '|' && (i === 0 || value[i - 1] !== '\\')) escaped += '\\'
    escaped += char
  }
  return escaped
}

function isTableRow(line: string): boolean {
  return line.includes('|')
}

function isTableSeparator(line: string): boolean {
  if (!line.includes('|')) return false
  const cells = splitTableRow(line)
  return cells.length > 0 && cells.every((cell) => TABLE_CELL_RE.test(cell))
}

function isClosingFence(line: string, opening: string): boolean {
  const match = CLOSING_FENCE_RE.exec(line.trim())
  return Boolean(
    match && match[1][0] === opening[0] && match[1].length >= opening.length,
  )
}

function isBlockStart(lines: string[], index: number): boolean {
  const trimmed = lines[index].trim()
  if (!trimmed) return true
  if (
    HEADING_RE.test(trimmed) ||
    RULE_RE.test(trimmed) ||
    FENCE_RE.test(trimmed) ||
    trimmed.startsWith('>') ||
    BULLET_RE.test(trimmed) ||
    ORDERED_RE.test(trimmed)
  ) {
    return true
  }
  return (
    index + 1 < lines.length &&
    isTableRow(trimmed) &&
    isTableSeparator(lines[index + 1].trim())
  )
}

function parseCodeBlock(
  lines: string[],
  start: number,
  opening: string,
  language: string | null,
): { block: EditableMarkdownBlock; next: number } {
  const code: string[] = []
  let index = start + 1
  while (index < lines.length && !isClosingFence(lines[index], opening)) {
    code.push(lines[index])
    index += 1
  }
  if (index < lines.length) index += 1
  return {
    block: { type: 'code', language, code: code.join('\n') },
    next: index,
  }
}

function parseListBlock(
  lines: string[],
  start: number,
  ordered: boolean,
  firstMatch: RegExpExecArray,
): { block: EditableMarkdownBlock; next: number } {
  const items: string[] = []
  const markerWidths: number[] = []
  let index = start

  while (index < lines.length) {
    const line = lines[index]
    const leading = /^[ \t]+/.exec(line)?.[0].length ?? 0
    if (items.length > 0 && leading > 0) {
      const width = markerWidths[markerWidths.length - 1]
      const continuation = line.slice(Math.min(leading, width)).trimEnd()
      if (continuation) items[items.length - 1] += `\n${continuation}`
      index += 1
      continue
    }
    const trimmed = line.trim()
    const match = ordered ? ORDERED_RE.exec(trimmed) : BULLET_RE.exec(trimmed)
    if (match) {
      items.push(ordered ? match[2] : match[1])
      markerWidths.push(match[0].length - (ordered ? match[2].length : match[1].length))
      index += 1
      continue
    }
    break
  }

  return {
    block: {
      type: 'list',
      ordered,
      start: ordered ? Number(firstMatch[1]) : 1,
      items,
    },
    next: index,
  }
}

function parseQuoteBlock(
  lines: string[],
  start: number,
): { block: EditableMarkdownBlock; next: number } {
  const header = CALLOUT_RE.exec(stripQuotePrefix(lines[start]))
  const content: string[] = []
  let index = start

  while (index < lines.length && lines[index].trim().startsWith('>')) {
    content.push(stripQuotePrefix(lines[index]))
    index += 1
  }

  if (!header) {
    return {
      block: { type: 'quote', text: content.join('\n') },
      next: index,
    }
  }

  const marker = header[2]
  return {
    block: {
      type: 'callout',
      kind: header[1],
      fold: marker === '+' ? 'open' : marker === '-' ? 'closed' : null,
      title: (header[3] ?? '').trim(),
      body: content.slice(1).join('\n'),
    },
    next: index,
  }
}

/** Parses editable Markdown into block-shaped leaves without touching inline syntax. */
export function parseEditableBlocks(src: string): EditableMarkdownBlock[] {
  const lines = splitLines(src)
  const blocks: EditableMarkdownBlock[] = []
  let index = 0

  while (index < lines.length) {
    const trimmed = lines[index].trim()
    if (!trimmed) {
      index += 1
      continue
    }

    const fence = FENCE_RE.exec(trimmed)
    if (fence) {
      const parsed = parseCodeBlock(lines, index, fence[1], fence[2] ?? null)
      blocks.push(parsed.block)
      index = parsed.next
      continue
    }

    const heading = HEADING_RE.exec(trimmed)
    if (heading) {
      blocks.push({
        type: 'heading',
        level: heading[1].length as HeadingLevel,
        text: heading[2].trim(),
      })
      index += 1
      continue
    }

    if (isTableRow(trimmed) && index + 1 < lines.length && isTableSeparator(lines[index + 1].trim())) {
      const headers = splitTableRow(trimmed)
      const rows: string[][] = []
      index += 2
      while (
        index < lines.length &&
        lines[index].trim() &&
        isTableRow(lines[index].trim()) &&
        !isTableSeparator(lines[index].trim())
      ) {
        rows.push(splitTableRow(lines[index]))
        index += 1
      }
      blocks.push({ type: 'table', headers, rows })
      continue
    }

    if (RULE_RE.test(trimmed)) {
      blocks.push({ type: 'rule' })
      index += 1
      continue
    }

    if (trimmed.startsWith('>')) {
      const parsed = parseQuoteBlock(lines, index)
      blocks.push(parsed.block)
      index = parsed.next
      continue
    }

    const bullet = BULLET_RE.exec(trimmed)
    if (bullet) {
      const parsed = parseListBlock(lines, index, false, bullet)
      blocks.push(parsed.block)
      index = parsed.next
      continue
    }

    const ordered = ORDERED_RE.exec(trimmed)
    if (ordered) {
      const parsed = parseListBlock(lines, index, true, ordered)
      blocks.push(parsed.block)
      index = parsed.next
      continue
    }

    const paragraph: string[] = []
    while (index < lines.length && !isBlockStart(lines, index)) {
      paragraph.push(lines[index].trim())
      index += 1
    }
    if (paragraph.length > 0) {
      blocks.push({ type: 'paragraph', text: paragraph.join('\n') })
    } else {
      index += 1
    }
  }

  return blocks
}

function chooseFence(code: string): string {
  const lines = code.split('\n')
  const maxRun = (char: string): number =>
    lines.reduce((max, line) => {
      const text = line.trimStart()
      let run = 0
      while (text[run] === char) run += 1
      return Math.max(max, run)
    }, 0)

  const backticks = Math.max(3, maxRun('`') + 1)
  const tildes = Math.max(3, maxRun('~') + 1)
  return backticks <= tildes ? '`'.repeat(backticks) : '~'.repeat(tildes)
}

function serializeQuoteLines(text: string): string {
  return text
    .split('\n')
    .map((line) => {
      const trimmed = line.trim()
      return trimmed ? `> ${trimmed}` : '>'
    })
    .join('\n')
}

function serializeList(block: Extract<EditableMarkdownBlock, { type: 'list' }>): string {
  return block.items
    .map((item, index) => {
      const lines = item.split('\n')
      const marker = block.ordered ? `${block.start + index}.` : '-'
      const padding = ' '.repeat(marker.length + 1)
      const first = lines[0].trim()
      const rest = lines
        .slice(1)
        .map((line) => (line ? `${padding}${line}` : ''))
        .join('\n')
      return rest ? `${marker} ${first}\n${rest}` : `${marker} ${first}`
    })
    .join('\n')
}

function serializeTable(block: Extract<EditableMarkdownBlock, { type: 'table' }>): string {
  const width = Math.max(1, block.headers.length, ...block.rows.map((row) => row.length))
  const cells = (values: string[]): string =>
    Array.from({ length: width }, (_, index) => escapeTableCell(values[index] ?? '')).join(
      ' | ',
    )
  const rows = block.rows.map((row) => `| ${cells(row)} |`)
  return [`| ${cells(block.headers)} |`, `| ${Array.from({ length: width }, () => '---').join(' | ')} |`, ...rows].join(
    '\n',
  )
}

function serializeBlock(block: EditableMarkdownBlock): string {
  switch (block.type) {
    case 'heading':
      return `${'#'.repeat(block.level)} ${block.text}`
    case 'paragraph':
      return block.text.trim()
    case 'list':
      return serializeList(block)
    case 'table':
      return serializeTable(block)
    case 'callout': {
      const marker = block.fold === 'open' ? '+' : block.fold === 'closed' ? '-' : ''
      const title = block.title ? ` ${block.title}` : ''
      const body = block.body
        ? `\n${block.body.split('\n').map((line) => (line.trim() ? `> ${line.trim()}` : '>')).join('\n')}`
        : ''
      return `> [!${block.kind}]${marker}${title}${body}`
    }
    case 'code': {
      const fence = chooseFence(block.code)
      const language = block.language ?? ''
      return `${fence}${language}\n${block.code}\n${fence}`
    }
    case 'quote':
      return serializeQuoteLines(block.text)
    case 'rule':
      return '---'
    default: {
      const exhaustive: never = block
      return exhaustive
    }
  }
}

/** Serializes editable blocks into canonical Markdown with one blank line between blocks. */
export function serializeEditableBlocks(blocks: EditableMarkdownBlock[]): string {
  const output = blocks
    .map(serializeBlock)
    .filter((block) => block.length > 0)
    .join('\n\n')
  return output ? `${output}\n` : ''
}
