import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { KnowledgeCard, Note } from '../api/types.ts'
import { publishBundle } from './publishBundle.ts'

const me = { id: 'me', display_name: 'Me' }
const other = { id: 'other', display_name: 'Other' }

function card(id: string, visibility: 'private' | 'public', owner = me): KnowledgeCard {
  return {
    id,
    subject: 's',
    topics: [],
    title: id,
    blocks: [{ type: 'image', resource_id: `res-${id}` }],
    anchor_ids: [],
    status: 'draft',
    verification: 'unchecked',
    unsure_count: 0,
    metadata: {},
    created_at: '',
    updated_at: '',
    visibility,
    owner,
  }
}

describe('publishBundle', () => {
  it('takes the owner’s private cards and resources a note uses, and nothing else', () => {
    const cards = new Map(
      [card('mine', 'private'), card('shared', 'public'), card('theirs', 'private', other)].map(
        (c) => [c.id, c],
      ),
    )
    const note: Note = {
      id: 'n',
      subject: 's',
      title: 'n',
      outline: [
        {
          type: 'section',
          heading: 'h',
          intro_markdown: null,
          children: [
            { type: 'card_ref', card_id: 'mine' },
            { type: 'card_ref', card_id: 'shared' },
          ],
        },
        { type: 'card_ref', card_id: 'theirs' },
        { type: 'card_ref', card_id: 'mine' },
      ],
      view_settings: {},
      status: 'draft',
      created_at: '',
      updated_at: '',
    }
    const resources = new Map([
      ['res-mine', { id: 'res-mine', visibility: 'private' as const, owner: me }],
      ['res-shared', { id: 'res-shared', visibility: 'private' as const, owner: me }],
    ])
    const bundle = publishBundle(
      { kind: 'note', data: note },
      'me',
      (id) => cards.get(id) ?? null,
      (id) => resources.get(id) ?? null,
    )
    assert.deepEqual(bundle.cardIds, ['mine'])
    assert.deepEqual(bundle.resourceIds, ['res-mine', 'res-shared'])
  })
})
