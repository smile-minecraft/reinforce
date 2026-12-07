import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'
import { JSDOM, VirtualConsole } from 'jsdom'
import {
  canLeaveCurrentPage,
  registerLeaveGuard,
  setFallbackLeaveMessage,
  type LeaveGuard,
} from './leaveGuard.ts'

/**
 * The guard watches the page it protects, so the test hands it one: a jsdom
 * page is installed as the globals before the first registration. The virtual
 * console drops jsdom's "navigation not implemented" notice, which is expected
 * every time a test lets a link through.
 */
const dom = new JSDOM(
  '<!doctype html><html><body><a id="inside" href="/notes/1">Notes</a><a id="outside" href="https://example.com/x">Elsewhere</a></body></html>',
  { url: 'https://reinforce.test', virtualConsole: new VirtualConsole() },
)
const page = dom.window as unknown as Window & typeof globalThis
globalThis.window = page
globalThis.document = page.document
globalThis.Element = page.Element
globalThis.Event = page.Event
globalThis.MouseEvent = page.MouseEvent

const UPLOAD_LEAVE_KEY = 'editor.upload.leaveConfirm'
const UNSAVED_LEAVE_KEY = 'editor.inline.leaveConfirm'

function messages(locale: string): Record<string, string> {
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

const en = messages('en')
const zhTW = messages('zh-TW')
setFallbackLeaveMessage(() => en[UNSAVED_LEAVE_KEY])

function placeholders(value: string): string[] {
  return [...value.matchAll(/{{\s*(\w+)\s*}}/g)].map((match) => match[1]).sort()
}

function click(id: string): Event {
  const event = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
  ;(document.getElementById(id) as HTMLElement).dispatchEvent(event)
  return event
}

function closeBrowserTab(): Event {
  const event = new Event('beforeunload', { cancelable: true })
  window.dispatchEvent(event)
  return event
}

/** Answers every confirm() with the reader's choice and records the question. */
function answers(answer: boolean): { asked: string[]; restore: () => void } {
  const asked: string[] = []
  const original = window.confirm
  window.confirm = (question?: string) => {
    asked.push(question ?? '')
    return answer
  }
  return { asked, restore: () => (window.confirm = original) }
}

let nextId = 0
function guard(value: LeaveGuard): () => void {
  return registerLeaveGuard(`test-${++nextId}`, value)
}

function upload(onLeave: () => void = () => {}): () => void {
  return guard({ isDirty: () => true, message: () => en[UPLOAD_LEAVE_KEY], onLeave })
}

describe('leaving while an image is uploading', () => {
  it('asks the upload question, not the unsaved-changes one, before a link leaves', () => {
    const confirm = answers(false)
    const cleanup = upload()
    try {
      const event = click('inside')
      assert.deepEqual(confirm.asked, [en[UPLOAD_LEAVE_KEY]])
      assert.equal(event.defaultPrevented, true)
    } finally {
      cleanup()
      confirm.restore()
    }
  })

  it('asks the same upload question when the workspace switches or closes a tab', () => {
    let abandoned = 0
    const confirm = answers(true)
    const cleanup = upload(() => (abandoned += 1))
    try {
      assert.equal(canLeaveCurrentPage(), true)
      assert.deepEqual(confirm.asked, [en[UPLOAD_LEAVE_KEY]])
      assert.equal(abandoned, 1)
    } finally {
      cleanup()
      confirm.restore()
    }
  })

  it('keeps the reader on the page and the upload running when they stay', () => {
    let abandoned = 0
    const confirm = answers(false)
    const cleanup = upload(() => (abandoned += 1))
    try {
      assert.equal(click('inside').defaultPrevented, true)
      assert.equal(canLeaveCurrentPage(), false)
      assert.equal(abandoned, 0)
    } finally {
      cleanup()
      confirm.restore()
    }
  })

  it('cancels the upload when the reader confirms leaving, so no half-made block is left', () => {
    let abandoned = 0
    const confirm = answers(true)
    const cleanup = upload(() => (abandoned += 1))
    try {
      assert.equal(click('inside').defaultPrevented, false)
      assert.equal(abandoned, 1)
    } finally {
      cleanup()
      confirm.restore()
    }
  })

  it('asks one question, the upload one, when unsaved text and an upload are both at stake', () => {
    const confirm = answers(true)
    let abandoned = 0
    const text = guard({ isDirty: () => true })
    const cleanup = upload(() => (abandoned += 1))
    try {
      click('inside')
      assert.deepEqual(confirm.asked, [en[UPLOAD_LEAVE_KEY]])
      assert.equal(abandoned, 1)
    } finally {
      cleanup()
      text()
      confirm.restore()
    }
  })

  it('asks nothing and blocks nothing once the upload has finished', () => {
    const confirm = answers(false)
    upload()()
    try {
      assert.equal(click('inside').defaultPrevented, false)
      assert.equal(canLeaveCurrentPage(), true)
      assert.deepEqual(confirm.asked, [])
    } finally {
      confirm.restore()
    }
  })

  it('leaves a link to another site alone', () => {
    const confirm = answers(false)
    const cleanup = upload()
    try {
      assert.equal(click('outside').defaultPrevented, false)
      assert.deepEqual(confirm.asked, [])
    } finally {
      cleanup()
      confirm.restore()
    }
  })

  it('warns before the browser tab closes while the image is still travelling', () => {
    const cleanup = upload()
    try {
      assert.equal(closeBrowserTab().defaultPrevented, true)
    } finally {
      cleanup()
    }
    assert.equal(closeBrowserTab().defaultPrevented, false)
  })
})

describe('leaving with unsaved text only', () => {
  it('keeps asking the unsaved-changes question', () => {
    const confirm = answers(false)
    const text = guard({ isDirty: () => true })
    try {
      assert.equal(canLeaveCurrentPage(), false)
      assert.deepEqual(confirm.asked, [en[UNSAVED_LEAVE_KEY]])
    } finally {
      text()
      confirm.restore()
    }
  })
})

describe('the upload question itself', () => {
  it('exists in English and Traditional Chinese, and says something else than the unsaved-changes text', () => {
    for (const [locale, table] of [
      ['en', en],
      ['zh-TW', zhTW],
    ] as const) {
      assert.ok(table[UPLOAD_LEAVE_KEY]?.trim(), `missing ${locale}: ${UPLOAD_LEAVE_KEY}`)
      assert.notEqual(table[UPLOAD_LEAVE_KEY], table[UNSAVED_LEAVE_KEY], locale)
    }
    assert.deepEqual(placeholders(zhTW[UPLOAD_LEAVE_KEY]), placeholders(en[UPLOAD_LEAVE_KEY]))
  })

  it('is what the upload surface registers, with cancelling as the way out', () => {
    const source = readFileSync(new URL('../editor/InlineUploadEditor.tsx', import.meta.url), 'utf8')
    assert.ok(source.includes("message: t('editor.upload.leaveConfirm')"))
    assert.ok(source.includes('onLeave: cancel'))
    assert.ok(
      source.includes('if (resource) onInsert(blockForUpload(target, resource.id))'),
      'a block may only be inserted once the server has stored the image',
    )
  })
})
