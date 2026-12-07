import type { BatchOperation, EntityVersion, ReviseEntityKind, ReviseableEntity } from '../api/types'
import { diffOperation, type FieldDiff } from '../triage/diff.ts'

/**
 * Version history for one record. The mock handler keeps the trail; this
 * module only reads it, so the panel and its tests share one shape.
 */
export function entityOperation(
  kind: ReviseEntityKind,
  data: ReviseableEntity,
): BatchOperation {
  return { op: kind, id: data.id, data } as BatchOperation
}

/** Field-by-field difference between a version and the one before it. */
export function versionDiff(
  versions: EntityVersion[],
  version: number,
  cardTitle: (cardId: string) => string = (id) => id,
): FieldDiff[] {
  const current = versions.find((entry) => entry.version === version)
  if (!current) return []
  const previous = versions.find((entry) => entry.version === version - 1)
  const before = previous?.data ?? emptyRecord(current)
  return diffOperation(
    entityOperation(current.kind, before),
    entityOperation(current.kind, current.data),
    cardTitle,
  )
}

function emptyRecord(version: EntityVersion): ReviseableEntity {
  const base = structuredClone(version.data) as unknown as Record<string, unknown>
  for (const key of Object.keys(base)) {
    const value = base[key]
    if (typeof value === 'string') base[key] = ''
    else if (Array.isArray(value)) base[key] = []
    else if (value && typeof value === 'object') base[key] = {}
  }
  return base as unknown as ReviseableEntity
}

/** True when the trail ends at this version: restoring it changes nothing. */
export function isCurrentVersion(versions: EntityVersion[], version: number): boolean {
  if (versions.length === 0) return false
  return Math.max(...versions.map((entry) => entry.version)) === version
}

/** The server-side trail, newest first, as the history panel shows it. */
export function sortedVersions(versions: EntityVersion[]): EntityVersion[] {
  return [...versions].sort((a, b) => b.version - a.version)
}
