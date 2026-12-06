import type {
  BatchOperation,
  Proposal,
  ValidationErrorItem,
  ValidationReport,
} from '../api/types'
import { parseProposalTarget } from '../api/types.ts'

export function getProposalOperations(proposal: Proposal): BatchOperation[] {
  return Array.isArray(proposal.payload?.operations) ? proposal.payload.operations : []
}

export function getProposalSummaryTitle(proposal: Proposal): string {
  const ops = getProposalOperations(proposal)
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
  const target = parseProposalTarget(proposal.target)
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

/** The tag tone a review status reads as: waiting, accepted or turned down. */
export function proposalStatusTone(status: Proposal['status']): 'warn' | 'ok' | 'bad' {
  return status === 'pending' ? 'warn' : status === 'approved' ? 'ok' : 'bad'
}
