import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'
import { JSDOM, VirtualConsole } from 'jsdom'
import { registerUploadLeaveGuard } from './uploadLeaveGuard.ts'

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

function placeholders(value: string): string[] {
  return [...value.matchAll(/{{\s*(\w+)\s*}}/g)].map((match) => match[1]).sort()
}

function link(id: string): HTMLElement {
  return document.getElementById(id) as HTMLElement
}

function click(element: HTMLElement): Event {
  const event = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
  element.dispatchEvent(event)
  return event
}

function leaveTab(): Event {
  const event = new Event('beforeunload', { cancelable: true })
  window.dispatchEvent(event)
  return event
}

/** Answers every confirm() with the learner's choice and records the question. */
function answers(answer: boolean): { asked: string[]; restore: () => void } {
  const asked: string[] = []
  const original = window.confirm
  window.confirm = (question?: string) => {
    asked.push(question ?? '')
    return answer
  }
  return {
    asked,
    restore: () => {
      window.confirm = original
    },
  }
}

describe('leaving while an image is uploading', () => {
  it('asks the upload question, not the unsaved-changes one, before a link leaves', () => {
    const confirm = answers(false)
    const cleanup = registerUploadLeaveGuard(en[UPLOAD_LEAVE_KEY], () => {})
    try {
      const event = click(link('inside'))
      assert.deepEqual(confirm.asked, [en[UPLOAD_LEAVE_KEY]])
      assert.notEqual(en[UPLOAD_LEAVE_KEY], en[UNSAVED_LEAVE_KEY])
      assert.equal(event.defaultPrevented, true)
    } finally {
      cleanup()
      confirm.restore()
    }
  })

  it('keeps the learner on the page and the upload running when they stay', () => {
    let abandoned = 0
    const confirm = answers(false)
    const cleanup = registerUploadLeaveGuard(en[UPLOAD_LEAVE_KEY], () => {
      abandoned += 1
    })
    try {
      const event = click(link('inside'))
      assert.equal(event.defaultPrevented, true)
      assert.equal(abandoned, 0)
    } finally {
      cleanup()
      confirm.restore()
    }
  })

  it('cancels the upload when the learner confirms leaving, so no half-made block is left', () => {
    let abandoned = 0
    const confirm = answers(true)
    const cleanup = registerUploadLeaveGuard(en[UPLOAD_LEAVE_KEY], () => {
      abandoned += 1
    })
    try {
      const event = click(link('inside'))
      assert.equal(event.defaultPrevented, false)
      assert.equal(abandoned, 1)
    } finally {
      cleanup()
      confirm.restore()
    }
  })

  it('asks nothing and blocks nothing once the upload has finished', () => {
    const confirm = answers(false)
    const cleanup = registerUploadLeaveGuard(en[UPLOAD_LEAVE_KEY], () => {})
    cleanup()
    try {
      const event = click(link('inside'))
      assert.deepEqual(confirm.asked, [])
      assert.equal(event.defaultPrevented, false)
    } finally {
      confirm.restore()
    }
  })

  it('leaves a link to another site alone', () => {
    const confirm = answers(false)
    const cleanup = registerUploadLeaveGuard(en[UPLOAD_LEAVE_KEY], () => {})
    try {
      const event = click(link('outside'))
      assert.deepEqual(confirm.asked, [])
      assert.equal(event.defaultPrevented, false)
    } finally {
      cleanup()
      confirm.restore()
    }
  })

  it('warns before the tab closes while the image is still travelling', () => {
    const cleanup = registerUploadLeaveGuard(en[UPLOAD_LEAVE_KEY], () => {})
    try {
      assert.equal(leaveTab().defaultPrevented, true)
    } finally {
      cleanup()
    }
    assert.equal(leaveTab().defaultPrevented, false)
  })

  it('does not ask a second question when another guard already stopped the click', () => {
    const confirm = answers(false)
    const stop = (event: Event) => event.preventDefault()
    window.addEventListener('click', stop, true)
    const cleanup = registerUploadLeaveGuard(en[UPLOAD_LEAVE_KEY], () => {})
    try {
      const event = click(link('inside'))
      assert.deepEqual(confirm.asked, [])
      assert.equal(event.defaultPrevented, true)
    } finally {
      cleanup()
      confirm.restore()
      window.removeEventListener('click', stop, true)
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

  it('is the question the upload surface registers, and only a finished upload reaches the page', () => {
    const source = readFileSync(new URL('./InlineUploadEditor.tsx', import.meta.url), 'utf8')
    assert.ok(
      source.includes("t('editor.upload.leaveConfirm')"),
      'the surface must ask the upload question it added to both locales',
    )
    assert.ok(
      source.includes('registerUploadLeaveGuard(leaveQuestion, cancel)'),
      'leaving must count as cancelling the upload',
    )
    assert.ok(
      !source.includes('useUnsavedGuard'),
      'the upload surface must not fall back to the unsaved-changes wording',
    )
    assert.ok(
      source.includes('if (resource) onInsert(blockForUpload(target, resource.id))'),
      'a block may only be inserted once the server has stored the image',
    )
  })
})
