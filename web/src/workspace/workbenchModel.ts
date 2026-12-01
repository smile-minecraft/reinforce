import type {
  BatchOperation,
  ContentBlock,
  OperationKind,
  Pin,
  Proposal,
  ReviseEntityKind,
} from '../api/types'
import { plainText } from '../blocks/plainText.ts'
import { getOperationAnchorIds } from '../triage/proposalHelpers.ts'

export type WorkbenchGroup = 'cards' | 'questions'
export type WorkbenchKind = ReviseEntityKind | 'resource'

export interface WorkbenchEntry {
  key: string
  kind: WorkbenchKind
  group: WorkbenchGroup
  title: string
  subtitle: string | null
  operationIndex: number | null
  entityId: string | null
  data: unknown
  hiddenAnchorCount: number
}

const HIDDEN_FIELDS = [
  'id',
  'created_at',
  'anchor_ids',
  'verification',
  'unsure_count',
] as const

const FROZEN_REVISE_FIELDS = new Set([...HIDDEN_FIELDS, 'updated_at'])

/** Anchor and edge operations are review plumbing, not editable content. */
export function isHiddenOperation(op: BatchOperation): boolean {
  return op.op === 'anchor' || op.op === 'edge'
}

export function getVisibleProposalOperations(
  proposal: Proposal,
): Array<{ op: BatchOperation; index: number }> {
  const operations = Array.isArray(proposal.payload?.operations)
    ? proposal.payload.operations
    : []
  return operations
    .map((op, index) => ({ op, index }))
    .filter(({ op }) => !isHiddenOperation(op))
}

export function getVisibleOpCounts(proposal: Proposal): Array<{ op: OperationKind; count: number }> {
  const counts = new Map<OperationKind, number>()
  for (const { op } of getVisibleProposalOperations(proposal)) {
    counts.set(op.op, (counts.get(op.op) ?? 0) + 1)
  }
  return Array.from(counts.entries()).map(([op, count]) => ({ op, count }))
}

export function entityKindGroup(kind: WorkbenchKind): WorkbenchGroup {
  return kind === 'question_card' || kind === 'exam_set' || kind === 'question_group'
    ? 'questions'
    : 'cards'
}

function recordOf(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null
}

function stemTitle(blocks: unknown): string | null {
  if (!Array.isArray(blocks)) return null
  const text = plainText(blocks as ContentBlock[]).trim()
  if (!text) return null
  return text.length > 72 ? `${text.slice(0, 72)}…` : text
}

function operationTitle(op: BatchOperation): string {
  const data = recordOf(op.data)
  if (!data) return op.op
  if (typeof data.title === 'string' && data.title.trim()) return data.title
  if (op.op === 'question_card') {
    return stemTitle(data.stem_blocks) ?? op.op
  }
  return op.op
}

function operationSubtitle(op: BatchOperation): string | null {
  const data = recordOf(op.data)
  if (!data) return null
  if (typeof data.subject === 'string' && data.subject.trim()) return data.subject
  if (op.op === 'resource' && typeof data.kind === 'string') return data.kind
  return null
}

function anchorCount(data: unknown): number {
  const ids = recordOf(data)?.anchor_ids
  return Array.isArray(ids) ? ids.length : 0
}

export function proposalWorkbenchEntries(proposal: Proposal): WorkbenchEntry[] {
  return getVisibleProposalOperations(proposal).map(({ op, index }) => {
    const id = recordOf(op.data)?.id
    return {
      key: `${op.op}:${typeof id === 'string' ? id : index}`,
      kind: op.op as WorkbenchKind,
      group: entityKindGroup(op.op as WorkbenchKind),
      title: operationTitle(op),
      subtitle: operationSubtitle(op),
      operationIndex: index,
      entityId: null,
      data: op.data,
      hiddenAnchorCount: getOperationAnchorIds(op).length,
    }
  })
}

export function entityWorkbenchEntry(kind: ReviseEntityKind, entity: object): WorkbenchEntry {
  const data = recordOf(entity) ?? {}
  const title =
    (typeof data.title === 'string' && data.title.trim() ? data.title : null) ??
    stemTitle(data.stem_blocks) ??
    (typeof data.id === 'string' ? data.id : kind)
  return {
    key: `${kind}:${String(data.id ?? '')}`,
    kind,
    group: entityKindGroup(kind),
    title,
    subtitle: typeof data.subject === 'string' ? data.subject : null,
    operationIndex: null,
    entityId: typeof data.id === 'string' ? data.id : null,
    data: entity,
    hiddenAnchorCount: anchorCount(entity),
  }
}

