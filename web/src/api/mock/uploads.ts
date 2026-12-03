/**
 * Mock of the one-time upload URL flow, so the inline editors can be exercised
 * without a server: `POST /api/resources/upload-tickets` mints a ticket and the
 * matching `PUT` redeems it once. The limits and the permission rule mirror
 * `crates/reinforce-server/src/upload.rs` and `routes/uploads.rs`.
 */
import type { Resource, UploadTicketRequest, UserRole } from '../types.ts'
import { MOCK_BLOB_URLS, MOCK_RESOURCES } from './data.ts'

/** Same defaults as the server: 8 MiB per file unless the caller asks for more. */
export const MOCK_DEFAULT_MAX_BYTES = 8 * 1024 * 1024
export const MOCK_MAX_UPLOAD_BYTES = 64 * 1024 * 1024
const MOCK_DEFAULT_EXPIRES_SECS = 900
const MOCK_MAX_EXPIRES_SECS = 3600

const ALLOWED_IMAGE_MIMES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'] as const

export interface MockTicket {
  secret: string
  title: string
  kind: string
  mime: string
  max_bytes: number
  expires_at: number
  used: boolean
}

const tickets = new Map<string, MockTicket>()
let ticketCounter = 0
let resourceCounter = 0

export interface MockResult {
  status: number
  body: unknown
}

function errorBody(code: string, message: string, status: number): MockResult {
  return { status, body: { error: { code, message } } }
}

export function canUploadAs(role: UserRole): boolean {
  return role === 'owner' || role === 'reviewer' || role === 'contributor'
}

function baseMime(mime: string): string {
  return mime.split(';')[0]?.trim().toLowerCase() ?? ''
}

/** Deterministic stand-in for a content hash, unique per uploaded body. */
function mockSha256(seed: number): string {
  const block = seed.toString(16).padStart(8, '0')
  return `${block}${'0'.repeat(56)}`
}

function mockResourceId(seed: number): string {
  return `01a21714-9999-7000-8000-${seed.toString(16).padStart(12, '0')}`
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max)
}

export function mintMockUploadTicket({
  role,
  body,
  now = Date.now(),
}: {
  role: UserRole
  body: UploadTicketRequest
  now?: number
}): MockResult {
  if (!canUploadAs(role)) {
    return errorBody(
      'forbidden',
      'contributor access and the upload permission are required to upload resources',
      403,
    )
  }
  const mime = baseMime(body.mime ?? '')
  if (body.kind !== 'image' || !ALLOWED_IMAGE_MIMES.includes(mime as (typeof ALLOWED_IMAGE_MIMES)[number])) {
    return errorBody('invalid_request', `mime: ${mime} is not accepted for a ${body.kind} resource`, 400)
  }
  if (!body.title?.trim()) {
    return errorBody('invalid_request', 'title: must not be empty', 400)
  }
  const maxBytes = clamp(body.max_bytes ?? MOCK_DEFAULT_MAX_BYTES, 1, MOCK_MAX_UPLOAD_BYTES)
  const seconds = clamp(
    body.expires_in_secs ?? MOCK_DEFAULT_EXPIRES_SECS,
    1,
    MOCK_MAX_EXPIRES_SECS,
  )
  ticketCounter += 1
  const secret = `mock-upload-${ticketCounter}`
  const expiresAt = now + seconds * 1000
  tickets.set(secret, {
    secret,
    title: body.title.trim(),
    kind: body.kind,
    mime,
    max_bytes: maxBytes,
    expires_at: expiresAt,
    used: false,
  })
  return {
    status: 200,
    body: {
      ticket: secret,
      upload_url: `/api/resources/upload-tickets/${secret}`,
      method: 'PUT',
      kind: body.kind,
      mime,
      max_bytes: maxBytes,
      expires_at: new Date(expiresAt).toISOString(),
    },
  }
}

function describeStoredMime(bytes: Uint8Array): string | null {
  if (bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47) {
    return 'image/png'
  }
  if (bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) return 'image/jpeg'
  if (bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x38) {
    return 'image/gif'
  }
  if (
    bytes[0] === 0x52 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x46 &&
    bytes[8] === 0x57 &&
    bytes[9] === 0x45 &&
    bytes[10] === 0x42 &&
    bytes[11] === 0x50
  ) {
    return 'image/webp'
  }
  return null
}

function registerBlobUrl(resourceId: string, file: Blob): void {
  if (typeof URL.createObjectURL !== 'function') return
  MOCK_BLOB_URLS[resourceId] = URL.createObjectURL(file)
}

export async function redeemMockUploadTicket({
  role,
  secret,
  file,
  now = Date.now(),
}: {
  role: UserRole
  secret: string
  file: Blob | null
  now?: number
}): Promise<MockResult> {
  if (!canUploadAs(role)) {
    return errorBody(
      'forbidden',
      'contributor access and the upload permission are required to upload resources',
      403,
    )
  }
  const ticket = tickets.get(secret)
  if (!ticket || ticket.used || ticket.expires_at <= now) {
    return errorBody('upload_ticket_unusable', 'this upload URL is unknown, already used or expired', 410)
  }
  if (!file) {
    return errorBody('invalid_request', 'file: the request body was empty', 400)
  }
  if (file.size > ticket.max_bytes) {
    return errorBody(
      'invalid_request',
      `file: upload exceeds the ${ticket.max_bytes} byte limit`,
      400,
    )
  }
  const bytes = new Uint8Array(await file.arrayBuffer())
  const actual = describeStoredMime(bytes)
  if (actual !== ticket.mime) {
    return errorBody(
      'invalid_request',
      actual
        ? `file: file content is ${actual}, not the declared ${ticket.mime}`
        : `file: cannot verify that the file content is ${ticket.mime}`,
      400,
    )
  }

  // The delete is the consume step, matching the single-use server behaviour.
  tickets.delete(secret)
  ticket.used = true
  resourceCounter += 1
  const resource: Resource = {
    id: mockResourceId(resourceCounter),
    kind: 'image',
    title: ticket.title,
    sha256: mockSha256(resourceCounter),
    byte_size: file.size,
    page_count: null,
    width: null,
    height: null,
    license: null,
    attribution_url: null,
    attribution_notice: null,
    sensitivity: 'normal',
    export_policy: 'allow',
    created_at: new Date(now).toISOString(),
  }
  MOCK_RESOURCES.push(resource)
  registerBlobUrl(resource.id, file)
  return { status: 200, body: structuredClone(resource) }
}

/** Test seam: forget every minted ticket so cases stay independent. */
export function resetMockUploads(): void {
  tickets.clear()
}
