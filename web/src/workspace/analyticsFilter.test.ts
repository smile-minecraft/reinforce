import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { SubjectGroup } from '../api/types.ts'
import {
  ANALYTICS_GROUP_PARAM,
  ANALYTICS_SUBJECT_PARAM,
  applyAnalyticsFilter,
  analyticsFilterParams,
  normalizeSubjects,
  parseAnalyticsFilter,
  resolveAnalyticsSubjects,
  weaknessPath,
  weaknessQueryKey,
  type AnalyticsFilter,
} from './analyticsFilter.ts'

function group(
  id: string,
  name: string,
  parent_id: string | null,
  subjects: string[],
): SubjectGroup {
  return {
    id,
    parent_id,
    name,
    sort_order: 0,
    subjects,
    created_at: '2026-01-01T00:00:00.000000Z',
    updated_at: '2026-01-01T00:00:00.000000Z',
  }
}

const GROUPS: SubjectGroup[] = [
  group('g-science', 'Science', null, ['physics']),
  group('g-heat', 'Heat', 'g-science', ['thermodynamics']),
  group('g-chem', 'Chemistry', null, ['chemistry']),
]

describe('parseAnalyticsFilter', () => {
  it('reads no filter as all subjects', () => {
    assert.deepEqual(parseAnalyticsFilter(''), { kind: 'all' })
    assert.deepEqual(parseAnalyticsFilter('?limit=20'), { kind: 'all' })
    assert.deepEqual(parseAnalyticsFilter(new URLSearchParams()), { kind: 'all' })
  })

  it('reads a single subject', () => {
    assert.deepEqual(parseAnalyticsFilter('?subject=physics'), {
      kind: 'subject',
      subject: 'physics',
    })
    assert.deepEqual(parseAnalyticsFilter('subject=chemistry'), {
      kind: 'subject',
      subject: 'chemistry',
    })
  })

  it('reads a subject group', () => {
    assert.deepEqual(parseAnalyticsFilter('?group=g-science'), {
      kind: 'group',
      groupId: 'g-science',
    })
  })

  it('lets the group win when a link carries both parameters', () => {
    assert.deepEqual(parseAnalyticsFilter('?subject=physics&group=g-science'), {
      kind: 'group',
      groupId: 'g-science',
    })
  })

  it('trims values and treats blanks as absent', () => {
    assert.deepEqual(parseAnalyticsFilter('?subject=%20physics%20'), {
      kind: 'subject',
      subject: 'physics',
    })
    assert.deepEqual(parseAnalyticsFilter('?subject=&group='), { kind: 'all' })
    assert.deepEqual(parseAnalyticsFilter('?group=%20&subject=physics'), {
      kind: 'subject',
      subject: 'physics',
    })
  })
})

describe('analytics filter parameters', () => {
  const cases: AnalyticsFilter[] = [
    { kind: 'all' },
    { kind: 'group', groupId: 'g-science' },
    { kind: 'subject', subject: 'physics' },
  ]

  it('round-trips filter to params to filter', () => {
    for (const filter of cases) {
      assert.deepEqual(parseAnalyticsFilter(analyticsFilterParams(filter)), filter)
    }
  })

  it('leaves unrelated parameters alone when switching', () => {
    const current = new URLSearchParams('mock=1&subject=physics')
    const next = applyAnalyticsFilter(current, { kind: 'group', groupId: 'g-chem' })
    assert.equal(next.get('mock'), '1')
    assert.equal(next.get(ANALYTICS_GROUP_PARAM), 'g-chem')
    assert.equal(next.get(ANALYTICS_SUBJECT_PARAM), null)
    assert.equal(current.get(ANALYTICS_SUBJECT_PARAM), 'physics')
  })

  it('drops both parameters for the all-subjects filter', () => {
    const current = new URLSearchParams('group=g-science&subject=physics&mock=1')
    const next = applyAnalyticsFilter(current, { kind: 'all' })
    assert.deepEqual(parseAnalyticsFilter(next), { kind: 'all' })
    assert.equal(next.get('mock'), '1')
    assert.equal(next.toString(), 'mock=1')
  })
})

