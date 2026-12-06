import type { KnowledgeCard, Note } from '../types'
import { MOCK_PERSONAS, type MockFolder, ownerOf, SEED_IDS } from './library.ts'

const SEEDED_AT = '2026-11-20T08:00:00.000Z'
const blake = ownerOf(MOCK_PERSONAS['user-b'])

/**
 * Blake owns one approved public card and note, plus private drafts. Avery,
 * the other learner, must see the public pair without an edit button and must
 * never see the private pair.
 */
export function seedLibraryCards(): KnowledgeCard[] {
  return [
    {
      id: SEED_IDS.blakePublicCard,
      subject: 'physics',
      topics: ['phase'],
      title: 'Triple point',
      blocks: [
        {
          type: 'markdown',
          text: 'The **triple point** is the one temperature and pressure where solid, liquid and gas coexist.',
        },
        { type: 'math', latex: 'T_{tp} = 273.16\\,\\mathrm{K}', display: true },
      ],
      anchor_ids: [],
      status: 'published',
      verification: 'unchecked',
      unsure_count: 0,
      metadata: {},
      created_at: SEEDED_AT,
      updated_at: SEEDED_AT,
      visibility: 'public',
      owner: { ...blake },
    },
    {
      id: SEED_IDS.blakePrivateCard,
      subject: 'chemistry',
      topics: [],
      title: 'Blake private card',
      blocks: [{ type: 'markdown', text: 'Only Blake can read this card.' }],
      anchor_ids: [],
      status: 'draft',
      verification: 'unchecked',
      unsure_count: 0,
      metadata: {},
      created_at: SEEDED_AT,
      updated_at: SEEDED_AT,
      visibility: 'private',
      owner: { ...blake },
    },
  ]
}

export function seedLibraryNotes(): Note[] {
  return [
    {
      id: SEED_IDS.blakePublicNote,
      subject: 'physics',
      title: 'Phase boundaries (Blake)',
      outline: [
        {
          type: 'section',
          heading: 'Where phases meet',
          intro_markdown: 'Every curve on a phase diagram is a boundary between two phases.',
          children: [{ type: 'card_ref', card_id: SEED_IDS.blakePublicCard }],
        },
      ],
      view_settings: {},
      status: 'published',
      created_at: SEEDED_AT,
      updated_at: SEEDED_AT,
      visibility: 'public',
      owner: { ...blake },
    },
    {
      id: SEED_IDS.blakePrivateNote,
      subject: 'chemistry',
      title: 'Blake private note',
      outline: [{ type: 'card_ref', card_id: SEED_IDS.blakePrivateCard }],
      view_settings: {},
      status: 'draft',
      created_at: SEEDED_AT,
      updated_at: SEEDED_AT,
      visibility: 'private',
      owner: { ...blake },
    },
  ]
}

export function seedLibraryFolders(): MockFolder[] {
  return [
    {
      id: SEED_IDS.blakeFolder,
      parent_id: null,
      name: 'Blake drafts',
      sort_order: 0,
      subjects: ['chemistry'],
      created_at: SEEDED_AT,
      updated_at: SEEDED_AT,
      owner_user_id: MOCK_PERSONAS['user-b'].user_id,
    },
  ]
}
