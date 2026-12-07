import type {
  BatchOperation,
  ContentBlock,
  ExamSet,
  KnowledgeCard,
  Note,
  OutlineNode,
  QuestionCard,
  QuestionGroup,
} from '../api/types.ts'

/** One run of text in a comparison: kept, added by the request, or removed by it. */
export interface DiffSegment {
  kind: 'same' | 'add' | 'del'
  text: string
}

const CJK = '\u3000-\u303f\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\uff00-\uffef'
const TOKEN = new RegExp(`\\s+|[${CJK}]|[^\\s\\p{P}\\p{S}${CJK}]+|[\\p{P}\\p{S}]`, 'gu')

/**
 * Splits text so a comparison reads word by word in English and character by
 * character in CJK, where words are not separated by spaces. Punctuation,
 * whitespace and line breaks are tokens of their own so the layout survives.
 */
export function tokenize(text: string): string[] {
  return text.match(TOKEN) ?? []
}

/** Past this many token pairs the table costs more than the reader gains. */
const MAX_CELLS = 2_000_000

function push(segments: DiffSegment[], kind: DiffSegment['kind'], text: string) {
  if (!text) return
  const last = segments[segments.length - 1]
  if (last && last.kind === kind) last.text += text
  else segments.push({ kind, text })
}

/**
 * Word-level difference between two texts (longest common subsequence).
 * Removed runs come before the added run that replaces them.
 */
export function diffText(before: string, after: string): DiffSegment[] {
  if (before === after) return before ? [{ kind: 'same', text: before }] : []
  const lineDiff = diffTokens(splitLines(before), splitLines(after))
  // Whole lines that were swapped one for one are compared word by word, so
  // a small edit inside a line does not read as the line being rewritten.
  const segments: DiffSegment[] = []
  for (let i = 0; i < lineDiff.length; i += 1) {
    const run = lineDiff[i]
    const next = lineDiff[i + 1]
    if (run.kind === 'del' && next?.kind === 'add') {
      const oldLines = splitLines(run.text)
      const newLines = splitLines(next.text)
      if (oldLines.length === newLines.length) {
        oldLines.forEach((line, index) => {
          for (const part of diffTokens(tokenize(line), tokenize(newLines[index]))) {
            push(segments, part.kind, part.text)
          }
        })
        i += 1
        continue
      }
    }
    push(segments, run.kind, run.text)
  }
  return segments
}

/** Lines with their line breaks kept, so joining them gives the text back. */
function splitLines(text: string): string[] {
  return text.match(/[^\n]*\n|[^\n]+/g) ?? []
}

function diffTokens(a: string[], b: string[]): DiffSegment[] {
  // Common head and tail are kept outright; only the middle needs the table.
  let head = 0
  while (head < a.length && head < b.length && a[head] === b[head]) head += 1
  let tail = 0
  while (
    tail < a.length - head &&
    tail < b.length - head &&
    a[a.length - 1 - tail] === b[b.length - 1 - tail]
  ) {
    tail += 1
  }
  const segments: DiffSegment[] = []
  push(segments, 'same', a.slice(0, head).join(''))
  const midA = a.slice(head, a.length - tail)
  const midB = b.slice(head, b.length - tail)
  const n = midA.length
  const m = midB.length
  if (n * m > MAX_CELLS) {
    push(segments, 'del', midA.join(''))
    push(segments, 'add', midB.join(''))
  } else {
    // lengths[i][j] = LCS length of midA[i..] and midB[j..]
    const width = m + 1
    const lengths = new Uint32Array((n + 1) * width)
    for (let i = n - 1; i >= 0; i -= 1) {
      for (let j = m - 1; j >= 0; j -= 1) {
        lengths[i * width + j] =
          midA[i] === midB[j]
            ? lengths[(i + 1) * width + j + 1] + 1
            : Math.max(lengths[(i + 1) * width + j], lengths[i * width + j + 1])
      }
    }
    let i = 0
    let j = 0
    let pendingDel = ''
    let pendingAdd = ''
    const flush = () => {
      push(segments, 'del', pendingDel)
      push(segments, 'add', pendingAdd)
      pendingDel = ''
      pendingAdd = ''
    }
    while (i < n || j < m) {
      if (i < n && j < m && midA[i] === midB[j]) {
        flush()
        push(segments, 'same', midA[i])
        i += 1
        j += 1
      } else if (j >= m || (i < n && lengths[(i + 1) * width + j] >= lengths[i * width + j + 1])) {
        pendingDel += midA[i]
        i += 1
      } else {
        pendingAdd += midB[j]
        j += 1
      }
    }
    flush()
  }
  push(segments, 'same', a.slice(a.length - tail).join(''))
  return segments
}

/** Field keys the comparison labels; the page translates them. */
export type DiffFieldKey =
  | 'title'
  | 'subject'
  | 'topics'
  | 'content'
  | 'outline'
  | 'stem'
  | 'options'
  | 'answer'
  | 'explanation'
  | 'sharedStem'
  | 'details'

export interface FieldDiff {
  key: DiffFieldKey
  status: 'same' | 'changed' | 'added' | 'removed'
  segments: DiffSegment[]
}

