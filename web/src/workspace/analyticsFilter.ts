import type { SubjectGroup } from '../api/types'
import { resolveGroupSubjects } from './workspaceLogic.ts'

/**
 * The analytics page filter, kept in the URL so a reload or a shared link
 * lands on the same scope. Exactly one of the two parameters is ever set:
 * group=<id> for a subject group (its own subjects plus every descendant
 * group's), or subject=<name> for a single subject. No parameter means
 * every subject, which is also the server's unscoped report.
 */
export type AnalyticsFilter =
  | { kind: 'all' }
  | { kind: 'group'; groupId: string }
  | { kind: 'subject'; subject: string }

export const ANALYTICS_GROUP_PARAM = 'group'
export const ANALYTICS_SUBJECT_PARAM = 'subject'

function cleaned(value: string | null): string {
  return value?.trim() ?? ''
}

function toParams(params: URLSearchParams | string): URLSearchParams {
  if (params instanceof URLSearchParams) return params
  const query = params.startsWith('?') ? params.slice(1) : params
  return new URLSearchParams(query)
}

/**
 * Reads the filter from a query string. A group wins when a hand-edited link
 * carries both parameters, so the scope is never ambiguous; blank values
 * count as absent.
 */
export function parseAnalyticsFilter(params: URLSearchParams | string): AnalyticsFilter {
  const search = toParams(params)
  const groupId = cleaned(search.get(ANALYTICS_GROUP_PARAM))
  if (groupId) return { kind: 'group', groupId }
  const subject = cleaned(search.get(ANALYTICS_SUBJECT_PARAM))
  if (subject) return { kind: 'subject', subject }
  return { kind: 'all' }
}

/** The query parameters for one filter; empty for all subjects. */
export function analyticsFilterParams(filter: AnalyticsFilter): URLSearchParams {
  const params = new URLSearchParams()
  if (filter.kind === 'group') params.set(ANALYTICS_GROUP_PARAM, filter.groupId)
  else if (filter.kind === 'subject') params.set(ANALYTICS_SUBJECT_PARAM, filter.subject)
  return params
}

/**
 * A copy of the current parameters with the filter replaced. Unrelated
 * parameters survive; the other filter parameter never does, whichever
 * direction the switch goes.
 */
export function applyAnalyticsFilter(
  current: URLSearchParams,
  filter: AnalyticsFilter,
): URLSearchParams {
  const next = new URLSearchParams(current)
  next.delete(ANALYTICS_GROUP_PARAM)
  next.delete(ANALYTICS_SUBJECT_PARAM)
  for (const [key, value] of analyticsFilterParams(filter)) next.set(key, value)
  return next
}

function compareText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0
}

/**
 * Subject scopes as one canonical list: trimmed, de-duplicated, sorted.
 * The weakness query key and the request URL both go through here, so the
 * same scope always produces the same key and the same repeated subject
 * parameters regardless of the order a caller collected them in.
 */
export function normalizeSubjects(subjects?: readonly string[] | null): string[] {
  if (!subjects) return []
  const seen = new Set<string>()
  for (const raw of subjects) {
    const subject = raw.trim()
    if (subject) seen.add(subject)
  }
  return Array.from(seen).sort(compareText)
}

/**
 * The weakness report URL. Without subjects it is byte-for-byte the URL the
 * unfiltered report has always used; with subjects, each one rides along as
 * its own repeated subject parameter, the shape the server reads.
 */
export function weaknessPath(limit = 20, subjects?: readonly string[]): string {
  const params = new URLSearchParams()
  params.set('limit', String(limit))
  for (const subject of normalizeSubjects(subjects)) params.append('subject', subject)
  return '/api/study/weakness?' + params.toString()
}

/**
 * The weakness query key. An unscoped report keeps the exact legacy key;
 * a scoped one appends the sorted subjects, so two scopes never share a
 * cache entry and switching scope cannot render the previous scope's rows
 * (there is deliberately no placeholder data).
 */
export function weaknessQueryKey(limit = 20, subjects?: readonly string[]) {
  const normalized = normalizeSubjects(subjects)
  if (normalized.length === 0) return ['study', 'weakness', limit] as const
  return ['study', 'weakness', limit, normalized] as const
}

/**
 * The subjects a filter stands for: undefined for all (the unscoped
 * report), the single subject, or every subject the group resolves to —
 * an empty array when the group names none, which callers treat as an
 * empty report rather than all.
 */
export function resolveAnalyticsSubjects(
  filter: AnalyticsFilter,
  groups: readonly SubjectGroup[],
): string[] | undefined {
  switch (filter.kind) {
    case 'all':
      return undefined
    case 'subject':
      return [filter.subject]
    case 'group':
      return resolveGroupSubjects([...groups], filter.groupId)
  }
}
