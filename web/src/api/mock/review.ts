import type {
  BatchOperation,
  KnowledgeCard,
  Proposal,
  ProposalSubmitter,
  ReviseEntityKind,
  ReviseableEntity,
} from '../types'
import { publishBundle, type PublishRoot } from '../../library/publishBundle.ts'
import { contentCan, isVisibleTo, type MockPersona } from './library.ts'
import { publicSnapshot } from './reviewSeed.ts'

/** The stores a review decision reads and writes. */
export interface ReviewStores {
  proposals: Proposal[]
  find: (kind: ReviseEntityKind, id: string) => ReviseableEntity | undefined
  store: (kind: ReviseEntityKind, entity: ReviseableEntity) => void
  nextId: () => string
}

export type ReviewResult = { status: number; body: unknown }

function error(code: string, message: string, status: number): ReviewResult {
  return { status, body: { error: { code, message } } }
}

const ENTITY_OPS = ['knowledge_card', 'note', 'exam_set', 'question_group', 'question_card'] as const

function entityKindOf(op: BatchOperation): ReviseEntityKind | null {
  return (ENTITY_OPS as readonly string[]).includes(op.op) ? (op.op as ReviseEntityKind) : null
}

function opId(op: BatchOperation): string | undefined {
  return op.id ?? (op.data as { id?: string }).id
}

export function isCurator(persona: MockPersona): boolean {
  return persona.role === 'contributor' || persona.role === 'admin'
}

/** Requests stored before the contract only name an actor; map them to an account. */
export function submitterRecord(proposal: Proposal, fallback: ProposalSubmitter): ProposalSubmitter {
  return typeof proposal.submitted_by === 'object' && proposal.submitted_by
    ? proposal.submitted_by
    : fallback
}

/**
 * A pending request is outdated when a record it covers changed after it was
 * sent: the owner edited the private original, or someone edited the public
 * record a change request starts from.
 */
export function isOutdated(proposal: Proposal, stores: Pick<ReviewStores, 'find'>): boolean {
  if (proposal.status !== 'pending') return false
  const base = proposal.base_payload?.operations ?? []
  return proposal.payload.operations.some((op) => {
    const kind = entityKindOf(op)
    const id = opId(op)
    if (!kind || !id) return false
    const live = stores.find(kind, id) as { updated_at?: string } | undefined
    if (!live?.updated_at) return false
    const from = base.find((candidate) => candidate.op === op.op && opId(candidate) === id) ?? op
    const sentAt = (from.data as { updated_at?: string }).updated_at
    return sentAt !== undefined && sentAt !== live.updated_at
  })
}

/** The wire shape: who sent it as an object, and whether it went stale. */
export function presentProposal(proposal: Proposal, stores: Pick<ReviewStores, 'find'>): Proposal {
  const copy = structuredClone(proposal)
  copy.kind = copy.kind ?? 'publish_request'
  copy.outdated = isOutdated(proposal, stores)
  return copy
}

function mine(proposal: Proposal, persona: MockPersona): boolean {
  return typeof proposal.submitted_by === 'object' && proposal.submitted_by.id === persona.user_id
}

export function listRequests(
  persona: MockPersona,
  stores: ReviewStores,
  status: string,
  onlyMine: boolean,
): ReviewResult {
  if (!onlyMine && !isCurator(persona)) {
    return error('forbidden', 'only contributors and admins review requests', 403)
  }
  const items = stores.proposals
    .filter((p) => p.status === status && (p.kind ?? 'publish_request') === 'publish_request')
    .filter((p) => !onlyMine || mine(p, persona))
    .sort((a, b) => a.created_at.localeCompare(b.created_at))
  return { status: 200, body: items.map((p) => presentProposal(p, stores)) }
}

/** The submitter and reviewers may read a request; to anyone else it does not exist. */
export function canReadRequest(persona: MockPersona, proposal: Proposal): boolean {
  return isCurator(persona) || mine(proposal, persona)
}

/**
 * `POST /entities/{kind}/{id}/publish`: snapshots a private record, with the
 * owner's private cards it uses, as one pending request. Sending again while a
 * request waits replaces that request.
 */
