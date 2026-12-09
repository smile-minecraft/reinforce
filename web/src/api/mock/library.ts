import type {
  ContentAccess,
  ContentCan,
  ContentOwner,
  LibraryEntityKind,
  LibraryEntry,
  LibraryFolder,
  LibraryTree,
  UserRole,
  Visibility,
} from '../types'

/**
 * Mock accounts for the permissions v2 contract: two learners, a contributor
 * and an administrator. The roles follow the contract table, not the legacy
 * owner/reviewer ladder; `legacyRole` only feeds screens that still read the
 * old session role (navigation for triage and access management).
 */
export type MockAccountRole = 'user' | 'contributor' | 'admin'

export interface MockPersona {
  id: MockPersonaId
  user_id: string
  display_name: string
  role: MockAccountRole
  legacyRole: UserRole
}

export const MOCK_PERSONA_IDS = ['user-a', 'user-b', 'contributor', 'admin'] as const
export type MockPersonaId = (typeof MOCK_PERSONA_IDS)[number]

export const MOCK_PERSONAS: Record<MockPersonaId, MockPersona> = {
  'user-a': {
    id: 'user-a',
    user_id: '01a21714-0000-7000-8000-0000000000a1',
    display_name: 'Avery',
    role: 'user',
    legacyRole: 'user',
  },
  'user-b': {
    id: 'user-b',
    user_id: '01a21714-0000-7000-8000-0000000000b2',
    display_name: 'Blake',
    role: 'user',
    legacyRole: 'user',
  },
  contributor: {
    id: 'contributor',
    user_id: '01a21714-0000-7000-8000-0000000000c3',
    display_name: 'Casey',
    role: 'contributor',
    legacyRole: 'contributor',
  },
  admin: {
    id: 'admin',
    user_id: '01a21714-0000-7000-8000-000000000001',
    display_name: 'Site admin',
    role: 'admin',
    legacyRole: 'admin',
  },
}

export const MOCK_PERSONA_STORAGE_KEY = 'reinforce:mock-user'

export function isMockPersonaId(value: unknown): value is MockPersonaId {
  return typeof value === 'string' && (MOCK_PERSONA_IDS as readonly string[]).includes(value)
}

/**
 * `?mockUser=user-a` picks the signed-in mock account; the choice sticks for
 * the browser session so reloads and new tabs keep it.
 */
let personaOverride: MockPersonaId | null = null

/** Pins the mock account outside a browser (unit tests); `null` restores the URL choice. */
export function setMockPersonaOverride(id: MockPersonaId | null): void {
  personaOverride = id
}

export function currentMockPersona(): MockPersona {
  if (personaOverride) return MOCK_PERSONAS[personaOverride]
  if (typeof window === 'undefined') return MOCK_PERSONAS.admin
  try {
    const requested = new URLSearchParams(window.location.search).get('mockUser')
    if (isMockPersonaId(requested)) {
      window.sessionStorage.setItem(MOCK_PERSONA_STORAGE_KEY, requested)
      return MOCK_PERSONAS[requested]
    }
    const stored = window.sessionStorage.getItem(MOCK_PERSONA_STORAGE_KEY)
    return isMockPersonaId(stored) ? MOCK_PERSONAS[stored] : MOCK_PERSONAS.admin
  } catch {
    return MOCK_PERSONAS.admin
  }
}

export type MockAuthMode = 'single' | 'invite'

export const MOCK_AUTH_MODE_STORAGE_KEY = 'reinforce:mock-auth'

/**
 * `?mockAuth=invite` makes the mock server report invite mode (sign-in,
 * connection keys, role-gated admin areas); `?mockAuth=single` switches
 * back. The choice sticks for the browser session like `?mockUser`.
 */
export function currentMockAuthMode(): MockAuthMode {
  if (typeof window === 'undefined') return 'single'
  try {
    const requested = new URLSearchParams(window.location.search).get('mockAuth')
    if (requested === 'invite' || requested === 'single') {
      window.sessionStorage.setItem(MOCK_AUTH_MODE_STORAGE_KEY, requested)
      return requested
    }
    return window.sessionStorage.getItem(MOCK_AUTH_MODE_STORAGE_KEY) === 'invite' ? 'invite' : 'single'
  } catch {
    return 'single'
  }
}

export function ownerOf(persona: MockPersona): ContentOwner {
  return { id: persona.user_id, display_name: persona.display_name }
}

export const SITE_OWNER: ContentOwner = ownerOf(MOCK_PERSONAS.admin)

interface Owned {
  visibility?: Visibility
  owner?: ContentOwner
}

/** Content written before permissions v2 is public and belongs to the site admin. */
export function withDefaultAccess<T extends Owned>(entity: T): T {
  if (!entity.visibility) entity.visibility = 'public'
  if (!entity.owner) entity.owner = { ...SITE_OWNER }
  return entity
}

export function isVisibleTo(persona: MockPersona, entity: Owned): boolean {
  if ((entity.visibility ?? 'public') === 'public') return true
  return entity.owner?.id === persona.user_id
}

