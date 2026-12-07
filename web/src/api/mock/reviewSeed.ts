import type { BatchOperation, KnowledgeCard, Note, Proposal } from '../types'
import { MOCK_PERSONAS, ownerOf, SEED_IDS } from './library.ts'

/**
 * Review scenarios for the publish flow. Avery owns private drafts to push,
 * one request that was turned down and one she took back. Blake has a request
 * that went stale because he kept editing, and his agent asks to change a
 * card that is already public.
 */
export const REVIEW_SEED_IDS = {
  averyNote: '01a21714-c98d-7000-9000-0000000000a4',
  averyRuleCard: '01a21714-c98d-7000-9000-0000000000a5',
  averyFreedomCard: '01a21714-c98d-7000-9000-0000000000a6',
  averySlopeCard: '01a21714-c98d-7000-9000-0000000000a7',
  averyVaporCard: '01a21714-c98d-7000-9000-0000000000a8',
  rejectedRequest: '01a21714-d300-7000-8000-000000000001',
  withdrawnRequest: '01a21714-d300-7000-8000-000000000002',
  outdatedRequest: '01a21714-d300-7000-8000-000000000003',
  changeRequest: '01a21714-d300-7000-8000-000000000004',
  /** A public card the change request edits. */
  changedCard: '01a21714-c98d-716e-9b53-ead7c8ee810f',
} as const

const avery = ownerOf(MOCK_PERSONAS['user-a'])
const blake = ownerOf(MOCK_PERSONAS['user-b'])
const DRAFTED_AT = '2026-11-28T09:00:00.000Z'

function privateCard(
  id: string,
  title: string,
  blocks: KnowledgeCard['blocks'],
  topics: string[] = [],
  updatedAt = DRAFTED_AT,
): KnowledgeCard {
  return {
    id,
    subject: 'chemistry',
    topics,
    title,
    blocks,
    anchor_ids: [],
    status: 'draft',
    verification: 'unchecked',
    unsure_count: 0,
    metadata: {},
    created_at: DRAFTED_AT,
    updated_at: updatedAt,
    visibility: 'private',
    owner: { ...avery },
  }
}

export function seedReviewCards(): KnowledgeCard[] {
  return [
    privateCard(
      REVIEW_SEED_IDS.averyRuleCard,
      'Gibbs phase rule',
      [
        {
          type: 'markdown',
          text: 'The number of intensive variables you can change freely is set by how many components and phases are present.',
        },
        { type: 'math', latex: 'F = C - P + 2', display: true },
      ],
      ['phase rule'],
    ),
    privateCard(REVIEW_SEED_IDS.averyFreedomCard, 'Freedom at the triple point', [
      {
        type: 'markdown',
        text: 'Water at its triple point has one component and three phases, so **F = 0**: neither temperature nor pressure can move.',
      },
    ]),
    privateCard(REVIEW_SEED_IDS.averySlopeCard, 'Clausius–Clapeyron slope', [
      {
        type: 'markdown',
        text: 'The slope of a phase boundary is the latent heat over the temperature times the volume change.',
      },
      { type: 'math', latex: '\\frac{dP}{dT} = \\frac{L}{T\\,\\Delta V}', display: true },
    ]),
    privateCard(REVIEW_SEED_IDS.averyVaporCard, 'Vapor pressure basics', [
      { type: 'markdown', text: 'Vapor pressure rises with temperature until it reaches the outside pressure.' },
    ]),
  ]
}

export function seedReviewNotes(): Note[] {
  return [
    {
      id: REVIEW_SEED_IDS.averyNote,
      subject: 'chemistry',
      title: 'Phase rule notes',
      outline: [
        {
          type: 'section',
          heading: 'Counting degrees of freedom',
          intro_markdown: 'Start from the rule, then check it at the one point where it gives zero.',
          children: [
            { type: 'card_ref', card_id: REVIEW_SEED_IDS.averyRuleCard },
            { type: 'card_ref', card_id: REVIEW_SEED_IDS.averyFreedomCard },
          ],
        },
        {
          type: 'section',
          heading: 'Already public',
          intro_markdown: 'Blake’s public card stays as it is; only my private cards go along.',
          children: [{ type: 'card_ref', card_id: SEED_IDS.blakePublicCard }],
        },
      ],
      view_settings: {},
      status: 'draft',
      created_at: DRAFTED_AT,
      updated_at: DRAFTED_AT,
      visibility: 'private',
      owner: { ...avery },
    },
  ]
}

/** A snapshot as a publish request carries it: public, without `can`. */
export function publicSnapshot<T extends { visibility?: unknown; can?: unknown }>(entity: T): T {
  const copy = structuredClone(entity)
  delete copy.can
  copy.visibility = 'public'
  return copy
}