export function publishEntity(
  persona: MockPersona,
  stores: ReviewStores,
  kind: ReviseEntityKind,
  id: string,
  now: string,
): ReviewResult {
  const entity = stores.find(kind, id)
  if (!entity || !isVisibleTo(persona, entity)) return error('not_found', `${kind} not found`, 404)
  if (!contentCan(persona, entity).publish) {
    return error('forbidden', 'only the owner can send a private record for review', 403)
  }
  const root = { kind, data: entity } as PublishRoot
  const cardLookup = (cardId: string) =>
    (stores.find('knowledge_card', cardId) as KnowledgeCard | undefined) ?? null
  const bundle = publishBundle(root, persona.user_id, cardLookup, () => null)
  const operations: BatchOperation[] = []
  for (const cardId of bundle.cardIds) {
    const card = cardLookup(cardId)
    if (card) operations.push({ op: 'knowledge_card', id: card.id, data: publicSnapshot(card) })
  }
  operations.push({ op: kind, id, data: publicSnapshot(entity) } as BatchOperation)

  for (const earlier of stores.proposals) {
    const sameTarget = (earlier.target as Record<string, string>)[kind] === id
    if (earlier.status === 'pending' && sameTarget && mine(earlier, persona)) {
      earlier.status = 'withdrawn'
      earlier.updated_at = now
    }
  }
  const proposal: Proposal = {
    id: stores.nextId(),
    target: { [kind]: id } as unknown as Proposal['target'],
    kind: 'publish_request',
    payload: { format: 'reinforce_batch_v1', operations },
    base_payload: null,
    submitted_by: { id: persona.user_id, display_name: persona.display_name, via_token: false },
    status: 'pending',
    review_note: null,
    reviewed_by_name: null,
    reviewed_at: null,
    created_at: now,
    updated_at: now,
    sync_cursor: 0,
  }
  stores.proposals.push(proposal)
  return { status: 200, body: presentProposal(proposal, stores) }
}

function decisionGate(
  persona: MockPersona,
  proposal: Proposal,
  verb: 'approve' | 'reject',
): ReviewResult | null {
  if (!isCurator(persona)) {
    return error('forbidden', `only contributors and admins can ${verb} requests`, 403)
  }
  if (mine(proposal, persona)) {
    return error('self_review', `you cannot ${verb} a request you sent`, 403)
  }
  if (proposal.status !== 'pending') return error('conflict', 'request is not pending', 409)
  return null
}

/**
 * `POST /proposals/{id}/approve`: the request's records become public with the
 * snapshot's content. Stale reviews, outdated requests and self review fail.
 */
export function approveRequest(
  persona: MockPersona,
  stores: ReviewStores,
  proposal: Proposal,
  body: { expected_updated_at?: unknown; verify?: unknown; promote_verified?: unknown },
  now: string,
  validate: (proposal: Proposal) => unknown[] = () => [],
): ReviewResult {
  const gate = decisionGate(persona, proposal, 'approve')
  if (gate) return gate
  if (typeof body.expected_updated_at !== 'string') {
    return error('invalid_request', 'expected_updated_at is required', 400)
  }
  if (body.expected_updated_at !== proposal.updated_at) {
    return error('conflict', 'the request changed since it was loaded', 409)
  }
  if (isOutdated(proposal, stores)) {
    return error('outdated', 'the owner changed the original after sending it', 409)
  }
  const errors = validate(proposal)
  if (errors.length > 0) {
    return {
      status: 422,
      body: { error: { code: 'validation_failed', message: 'batch validation failed', details: { errors } } },
    }
  }
  const verify = body.verify === true || body.promote_verified === true
  for (const op of proposal.payload.operations) {
    const kind = entityKindOf(op)
    const id = opId(op)
    if (!kind || !id) continue
    const live = stores.find(kind, id)
    if (!live) continue
    const next = structuredClone(op.data) as ReviseableEntity & Record<string, unknown>
    next.visibility = 'public'
    next.owner = structuredClone(live.owner)
    delete next.can
    if ('updated_at' in next) next.updated_at = now
    if (verify && (kind === 'knowledge_card' || kind === 'question_card')) {
      next.verification = 'verified'
    }
    if (kind === 'knowledge_card' || kind === 'note') next.status = 'published'
    stores.store(kind, next)
  }
  proposal.status = 'approved'
  proposal.reviewed_by_name = persona.display_name
  proposal.reviewed_at = now
  proposal.updated_at = now
  return { status: 200, body: presentProposal(proposal, stores) }
}

export function rejectRequest(
  persona: MockPersona,
  stores: ReviewStores,
  proposal: Proposal,
  body: { review_note?: unknown },
  now: string,
): ReviewResult {
  const gate = decisionGate(persona, proposal, 'reject')
  if (gate) return gate
  const note = typeof body.review_note === 'string' ? body.review_note.trim() : ''
  if (!note) return error('invalid_request', 'review_note: cannot be empty', 400)
  proposal.status = 'rejected'
  proposal.review_note = note
  proposal.reviewed_by_name = persona.display_name
  proposal.reviewed_at = now
  proposal.updated_at = now
  return { status: 200, body: presentProposal(proposal, stores) }
}

export function withdrawRequest(
  persona: MockPersona,
  stores: ReviewStores,
  proposal: Proposal,
  now: string,
): ReviewResult {
  if (!mine(proposal, persona)) {
    return error('forbidden', 'only the sender can withdraw a request', 403)
  }
  if (proposal.status !== 'pending') return error('conflict', 'request is not pending', 409)
  proposal.status = 'withdrawn'
  proposal.updated_at = now
  return { status: 200, body: presentProposal(proposal, stores) }
}
