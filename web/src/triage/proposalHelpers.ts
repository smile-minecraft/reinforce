import type {
  BatchOperation,
  Proposal,
  ProposalSubmitter,
  ValidationErrorItem,
  ValidationReport,
} from '../api/types'
import { parseProposalTarget } from '../api/types.ts'

export function getProposalOperations(proposal: Proposal): BatchOperation[] {
  return Array.isArray(proposal.payload?.operations) ? proposal.payload.operations : []
}

export function getProposalSummaryTitle(proposal: Proposal): string {
  // The record the request is about names it, not the cards it brings along.
  const target = proposal.target ? parseProposalTarget(proposal.target) : null
  const all = getProposalOperations(proposal)
  const ops = [
    ...all.filter((op) => target && op.op === target.kind && operationId(op) === target.id),
    ...all,
  ]
  for (const op of ops) {
    switch (op.op) {
      case 'knowledge_card':
        if (op.data.title?.trim()) return op.data.title
        break
      case 'note':
        if (op.data.title?.trim()) return op.data.title
        break
      case 'exam_set':
        if (op.data.title?.trim()) return op.data.title
        break
      case 'question_group':
        if (op.data.title?.trim()) return op.data.title
        break
      case 'question_card': {
        const firstMd = op.data.stem_blocks?.find((b) => b.type === 'markdown')
        if (firstMd && firstMd.type === 'markdown' && firstMd.text.trim()) {
          const clean = firstMd.text.replace(/[#*_`>\n]+/g, ' ').trim()
          return clean.length > 72 ? `${clean.slice(0, 72)}…` : clean
        }
        break
      }
      case 'resource':
        if (op.data.title?.trim()) return op.data.title
        break
      default:
        break
    }
  }
  if (!target) return proposal.id
  return `${target.kind} · ${target.id.slice(0, 8)}`
}

/** The payload an operation write returns, used as the editor's new baseline. */
export function operationDataAt(proposal: Proposal, index: number): BatchOperation['data'] | null {
  const operation = getProposalOperations(proposal)[index]
  return operation ? structuredClone(operation.data) : null
}

export function proposalHasInteractivePins(proposal: Proposal): boolean {
  for (const op of getProposalOperations(proposal)) {
    if (
      op.op === 'knowledge_card' &&
      op.data.blocks.some((b) => b.type === 'interactive_pins')
    ) {
      return true
    }
    if (
      op.op === 'question_card' &&
      (op.data.stem_blocks.some((b) => b.type === 'interactive_pins') ||
        (op.data.explanation_blocks ?? []).some((b) => b.type === 'interactive_pins'))
    ) {
      return true
    }
    if (
      op.op === 'question_group' &&
      op.data.shared_stem_blocks.some((b) => b.type === 'interactive_pins')
    ) {
      return true
    }
  }
  return false
}

export function getOperationValidationErrors(
  report: ValidationReport | null,
  opIndex: number,
  tempRef?: string | null,
): ValidationErrorItem[] {
  if (!report) return []
  return report.errors.filter(
    (err) =>
      err.op_index === opIndex ||
      (tempRef != null && err.temp_ref != null && err.temp_ref === tempRef),
  )
}

export function formatShortTimestamp(iso: string): string {
  const date = new Date(iso)
  if (Number.isNaN(date.getTime())) return iso
  return new Intl.DateTimeFormat(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  }).format(date)
}

/** The tag tone a review status reads as: waiting, accepted, turned down or taken back. */
export function proposalStatusTone(status: Proposal['status']): 'warn' | 'ok' | 'bad' | 'neutral' {
  switch (status) {
    case 'pending':
      return 'warn'
    case 'approved':
      return 'ok'
    case 'rejected':
      return 'bad'
    default:
      return 'neutral'
  }
}

const UUID_LIKE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i

/**
 * Who sent a request, as something a person can read. Servers before the
 * contract send `agent:<name>` or `user:<uuid>`; a bare id is never shown, so
 * an account without a name comes back with an empty `display_name`.
 */
export function submitterOf(proposal: Pick<Proposal, 'submitted_by'>): ProposalSubmitter {
  const raw = proposal.submitted_by
  if (raw && typeof raw === 'object') {
    const name = raw.display_name?.trim() ?? ''
    return { id: raw.id, display_name: UUID_LIKE.test(name) ? '' : name, via_token: Boolean(raw.via_token) }
  }
  const text = String(raw ?? '').trim()
  const separator = text.indexOf(':')
  const prefix = separator > 0 ? text.slice(0, separator) : ''
  const rest = separator > 0 ? text.slice(separator + 1).trim() : text
  const name = UUID_LIKE.test(rest) ? '' : rest
  if (prefix === 'agent' || prefix === 'token') {
    return { id: text, display_name: name, via_token: true }
  }
  return { id: prefix === 'user' ? rest : text, display_name: name, via_token: false }
}

/** True when the signed-in account sent this request, through any of its tokens. */
export function isOwnProposal(
  proposal: Pick<Proposal, 'submitted_by'>,
  userId: string | null | undefined,
): boolean {
  if (!userId) return false
  return submitterOf(proposal).id === userId
}

function operationId(op: BatchOperation): string | undefined {
  return op.id ?? (op.data as { id?: string }).id
}

/** The record an operation writes, so a request can be matched to its targets. */
export function operationKey(op: BatchOperation): string | null {
  const id = operationId(op)
  return id ? `${op.op}:${id}` : null
}

/**
 * The record as it was before the request, when the request changes
 * something that already exists; `null` when the record is new.
 */
export function baseOperationFor(proposal: Proposal, op: BatchOperation): BatchOperation | null {
  const key = operationKey(op)
  if (!key) return null
  const base = proposal.base_payload?.operations ?? []
  return base.find((candidate) => operationKey(candidate) === key) ?? null
}

/** A request is a change when any of its records already existed. */
export function proposalChangesExisting(proposal: Proposal): boolean {
  return getProposalOperations(proposal).some((op) => baseOperationFor(proposal, op) !== null)
}