function request(
  id: string,
  target: Proposal['target'],
  operations: BatchOperation[],
  fields: Partial<Proposal>,
): Proposal {
  return {
    id,
    target,
    kind: 'publish_request',
    payload: { format: 'reinforce_batch_v1', operations },
    base_payload: null,
    submitted_by: { id: avery.id, display_name: avery.display_name, via_token: false },
    status: 'pending',
    review_note: null,
    reviewed_by_name: null,
    reviewed_at: null,
    created_at: DRAFTED_AT,
    updated_at: DRAFTED_AT,
    sync_cursor: 400,
    ...fields,
  }
}

/**
 * Requests that need records from the shared stores (Blake's private pair and
 * a public card), so the handler passes them in.
 */
export function seedReviewRequests(stores: {
  cards: KnowledgeCard[]
  notes: Note[]
}): Proposal[] {
  const card = (id: string) => stores.cards.find((item) => item.id === id)
  const note = (id: string) => stores.notes.find((item) => item.id === id)
  const requests: Proposal[] = []
  const casey = MOCK_PERSONAS.contributor.display_name

  const slope = card(REVIEW_SEED_IDS.averySlopeCard)
  if (slope) {
    requests.push(
      request(
        REVIEW_SEED_IDS.rejectedRequest,
        { knowledge_card: slope.id },
        [{ op: 'knowledge_card', id: slope.id, data: publicSnapshot(slope) }],
        {
          status: 'rejected',
          review_note:
            'Say which boundary this is for: on water’s melting curve ΔV is negative, so the slope is too. Add the textbook page you used.',
          reviewed_by_name: casey,
          reviewed_at: '2026-11-29T10:30:00.000Z',
          updated_at: '2026-11-29T10:30:00.000Z',
          sync_cursor: 401,
        },
      ),
    )
  }

  const vapor = card(REVIEW_SEED_IDS.averyVaporCard)
  if (vapor) {
    requests.push(
      request(
        REVIEW_SEED_IDS.withdrawnRequest,
        { knowledge_card: vapor.id },
        [{ op: 'knowledge_card', id: vapor.id, data: publicSnapshot(vapor) }],
        { status: 'withdrawn', updated_at: '2026-11-29T08:00:00.000Z', sync_cursor: 402 },
      ),
    )
  }

  // Blake sent his private note, then kept editing the card inside it.
  const blakeNote = note(SEED_IDS.blakePrivateNote)
  const blakeCard = card(SEED_IDS.blakePrivateCard)
  if (blakeNote && blakeCard) {
    const staleCard = publicSnapshot(blakeCard)
    staleCard.updated_at = '2026-11-19T08:00:00.000Z'
    staleCard.blocks = [{ type: 'markdown', text: 'Only Blake can read this card (first draft).' }]
    requests.push(
      request(
        REVIEW_SEED_IDS.outdatedRequest,
        { note: blakeNote.id },
        [
          { op: 'knowledge_card', id: blakeCard.id, data: staleCard },
          { op: 'note', id: blakeNote.id, data: publicSnapshot(blakeNote) },
        ],
        {
          submitted_by: { id: blake.id, display_name: blake.display_name, via_token: false },
          created_at: '2026-11-19T08:05:00.000Z',
          updated_at: '2026-11-19T08:05:00.000Z',
          sync_cursor: 403,
        },
      ),
    )
  }

  // Blake's agent proposes an edit to a card that is already public.
  const target = card(REVIEW_SEED_IDS.changedCard)
  if (target) {
    const before = publicSnapshot(target)
    const after = structuredClone(before)
    after.title = `${before.title}（補上凝固）`
    after.topics = [...before.topics, 'freezing']
    after.blocks = after.blocks.map((block) =>
      block.type === 'markdown'
        ? {
            ...block,
            text: block.text
              .replace('| 凝華 | 放熱 | 蒸氣直接變成霜 |', '| 凝固 | 放熱 | 水結成冰 |\n| 凝華 | 放熱 | 蒸氣直接變成霜 |')
              .replace('都需要吸收潛熱', '都要吸收潛熱'),
          }
        : block,
    )
    requests.push(
      request(
        REVIEW_SEED_IDS.changeRequest,
        { knowledge_card: target.id },
        [{ op: 'knowledge_card', id: target.id, data: after }],
        {
          base_payload: {
            format: 'reinforce_batch_v1',
            operations: [{ op: 'knowledge_card', id: target.id, data: before }],
          },
          submitted_by: { id: blake.id, display_name: blake.display_name, via_token: true },
          created_at: '2026-11-30T07:40:00.000Z',
          updated_at: '2026-11-30T07:40:00.000Z',
          sync_cursor: 404,
        },
      ),
    )
  }
  return requests
}