/** Mirrors the contract's capability table for one record and one account. */
export function contentCan(persona: MockPersona, entity: Owned): ContentCan {
  const own = entity.owner?.id === persona.user_id
  if ((entity.visibility ?? 'public') === 'private') {
    return { edit: own, delete: own, publish: own, comment: false, review: false, restore: false }
  }
  const curator = persona.role === 'contributor' || persona.role === 'admin'
  return {
    edit: own || curator,
    delete: persona.role === 'admin',
    publish: false,
    comment: true,
    review: curator,
    restore: persona.role === 'admin',
  }
}

/** Returns a copy with the access fields the contract attaches to every read. */
export function decorate<T extends ContentAccess>(persona: MockPersona, entity: T): T {
  const copy = structuredClone(entity)
  withDefaultAccess(copy)
  copy.can = contentCan(persona, copy)
  return copy
}

export interface MockFolder extends LibraryFolder {
  owner_user_id: string
}

export interface LibrarySource {
  kind: LibraryEntityKind
  id: string
  title: string
  subject: string
  exam_set_id?: string | null
  visibility?: Visibility
  owner?: ContentOwner
  updated_at?: string
}

const EPOCH = '2026-01-01T00:00:00.000Z'

function entryOf(source: LibrarySource): LibraryEntry {
  return {
    kind: source.kind,
    id: source.id,
    title: source.title,
    subject: source.subject,
    exam_set_id: source.exam_set_id ?? null,
    visibility: source.visibility ?? 'public',
    owner: source.owner ?? { ...SITE_OWNER },
    updated_at: source.updated_at ?? EPOCH,
  }
}

/**
 * Builds `{ public, mine }` for one account: the public tree uses the shared
 * subject groups, "mine" holds only that account's private folders and records.
 */
export function buildLibraryTree(
  persona: MockPersona,
  publicFolders: LibraryFolder[],
  privateFolders: MockFolder[],
  sources: LibrarySource[],
): { public: LibraryTree; mine: LibraryTree } {
  const publicEntries: LibraryEntry[] = []
  const mineEntries: LibraryEntry[] = []
  for (const source of sources) {
    const entry = entryOf(source)
    if (entry.visibility === 'public') publicEntries.push(entry)
    else if (entry.owner.id === persona.user_id) mineEntries.push(entry)
  }
  const mineFolders = privateFolders
    .filter((folder) => folder.owner_user_id === persona.user_id)
    .map(({ owner_user_id: _owner, ...folder }) => structuredClone(folder))
  return {
    public: { folders: structuredClone(publicFolders), entries: publicEntries },
    mine: { folders: mineFolders, entries: mineEntries },
  }
}

/** Fields a direct write may never change, whatever the request body says. */
const PROTECTED_FIELDS = ['id', 'created_at', 'visibility', 'owner', 'can', 'verification', 'unsure_count', 'restore']

export function applyDirectWrite<T extends object>(existing: T, data: Record<string, unknown>, now: string): T {
  const base = existing as unknown as Record<string, unknown>
  const merged: Record<string, unknown> = { ...base, ...structuredClone(data) }
  for (const key of PROTECTED_FIELDS) {
    if (key in base) merged[key] = structuredClone(base[key])
    else delete merged[key]
  }
  delete merged.can
  if ('updated_at' in base) {
    // Two writes inside one millisecond must still read as different versions.
    merged.updated_at = now === base.updated_at ? new Date(Date.parse(now) + 1).toISOString() : now
  }
  return merged as unknown as T
}

export type WriteCheck =
  | { ok: true }
  | { ok: false; status: number; code: string; message: string }

/**
 * Gate for `PUT /entities/{kind}/{id}`: hidden records answer 404 so private
 * content never leaks, missing rights answer 403, a stale base answers 409.
 */
export function checkDirectWrite(
  persona: MockPersona,
  entity: Owned & { updated_at?: string },
  expectedUpdatedAt: string | null | undefined,
): WriteCheck {
  if (!isVisibleTo(persona, entity)) {
    return { ok: false, status: 404, code: 'not_found', message: 'record not found' }
  }
  if (!contentCan(persona, entity).edit) {
    return { ok: false, status: 403, code: 'forbidden', message: 'you cannot edit this record' }
  }
  if (entity.updated_at !== undefined && expectedUpdatedAt !== entity.updated_at) {
    return {
      ok: false,
      status: 409,
      code: 'conflict',
      message: 'the record changed since it was loaded',
    }
  }
  return { ok: true }
}

/** Ids for the seeded Blake content, so tests and the editor can find them. */
export const SEED_IDS = {
  blakePublicCard: '01a21714-c98d-7000-9000-0000000000b1',
  blakePublicNote: '01a21714-c98d-7000-9000-0000000000b2',
  blakePrivateCard: '01a21714-c98d-7000-9000-0000000000b3',
  blakePrivateNote: '01a21714-c98d-7000-9000-0000000000b4',
  blakeFolder: '01a21714-c98d-7000-9000-0000000000bf',
} as const
