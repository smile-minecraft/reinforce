import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { Proposal } from '../api/types.ts'
import { getProposalSummaryTitle, isOwnProposal, submitterOf } from './proposalHelpers.ts'

function proposal(fields: Partial<Proposal>): Proposal {
  return {
    id: 'p1',
    target: { note: 'n1' },
    payload: {
      operations: [
        { op: 'knowledge_card', id: 'c1', data: { id: 'c1', title: 'Bundled card' } as never },
        { op: 'note', id: 'n1', data: { id: 'n1', title: 'The note' } as never },
      ],
    },
    submitted_by: 'agent:ingestor',
    status: 'pending',
    review_note: null,
    created_at: '',
    updated_at: '',
    sync_cursor: 0,
    ...fields,
  }
}

describe('request helpers', () => {
  it('names a request after its target, not the cards it brings along', () => {
    assert.equal(getProposalSummaryTitle(proposal({})), 'The note')
  })

  it('never shows an account id as a name', () => {
    const uuid = '01a21714-0000-7000-8000-0000000000a1'
    assert.deepEqual(submitterOf(proposal({ submitted_by: `user:${uuid}` })), {
      id: uuid,
      display_name: '',
      via_token: false,
    })
    assert.deepEqual(submitterOf(proposal({ submitted_by: 'agent:ingestor' })), {
      id: 'agent:ingestor',
      display_name: 'ingestor',
      via_token: true,
    })
    const sent = proposal({ submitted_by: { id: uuid, display_name: 'Avery', via_token: true } })
    assert.equal(submitterOf(sent).display_name, 'Avery')
    assert.equal(isOwnProposal(sent, uuid), true)
    assert.equal(isOwnProposal(sent, 'someone-else'), false)
  })
})