describe('normalizeSubjects', () => {
  it('trims, de-duplicates and sorts', () => {
    assert.deepEqual(normalizeSubjects([' physics ', 'chemistry', 'physics', '']), [
      'chemistry',
      'physics',
    ])
  })

  it('reads missing and empty scopes alike', () => {
    assert.deepEqual(normalizeSubjects(), [])
    assert.deepEqual(normalizeSubjects([]), [])
    assert.deepEqual(normalizeSubjects([' ', '']), [])
  })
})

describe('weaknessPath', () => {
  it('keeps the legacy URL when no subjects are given', () => {
    assert.equal(weaknessPath(), '/api/study/weakness?limit=20')
    assert.equal(weaknessPath(10), '/api/study/weakness?limit=10')
    assert.equal(weaknessPath(10, undefined), '/api/study/weakness?limit=10')
    assert.equal(weaknessPath(10, []), '/api/study/weakness?limit=10')
  })

  it('repeats the subject parameter once per subject, sorted', () => {
    assert.equal(
      weaknessPath(20, ['physics']),
      '/api/study/weakness?limit=20&subject=physics',
    )
    assert.equal(
      weaknessPath(20, ['physics', 'chemistry', 'physics']),
      '/api/study/weakness?limit=20&subject=chemistry&subject=physics',
    )
  })

  it('encodes subject names', () => {
    assert.equal(
      weaknessPath(20, ['earth science']),
      '/api/study/weakness?limit=20&subject=earth+science',
    )
  })
})

describe('weaknessQueryKey', () => {
  it('keeps the legacy key when no subjects are given', () => {
    assert.deepEqual(weaknessQueryKey(), ['study', 'weakness', 20])
    assert.deepEqual(weaknessQueryKey(10), ['study', 'weakness', 10])
    assert.deepEqual(weaknessQueryKey(10, undefined), ['study', 'weakness', 10])
    assert.deepEqual(weaknessQueryKey(10, []), ['study', 'weakness', 10])
  })

  it('includes the sorted subjects so scopes never share a cache entry', () => {
    assert.deepEqual(weaknessQueryKey(20, ['physics']), ['study', 'weakness', 20, ['physics']])
    assert.deepEqual(
      weaknessQueryKey(20, ['physics', 'chemistry']),
      weaknessQueryKey(20, ['chemistry', 'physics', 'physics']),
    )
    assert.notDeepEqual(weaknessQueryKey(20, ['physics']), weaknessQueryKey(20))
    assert.notDeepEqual(
      weaknessQueryKey(20, ['physics']),
      weaknessQueryKey(20, ['chemistry']),
    )
    assert.notDeepEqual(
      weaknessQueryKey(20, ['physics']),
      weaknessQueryKey(10, ['physics']),
    )
  })
})

describe('resolveAnalyticsSubjects', () => {
  it('reads all as the unscoped report', () => {
    assert.equal(resolveAnalyticsSubjects({ kind: 'all' }, GROUPS), undefined)
  })

  it('reads a single subject as just itself', () => {
    assert.deepEqual(
      resolveAnalyticsSubjects({ kind: 'subject', subject: 'chemistry' }, GROUPS),
      ['chemistry'],
    )
  })

  it('reads a group as its own and descendant subjects', () => {
    assert.deepEqual(
      resolveAnalyticsSubjects({ kind: 'group', groupId: 'g-science' }, GROUPS),
      ['physics', 'thermodynamics'],
    )
    assert.deepEqual(
      resolveAnalyticsSubjects({ kind: 'group', groupId: 'g-heat' }, GROUPS),
      ['thermodynamics'],
    )
  })

  it('reads an unknown or subject-less group as an empty scope, not all', () => {
    assert.deepEqual(
      resolveAnalyticsSubjects({ kind: 'group', groupId: 'g-missing' }, GROUPS),
      [],
    )
    assert.deepEqual(
      resolveAnalyticsSubjects({ kind: 'group', groupId: 'g-science' }, []),
      [],
    )
  })
})
