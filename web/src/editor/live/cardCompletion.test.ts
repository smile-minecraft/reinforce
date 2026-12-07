import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { embedTargetFor, rankCardMatches, resolveEmbedTarget } from './cardCompletion.ts'

const CARDS = [
  { id: 'c1', title: 'Triple point', subject: 'physics' },
  { id: 'c2', title: 'Critical point', subject: 'physics' },
  { id: 'c3', title: 'Point groups', subject: 'chemistry' },
  { id: 'c4', title: 'Critical point', subject: 'chemistry' },
]

describe('card embed completion', () => {
  it('ranks titles that start with the query before titles that contain it', () => {
    assert.deepEqual(
      rankCardMatches(CARDS, 'point').map((card) => card.id),
      ['c3', 'c1', 'c2', 'c4'],
    )
    assert.deepEqual(rankCardMatches(CARDS, 'TRI').map((card) => card.id), ['c1'])
  })

  it('embeds by title when it is unique and by id otherwise', () => {
    assert.equal(embedTargetFor(CARDS[0], CARDS), 'Triple point')
    assert.equal(embedTargetFor(CARDS[1], CARDS), 'c2')
  })

  it('resolves embeds by id, then by unique title', () => {
    assert.equal(resolveEmbedTarget(CARDS, 'c4')?.subject, 'chemistry')
    assert.equal(resolveEmbedTarget(CARDS, 'Triple point')?.id, 'c1')
    assert.equal(resolveEmbedTarget(CARDS, 'Critical point'), null)
    assert.equal(resolveEmbedTarget(CARDS, 'Missing'), null)
  })
})