/** Readable text for one block, so a reviewer can compare any block kind. */
export function blockText(block: ContentBlock): string {
  switch (block.type) {
    case 'markdown':
      return block.text
    case 'math':
      return block.display ? `$$${block.latex}$$` : `$${block.latex}$`
    case 'diagram':
      return `\`\`\`${block.syntax}\n${block.source}\n\`\`\``
    case 'image':
      return `[image: ${block.alt ?? block.resource_id}]${block.caption ? ` ${block.caption}` : ''}`
    case 'image_occlusion':
      return `[image occlusion: ${block.masks.length} masks]`
    case 'interactive_pins':
      return block.pins
        .map((pin) => {
          const secondary = pin.term_secondary ? ` (${pin.term_secondary})` : ''
          const detail = pin.detail ? ` — ${pin.detail}` : ''
          return `${pin.no}. ${pin.term_primary}${secondary}${detail}`
        })
        .join('\n')
  }
}

export function blocksText(blocks: ContentBlock[] | undefined): string {
  return (blocks ?? []).map(blockText).join('\n\n')
}

/** Embedded cards print as `![[title]]`, the same form the editor writes. */
export function outlineText(
  nodes: OutlineNode[],
  cardTitle: (cardId: string) => string,
  depth = 2,
): string {
  const lines: string[] = []
  for (const node of nodes) {
    if (node.type === 'card_ref') {
      lines.push(`![[${cardTitle(node.card_id)}]]`)
    } else {
      lines.push(`${'#'.repeat(Math.min(depth, 6))} ${node.heading}`)
      if (node.intro_markdown) lines.push(node.intro_markdown)
      const inner = outlineText(node.children, cardTitle, depth + 1)
      if (inner) lines.push(inner)
    }
  }
  return lines.join('\n\n')
}

type FieldTexts = Partial<Record<DiffFieldKey, string>>

function questionOptionsText(question: QuestionCard): string {
  return question.options
    .map((option) => {
      const explanation = option.explanation ? `\n   ${option.explanation}` : ''
      return `${option.key}. ${option.content}${explanation}`
    })
    .join('\n')
}

/**
 * The fields of one record as text, in reading order. Only fields a reviewer
 * judges are listed; ids and timestamps never are.
 */
export function operationFieldTexts(
  op: BatchOperation,
  cardTitle: (cardId: string) => string = (id) => id,
): FieldTexts {
  switch (op.op) {
    case 'knowledge_card': {
      const card: KnowledgeCard = op.data
      return {
        title: card.title,
        subject: card.subject,
        topics: (card.topics ?? []).join(', '),
        content: blocksText(card.blocks),
      }
    }
    case 'note': {
      const note: Note = op.data
      return {
        title: note.title,
        subject: note.subject,
        outline: outlineText(note.outline ?? [], cardTitle),
      }
    }
    case 'question_card': {
      const question: QuestionCard = op.data
      return {
        subject: question.subject,
        topics: (question.topics ?? []).join(', '),
        stem: blocksText(question.stem_blocks),
        options: questionOptionsText(question),
        answer: (question.answer ?? []).join(', '),
        explanation: blocksText(question.explanation_blocks),
      }
    }
    case 'question_group': {
      const group: QuestionGroup = op.data
      return { title: group.title ?? '', sharedStem: blocksText(group.shared_stem_blocks) }
    }
    case 'exam_set': {
      const exam: ExamSet = op.data
      const details = [
        exam.source_kind,
        exam.exam_year === null ? null : String(exam.exam_year),
        exam.expected_questions === null ? null : `${exam.expected_questions}`,
      ]
        .filter((part): part is string => part !== null)
        .join(' · ')
      return { title: exam.title, subject: exam.subject, details }
    }
    case 'resource':
      return { title: op.data.title, details: op.data.kind }
    default:
      return {}
  }
}

const FIELD_ORDER: DiffFieldKey[] = [
  'title',
  'subject',
  'topics',
  'details',
  'stem',
  'options',
  'answer',
  'explanation',
  'sharedStem',
  'content',
  'outline',
]

/** Compares a record before and after the request, field by field. */
export function diffOperation(
  before: BatchOperation,
  after: BatchOperation,
  cardTitle?: (cardId: string) => string,
): FieldDiff[] {
  const a = operationFieldTexts(before, cardTitle)
  const b = operationFieldTexts(after, cardTitle)
  const fields: FieldDiff[] = []
  for (const key of FIELD_ORDER) {
    if (!(key in a) && !(key in b)) continue
    const old = a[key] ?? ''
    const next = b[key] ?? ''
    const status: FieldDiff['status'] =
      old === next ? 'same' : !old ? 'added' : !next ? 'removed' : 'changed'
    fields.push({ key, status, segments: diffText(old, next) })
  }
  return fields
}

/** How much a comparison adds and removes, in tokens, for its summary line. */
export function diffStats(fields: FieldDiff[]): { added: number; removed: number } {
  let added = 0
  let removed = 0
  for (const field of fields) {
    for (const segment of field.segments) {
      const count = tokenize(segment.text).filter((token) => token.trim()).length
      if (segment.kind === 'add') added += count
      if (segment.kind === 'del') removed += count
    }
  }
  return { added, removed }
}
