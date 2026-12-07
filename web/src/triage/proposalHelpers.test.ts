import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { Proposal } from '../api/types.ts'
import { formatByteSize, formatDateTime, formatDateTimeFull } from '../lib/format.ts'
import { formatShortTimestamp, getProposalSummaryTitle, isOwnProposal, submitterOf } from './proposalHelpers.ts'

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

describe('interface-language date and number formatting', () => {
  const iso = '2026-11-26T12:00:00Z'

  it('formats short timestamps by the interface language, not the browser language', () => {
    const date = new Date(iso)
    const expectedZh = new Intl.DateTimeFormat('zh-TW', {
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    }).format(date)
    const expectedEn = new Intl.DateTimeFormat('en', {
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    }).format(date)

    assert.equal(formatShortTimestamp(iso, 'zh-TW'), expectedZh)
    assert.equal(formatShortTimestamp(iso, 'en'), expectedEn)
    assert.notEqual(expectedZh, expectedEn)
    assert.equal(formatDateTime(iso, 'zh-TW'), formatShortTimestamp(iso, 'zh-TW'))
    assert.equal(formatShortTimestamp('not-a-date', 'zh-TW'), 'not-a-date')
  })

  it('formats full date-times (access invites) by the interface language', () => {
    const date = new Date(iso)
    const expectedZh = new Intl.DateTimeFormat('zh-TW', {
      dateStyle: 'medium',
      timeStyle: 'short',
    }).format(date)
    const expectedEn = new Intl.DateTimeFormat('en', {
      dateStyle: 'medium',
      timeStyle: 'short',
    }).format(date)

    assert.equal(formatDateTimeFull(iso, 'zh-TW'), expectedZh)
    assert.equal(formatDateTimeFull(iso, 'en'), expectedEn)
    assert.notEqual(expectedZh, expectedEn)
    assert.equal(formatDateTimeFull(null, 'zh-TW'), '-')
    assert.equal(formatDateTimeFull(undefined, 'en'), '-')
    assert.equal(formatDateTimeFull('bogus', 'en'), 'bogus')
  })

  it('formats byte sizes with the interface language grouping', () => {
    const labels = { b: 'B', kb: 'KB', mb: 'MB' }
    assert.equal(formatByteSize(512, 'zh-TW', labels), '512 B')
    assert.equal(formatByteSize(1536, 'en', labels), '1.5 KB')
    assert.equal(formatByteSize(1536, 'zh-TW', labels), '1.5 KB')
    assert.equal(formatByteSize(5 * 1024 * 1024, 'en', labels), '5 MB')
  })
})

