import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { handleMockRequest } from '../api/mock/handler.ts'
import { mintMockUploadTicket, redeemMockUploadTicket, resetMockUploads } from '../api/mock/uploads.ts'
import type { Resource, UploadTicket, UploadTicketRequest } from '../api/types.ts'

const PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d])
const JPEG = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46])

function pngFile(name = 'phase.png', bytes = PNG): File {
  return new File([bytes], name, { type: 'image/png' })
}

function ticketBody(overrides: Partial<UploadTicketRequest> = {}): UploadTicketRequest {
  return { title: 'phase.png', kind: 'image', mime: 'image/png', ...overrides }
}

async function mint(overrides: Partial<UploadTicketRequest> = {}): Promise<UploadTicket> {
  const res = await handleMockRequest('/api/resources/upload-tickets', {
    method: 'POST',
    body: JSON.stringify(ticketBody(overrides)),
  })
  assert.equal(res.status, 200)
  return res.body as UploadTicket
}

describe('mock upload tickets', () => {
  it('mints a one-time URL with the server defaults', async () => {
    resetMockUploads()
    const ticket = await mint()
    assert.equal(ticket.method, 'PUT')
    assert.equal(ticket.kind, 'image')
    assert.equal(ticket.mime, 'image/png')
    assert.equal(ticket.max_bytes, 8 * 1024 * 1024)
    assert.match(ticket.upload_url, /^\/api\/resources\/upload-tickets\//)
    assert.ok(Date.parse(ticket.expires_at) > Date.now())
  })

  it('refuses a caller without the upload permission', async () => {
    const res = await handleMockRequest('/api/resources/upload-tickets', {
      method: 'POST',
      headers: { 'x-mock-role': 'user' },
      body: JSON.stringify(ticketBody()),
    })
    assert.equal(res.status, 403)
    assert.equal((res.body as { error: { code: string } }).error.code, 'forbidden')
  })

  it('refuses a type the server does not store as an image', async () => {
    const res = await handleMockRequest('/api/resources/upload-tickets', {
      method: 'POST',
      body: JSON.stringify(ticketBody({ mime: 'image/svg+xml' })),
    })
    assert.equal(res.status, 400)
    assert.match((res.body as { error: { message: string } }).error.message, /mime/)
  })
})

describe('mock upload redemption', () => {
  it('stores the resource once and makes it readable afterwards', async () => {
    resetMockUploads()
    const ticket = await mint()
    const res = await handleMockRequest(ticket.upload_url, { method: 'PUT', body: pngFile() })
    assert.equal(res.status, 200)
    const resource = res.body as Resource
    assert.equal(resource.kind, 'image')
    assert.equal(resource.title, 'phase.png')
    assert.equal(resource.byte_size, PNG.byteLength)

    const fetched = await handleMockRequest(`/api/resources/${resource.id}`)
    assert.equal(fetched.status, 200)
    assert.equal((fetched.body as Resource).id, resource.id)
  })

  it('refuses to redeem the same ticket twice', async () => {
    resetMockUploads()
    const ticket = await mint()
    assert.equal((await handleMockRequest(ticket.upload_url, { method: 'PUT', body: pngFile() })).status, 200)
    const replay = await handleMockRequest(ticket.upload_url, { method: 'PUT', body: pngFile() })
    assert.equal(replay.status, 410)
    assert.equal((replay.body as { error: { code: string } }).error.code, 'upload_ticket_unusable')
  })

  it('refuses a ticket that expired before the bytes arrived', async () => {
    resetMockUploads()
    const minted = mintMockUploadTicket({
      role: 'contributor',
      body: ticketBody({ expires_in_secs: 60 }),
      now: 1_000,
    })
    const ticket = minted.body as UploadTicket
    const late = await redeemMockUploadTicket({
      role: 'contributor',
      secret: ticket.ticket,
      file: pngFile(),
      now: 1_061_000,
    })
    assert.equal(late.status, 410)
  })

  it('refuses a body over the ticket cap and bytes that contradict the declared type', async () => {
    resetMockUploads()
    const oversized = mintMockUploadTicket({
      role: 'contributor',
      body: ticketBody({ max_bytes: 4 }),
    })
    const bigFile = await redeemMockUploadTicket({
      role: 'contributor',
      secret: (oversized.body as UploadTicket).ticket,
      file: pngFile(),
    })
    assert.equal(bigFile.status, 400)
    assert.match((bigFile.body as { error: { message: string } }).error.message, /byte limit/)

    const mismatched = await mint()
    const jpeg = await redeemMockUploadTicket({
      role: 'contributor',
      secret: mismatched.ticket,
      file: pngFile('photo.png', JPEG),
    })
    assert.equal(jpeg.status, 400)
    assert.match((jpeg.body as { error: { message: string } }).error.message, /file content is image\/jpeg/)

    const empty = await mint()
    const missing = await redeemMockUploadTicket({
      role: 'contributor',
      secret: empty.ticket,
      file: null,
    })
    assert.equal(missing.status, 400)
  })
})

describe('mock session capability', () => {
  it('tells the editor whether this account may upload', async () => {
    const owner = await handleMockRequest('/api/auth/session')
    assert.equal((owner.body as { can_submit_proposals: boolean }).can_submit_proposals, true)
    assert.ok((owner.body as { caps: string[] }).caps.includes('upload'))

    const member = await handleMockRequest('/api/auth/session', {
      headers: { 'x-mock-role': 'user' },
    })
    assert.equal((member.body as { can_submit_proposals: boolean }).can_submit_proposals, false)
  })
})
