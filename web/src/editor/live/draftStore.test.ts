import { describe, it } from 'node:test'
import assert from 'node:assert/strict'
import { clearDraft, draftDiffers, draftKey, loadDraft, saveDraft, type LocalDraft } from './draftStore.ts'

class MemoryStorage implements Storage {
  private items = new Map<string, string>()
  get length() {
    return this.items.size
  }
  clear() {
    this.items.clear()
  }
  getItem(key: string) {
    return this.items.get(key) ?? null
  }
  key(index: number) {
    return [...this.items.keys()][index] ?? null
  }
  removeItem(key: string) {
    this.items.delete(key)
  }
  setItem(key: string, value: string) {
    this.items.set(key, value)
  }
}

class BrokenStorage extends MemoryStorage {
  override getItem(): string | null {
    throw new Error('SecurityError')
  }
  override setItem(): void {
    throw new Error('QuotaExceededError')
  }
  override removeItem(): void {
    throw new Error('SecurityError')
  }
}

const draft: LocalDraft = {
  title: 'Krebs cycle',
  markdown: '# Steps\n\n![[Citrate]]',
  baseUpdatedAt: '2026-12-01T00:00:00Z',
  savedAt: '2026-12-07T01:00:00Z',
}

describe('draftStore', () => {
  it('keeps one draft per record and kind', () => {
    const storage = new MemoryStorage()
    assert.equal(saveDraft('note', 'n1', draft, storage), true)
    assert.deepEqual(loadDraft('note', 'n1', storage), draft)
    assert.equal(loadDraft('card', 'n1', storage), null)
    assert.equal(loadDraft('note', 'n2', storage), null)
    clearDraft('note', 'n1', storage)
    assert.equal(loadDraft('note', 'n1', storage), null)
  })

  it('ignores corrupt or foreign values', () => {
    const storage = new MemoryStorage()
    storage.setItem(draftKey('card', 'c1'), '{not json')
    assert.equal(loadDraft('card', 'c1', storage), null)
    storage.setItem(draftKey('card', 'c1'), JSON.stringify({ title: 1 }))
    assert.equal(loadDraft('card', 'c1', storage), null)
  })

  it('degrades to no draft when storage throws or is missing', () => {
    const storage = new BrokenStorage()
    assert.equal(saveDraft('card', 'c1', draft, storage), false)
    assert.equal(loadDraft('card', 'c1', storage), null)
    assert.doesNotThrow(() => clearDraft('card', 'c1', storage))
    assert.equal(saveDraft('card', 'c1', draft, null), false)
    assert.equal(loadDraft('card', 'c1', null), null)
  })

  it('offers a draft only when it differs from the opened content', () => {
    assert.equal(draftDiffers(null, { title: 'a', markdown: 'b' }), false)
    assert.equal(draftDiffers(draft, { title: draft.title, markdown: draft.markdown }), false)
    assert.equal(draftDiffers(draft, { title: draft.title, markdown: 'other' }), true)
    assert.equal(draftDiffers(draft, { title: 'other', markdown: draft.markdown }), true)
  })
})