export function groupWorkbenchEntries(entries: WorkbenchEntry[]): {
  cards: WorkbenchEntry[]
  questions: WorkbenchEntry[]
} {
  return {
    cards: entries.filter((entry) => entry.group === 'cards'),
    questions: entries.filter((entry) => entry.group === 'questions'),
  }
}

export function editPathForEntry(entry: WorkbenchEntry): string {
  return `/edit/${encodeURIComponent(entry.kind)}/${encodeURIComponent(entry.entityId ?? '')}`
}

/** Applies an editor patch while copying fields the UI must never clear. */
export function applyVisibleEntityPatch<T extends Record<string, unknown>>(
  original: T,
  patch: Partial<T>,
): T {
  const next: Record<string, unknown> = { ...original, ...patch }
  for (const field of HIDDEN_FIELDS) {
    if (Object.hasOwn(original, field)) next[field] = original[field]
  }
  return next as T
}

/** A revise request carries only editable fields; the server keeps hidden ones. */
export function buildRevisePatch(entity: object): Record<string, unknown> {
  const source = entity as Record<string, unknown>
  const patch: Record<string, unknown> = {}
  for (const [key, value] of Object.entries(source)) {
    if (!FROZEN_REVISE_FIELDS.has(key)) patch[key] = value
  }
  return patch
}

export function needsExpectedUpdatedAt(kind: ReviseEntityKind): boolean {
  return kind === 'knowledge_card' || kind === 'question_card' || kind === 'note'
}

export function parseTopicsInput(raw: string): string[] {
  return raw
    .split(',')
    .map((topic) => topic.trim())
    .filter(Boolean)
}

export function formatTopicsInput(topics: string[]): string {
  return topics.join(', ')
}

export function parseAcceptedAnswersInput(raw: string): string[][] {
  return raw
    .split('/')
    .map((group) =>
      group
        .split('+')
        .map((key) => key.trim())
        .filter(Boolean),
    )
    .filter((group) => group.length > 0)
}

export function formatAcceptedAnswersInput(answers: string[][] | undefined): string {
  return (answers ?? []).map((group) => group.join('+')).join(' / ')
}

const PIN_BLOCK_FIELDS = ['blocks', 'stem_blocks', 'explanation_blocks', 'shared_stem_blocks'] as const

function mergeBlockPins(draftBlocks: unknown, latestBlocks: unknown): unknown {
  if (!Array.isArray(draftBlocks) || !Array.isArray(latestBlocks)) return draftBlocks
  let changed = false
  const next = draftBlocks.map((block, index) => {
    const draftBlock = block as ContentBlock | undefined
    const latestBlock = latestBlocks[index] as ContentBlock | undefined
    if (
      !draftBlock ||
      !latestBlock ||
      draftBlock.type !== 'interactive_pins' ||
      latestBlock.type !== 'interactive_pins' ||
      draftBlock.resource_id !== latestBlock.resource_id
    ) {
      return block
    }
    const latestByNo = new Map<number, Pin>(latestBlock.pins.map((pin) => [pin.no, pin]))
    let blockChanged = false
    const pins = draftBlock.pins.map((pin) => {
      const latestPin = latestByNo.get(pin.no)
      if (!latestPin) return pin
      if (
        pin.x === latestPin.x &&
        pin.y === latestPin.y &&
        pin.label_x === latestPin.label_x &&
        pin.label_y === latestPin.label_y
      ) {
        return pin
      }
      blockChanged = true
      return {
        ...pin,
        x: latestPin.x,
        y: latestPin.y,
        label_x: latestPin.label_x,
        label_y: latestPin.label_y,
      }
    })
    if (!blockChanged) return block
    changed = true
    return { ...draftBlock, pins }
  })
  return changed ? next : draftBlocks
}

/** Merges server-saved pin coordinates onto a draft without clobbering edited terms or text. */
export function mergeLatestPinCoords<T extends BatchOperation['data']>(
  draftData: T,
  latestData: BatchOperation['data'],
): T {
  const draftRecord = recordOf(draftData)
  const latestRecord = recordOf(latestData)
  if (!draftRecord || !latestRecord) return draftData

  let next: Record<string, unknown> | null = null
  for (const field of PIN_BLOCK_FIELDS) {
    if (!Object.hasOwn(draftRecord, field) || !Object.hasOwn(latestRecord, field)) continue
    const merged = mergeBlockPins(draftRecord[field], latestRecord[field])
    if (merged !== draftRecord[field]) {
      next ??= { ...draftRecord }
      next[field] = merged
    }
  }
  return (next ?? draftData) as T
}
