import type {
  ContentOwner,
  EntityVersion,
  ReviseEntityKind,
  ReviseableEntity,
} from '../types'
import type { MockPersona } from './library.ts'

/**
 * Mock version trail. Every applied write appends one entry; a restore
 * writes the chosen snapshot back as a brand-new version, never a rewrite.
 */
export interface VersionStores {
  versions: EntityVersion[]
}

export function emptyVersionStores(): VersionStores {
  return { versions: [] }
}

export type VersionGate =
  | { ok: true }
  | { ok: false; status: number; code: string; message: string }

/** History is public reading material; restoring is not. Admins only. */
export function restoreGate(persona: MockPersona): VersionGate {
  if (persona.role !== 'admin') {
    return { ok: false, status: 403, code: 'forbidden', message: 'only an administrator can restore a version' }
  }
  return { ok: true }
}

export function recordVersion(
  stores: VersionStores,
  persona: MockPersona,
  kind: ReviseEntityKind,
  data: ReviseableEntity,
  source: EntityVersion['source'],
  now: string,
  restoredFrom: number | null = null,
  viaToken = false,
): EntityVersion {
  const prior = stores.versions.filter((entry) => entry.kind === kind && entry.id === data.id)
  const entry: EntityVersion = {
    version: prior.length + 1,
    kind,
    id: data.id,
    data: structuredClone(data),
    actor: { id: persona.user_id, display_name: persona.display_name },
    via_token: viaToken,
    source,
    restored_from: restoredFrom,
    created_at: now,
  }
  stores.versions.push(entry)
  return entry
}

export function listVersions(stores: VersionStores, kind: ReviseEntityKind, id: string): EntityVersion[] {
  return stores.versions
    .filter((entry) => entry.kind === kind && entry.id === id)
    .sort((a, b) => b.version - a.version)
    .map((entry) => structuredClone(entry))
}

export function findVersion(
  stores: VersionStores,
  kind: ReviseEntityKind,
  id: string,
  version: number,
): EntityVersion | null {
  const found = stores.versions.find(
    (entry) => entry.kind === kind && entry.id === id && entry.version === version,
  )
  return found ? structuredClone(found) : null
}

export function actorOf(persona: MockPersona): ContentOwner {
  return { id: persona.user_id, display_name: persona.display_name }
}
