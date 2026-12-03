import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'
import {
  ALLOWED_IMAGE_MIMES,
  UPLOAD_TARGETS,
  acceptedImageTypes,
  blockForUpload,
  checkUploadFile,
  classifyUploadError,
  firstImageFile,
  imageMimeForFile,
  uploadErrorCopy,
  uploadTargetLabelKey,
  uploadTargetTitleKey,
  type UploadFailure,
} from './uploadModel.ts'
import type { UploadTicket } from '../api/types.ts'

function load(locale: string): Record<string, string> {
  const value = JSON.parse(
    readFileSync(new URL(`../i18n/locales/${locale}.json`, import.meta.url), 'utf8'),
  ) as Record<string, unknown>
  const flattened: Record<string, string> = {}
  const walk = (node: unknown, prefix: string) => {
    if (typeof node === 'string') {
      flattened[prefix] = node
      return
    }
    if (!node || typeof node !== 'object' || Array.isArray(node)) return
    for (const [key, child] of Object.entries(node)) {
      walk(child, prefix ? `${prefix}.${key}` : key)
    }
  }
  walk(value, '')
  return flattened
}

function placeholders(value: string): string[] {
  return [...value.matchAll(/{{\s*(\w+)\s*}}/g)].map((match) => match[1]).sort()
}

function imageFile(bytes: number[], type: string, name = 'sample'): File {
  return new File([new Uint8Array(bytes)], name, { type })
}

const PNG = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]

function ticketFor(overrides: Partial<UploadTicket> = {}): UploadTicket {
  return {
    ticket: 'secret',
    upload_url: '/api/resources/upload-tickets/secret',
    method: 'PUT',
    kind: 'image',
    mime: 'image/png',
    max_bytes: 1024,
    expires_at: '2026-01-01T00:15:00.000000Z',
    ...overrides,
  }
}

describe('image upload rules', () => {
  it('inserts the block each target asks for, with an empty pin and mask list', () => {
    assert.deepEqual(blockForUpload('image', 'r1'), {
      type: 'image',
      resource_id: 'r1',
      alt: '',
      caption: null,
    })
    assert.deepEqual(blockForUpload('interactive_pins', 'r2'), {
      type: 'interactive_pins',
      resource_id: 'r2',
      overlay_resource_id: null,
      pins: [],
    })
    assert.deepEqual(blockForUpload('image_occlusion', 'r3'), {
      type: 'image_occlusion',
      resource_id: 'r3',
      masks: [],
    })
  })

  it('declares a mime only for the types the server accepts', () => {
    for (const mime of ALLOWED_IMAGE_MIMES) {
      assert.equal(imageMimeForFile(imageFile(PNG, mime)), mime)
    }
    assert.equal(imageMimeForFile(imageFile(PNG, 'image/png; charset=binary')), 'image/png')
    assert.equal(imageMimeForFile(imageFile(PNG, 'application/pdf')), null)
    assert.equal(imageMimeForFile(imageFile(PNG, '')), null)
    assert.equal(
      acceptedImageTypes(),
      'image/png,image/jpeg,image/gif,image/webp',
    )
  })

  it('picks the first pasted image and ignores other clipboard items', () => {
    const pdf = imageFile(PNG, 'application/pdf')
    const png = imageFile(PNG, 'image/png')
    const list = [pdf, png] as unknown as FileList
    assert.equal(firstImageFile(list), png)
    assert.equal(firstImageFile([pdf]), null)
    assert.equal(firstImageFile(null), null)
  })

  it('refuses a file that exceeds the ticket cap before any bytes travel', () => {
    const big = imageFile(PNG, 'image/png')
    Object.defineProperty(big, 'size', { value: 2048 })
    assert.deepEqual(checkUploadFile(big, ticketFor()), { code: 'too-large', maxBytes: 1024 })
  })

  it('refuses a file whose declared type differs from the ticket', () => {
    const jpeg = imageFile(PNG, 'image/jpeg')
    assert.deepEqual(checkUploadFile(jpeg, ticketFor()), { code: 'mime' })
  })

  it('accepts a file that matches both the cap and the ticket mime', () => {
    assert.equal(checkUploadFile(imageFile(PNG, 'image/png'), ticketFor()), null)
  })
})

describe('upload failure classification', () => {
  const cases: Array<[string, unknown, UploadFailure['code']]> = [
    ['a dropped connection', new TypeError('Failed to fetch'), 'network'],
    ['an offline request', { status: 0, code: 'network_error', message: 'offline' }, 'network'],
    ['a missing permission', { status: 403, code: 'forbidden', message: 'no upload' }, 'permission'],
    [
      'a used ticket',
      { status: 410, code: 'upload_ticket_unusable', message: 'unknown, already used or expired' },
      'expired',
    ],
    ['a body over the limit', { status: 413, code: 'invalid_request', message: 'too big' }, 'too-large'],
    [
      'a cap from the streaming writer',
      {
        status: 400,
        code: 'invalid_request',
        message: 'file: upload exceeds the 8388608 byte limit',
      },
      'too-large',
    ],
    [
      'bytes that do not match the declared type',
      {
        status: 400,
        code: 'invalid_request',
        message: 'file: file content is image/jpeg, not the declared image/png',
      },
      'mime',
    ],
    ['an unexpected server fault', { status: 500, code: 'internal', message: 'boom' }, 'unknown'],
  ]

  it('maps every transport failure onto a case the surface explains', () => {
    for (const [label, error, expected] of cases) {
      assert.equal(classifyUploadError(error).code, expected, label)
    }
  })

  it('shows a byte cap in the too-large message from the ticket, not a guess', () => {
    const copy = uploadErrorCopy({ code: 'too-large', maxBytes: 8 * 1024 * 1024 })
    assert.equal(copy.key, 'editor.upload.errorTooLarge')
    assert.deepEqual(copy.values, { limit: '8 MB' })
  })
})

describe('upload copy', () => {
  const en = load('en')
  const zhTW = load('zh-TW')
  const failureCodes: UploadFailure['code'][] = [
    'too-large',
    'mime',
    'network',
    'expired',
    'permission',
    'unknown',
  ]

  it('has a message for every failure in both locales', () => {
    for (const code of failureCodes) {
      const { key } = uploadErrorCopy({ code, maxBytes: 1024 })
      assert.ok(en[key]?.trim(), `missing en: ${key}`)
      assert.ok(zhTW[key]?.trim(), `missing zh-TW: ${key}`)
      assert.deepEqual(placeholders(zhTW[key]), placeholders(en[key]), key)
    }
  })

  it('labels every upload target in both locales', () => {
    for (const target of UPLOAD_TARGETS) {
      for (const key of [uploadTargetLabelKey(target), uploadTargetTitleKey(target)]) {
        assert.ok(en[key]?.trim(), `missing en: ${key}`)
        assert.ok(zhTW[key]?.trim(), `missing zh-TW: ${key}`)
      }
    }
  })
})
