/**
 * The rules behind inserting an image block from a freshly uploaded file.
 *
 * Everything here is pure so the upload surface, its error copy and the block
 * it produces can be tested without a browser, a server or a real network.
 * Errors are matched structurally, which keeps this module free of the fetch
 * client and therefore importable from a plain Node test.
 */
import type { ContentBlock, UploadTicket } from '../api/types.ts'

/** The three insertable image blocks; all three start from one uploaded file. */
export const UPLOAD_TARGETS = ['image', 'interactive_pins', 'image_occlusion'] as const
export type UploadTarget = (typeof UPLOAD_TARGETS)[number]

/** The image types the server accepts for an `image` resource. */
export const ALLOWED_IMAGE_MIMES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'] as const

export type UploadFailureCode =
  | 'too-large'
  | 'mime'
  | 'network'
  | 'expired'
  | 'permission'
  | 'unknown'

export interface UploadFailure {
  code: UploadFailureCode
  /** Only present for `too-large`: the byte cap the server reported. */
  maxBytes?: number
}

export function isUploadTarget(value: string): value is UploadTarget {
  return (UPLOAD_TARGETS as readonly string[]).includes(value)
}

const TARGET_LABEL_KEYS: Record<UploadTarget, string> = {
  image: 'editor.inline.image',
  interactive_pins: 'editor.inline.pins',
  image_occlusion: 'editor.inline.occlusion',
}

export function uploadTargetLabelKey(target: UploadTarget): string {
  return TARGET_LABEL_KEYS[target]
}

export function uploadTargetTitleKey(target: UploadTarget): string {
  return `editor.upload.title.${target}`
}

/** The `accept` attribute that keeps the file picker to uploadable images. */
export function acceptedImageTypes(): string {
  return ALLOWED_IMAGE_MIMES.join(',')
}

/** The MIME type to declare on the ticket, or null when the browser is unsure. */
export function imageMimeForFile(file: File): string | null {
  const mime = (file.type ?? '').split(';')[0]?.trim().toLowerCase() ?? ''
  return (ALLOWED_IMAGE_MIMES as readonly string[]).includes(mime) ? mime : null
}

/** The first dropped or pasted file that is an image; other clipboard items are ignored. */
export function firstImageFile(files: FileList | File[] | null | undefined): File | null {
  if (!files) return null
  for (const file of Array.from(files as ArrayLike<File>)) {
    if (imageMimeForFile(file)) return file
  }
  return null
}

function formatMegabytes(bytes: number): string {
  const megabytes = bytes / (1024 * 1024)
  const rounded = megabytes >= 10 ? Math.round(megabytes) : Math.round(megabytes * 10) / 10
  return `${rounded} MB`
}

export interface UploadErrorCopy {
  key: string
  values?: Record<string, string>
}

export function uploadErrorCopy(failure: UploadFailure): UploadErrorCopy {
  switch (failure.code) {
    case 'too-large':
      return {
        key: 'editor.upload.errorTooLarge',
        values: { limit: formatMegabytes(failure.maxBytes ?? 0) },
      }
    case 'mime':
      return { key: 'editor.upload.errorMime' }
    case 'network':
      return { key: 'editor.upload.errorNetwork' }
    case 'expired':
      return { key: 'editor.upload.errorExpired' }
    case 'permission':
      return { key: 'editor.upload.errorPermission' }
    case 'unknown':
      return { key: 'editor.upload.errorUnknown' }
  }
}

/** Refuses a file before any bytes travel, using the ticket's own limits. */
export function checkUploadFile(file: File, ticket: UploadTicket): UploadFailure | null {
  if (file.size > ticket.max_bytes) {
    return { code: 'too-large', maxBytes: ticket.max_bytes }
  }
  if (imageMimeForFile(file) !== ticket.mime) {
    return { code: 'mime' }
  }
  return null
}

interface ApiErrorLike {
  status: number
  code: string
  message: string
}

function messageOf(error: ApiErrorLike): string {
  return `${error.code} ${error.message}`.toLowerCase()
}

function asApiErrorLike(error: unknown): ApiErrorLike | null {
  if (typeof error !== 'object' || error === null) return null
  const candidate = error as Partial<ApiErrorLike>
  return typeof candidate.status === 'number' && typeof candidate.code === 'string'
    ? (candidate as ApiErrorLike)
    : null
}

function isCancellation(error: unknown): boolean {
  return (
    error instanceof Error &&
    (error.name === 'UploadCancelledError' || error.name === 'AbortError')
  )
}

/**
 * Maps a transport failure onto the cases the surface explains, so no raw
 * server wording ever reaches the learner.
 */
export function classifyUploadError(error: unknown): UploadFailure {
  if (isCancellation(error)) return { code: 'unknown' }
  const failure = asApiErrorLike(error)
  if (!failure) return { code: 'network' }
  if (failure.status === 403) return { code: 'permission' }
  if (failure.status === 410 || failure.code === 'upload_ticket_unusable') {
    return { code: 'expired' }
  }
  if (failure.status === 413) return { code: 'too-large' }
  if (failure.status === 0 || failure.code === 'network_error') return { code: 'network' }
  if (failure.status === 400) {
    const message = messageOf(failure)
    if (message.includes('byte limit') || message.includes('exceeds the')) {
      return { code: 'too-large' }
    }
    if (
      message.includes('mime') ||
      message.includes('file content is') ||
      message.includes('declare')
    ) {
      return { code: 'mime' }
    }
  }
  return { code: 'unknown' }
}

/** The block inserted once the ticket is redeemed, ready for the pin/mask editors. */
export function blockForUpload(target: UploadTarget, resourceId: string): ContentBlock {
  switch (target) {
    case 'image':
      return { type: 'image', resource_id: resourceId, alt: '', caption: null }
    case 'interactive_pins':
      return {
        type: 'interactive_pins',
        resource_id: resourceId,
        overlay_resource_id: null,
        pins: [],
      }
    case 'image_occlusion':
      return { type: 'image_occlusion', resource_id: resourceId, masks: [] }
  }
}
