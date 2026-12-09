import assert from 'node:assert/strict'
import { describe, test } from 'node:test'
import { CHUNK_RELOAD_KEY, isChunkLoadError, shouldAutoReload, type ChunkReloadStorage } from './chunkReload.ts'

function memoryStorage(): ChunkReloadStorage & { data: Map<string, string> } {
  const data = new Map<string, string>()
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => void data.set(key, value),
  }
}

describe('shouldAutoReload', () => {
  test('allows the first failure and records the attempt', () => {
    const storage = memoryStorage()
    assert.equal(shouldAutoReload(storage, 1_000), true)
    assert.equal(storage.data.get(CHUNK_RELOAD_KEY), '1000')
  })

  test('suppresses a second failure within ten seconds', () => {
    const storage = memoryStorage()
    assert.equal(shouldAutoReload(storage, 10_000), true)
    assert.equal(shouldAutoReload(storage, 19_999), false)
  })

  test('allows another failure once ten seconds have passed', () => {
    const storage = memoryStorage()
    assert.equal(shouldAutoReload(storage, 10_000), true)
    assert.equal(shouldAutoReload(storage, 20_000), true)
    assert.equal(storage.data.get(CHUNK_RELOAD_KEY), '20000')
  })

  test('returns false instead of throwing when getItem throws', () => {
    const storage: ChunkReloadStorage = {
      getItem: () => { throw new Error('storage disabled') },
      setItem: () => {},
    }
    assert.doesNotThrow(() => assert.equal(shouldAutoReload(storage, 1_000), false))
  })

  test('returns false instead of throwing when setItem throws', () => {
    const storage: ChunkReloadStorage = {
      getItem: () => null,
      setItem: () => { throw new Error('quota exceeded') },
    }
    assert.doesNotThrow(() => assert.equal(shouldAutoReload(storage, 1_000), false))
  })
})

describe('isChunkLoadError', () => {
  test('recognises the known browser messages regardless of case', () => {
    const messages = [
      'error loading dynamically imported module',
      'Failed to fetch dynamically imported module',
      'Importing a module script failed',
      "Unexpected token '<': is not a valid JavaScript MIME type",
    ]
    for (const message of messages) {
      assert.equal(isChunkLoadError(new TypeError(message)), true, message)
    }
  })

  test('recognises webpack-style ChunkLoadError by name', () => {
    const err = new Error('something else')
    err.name = 'ChunkLoadError'
    assert.equal(isChunkLoadError(err), true)
  })

  test('ignores unrelated errors and non-error values', () => {
    assert.equal(isChunkLoadError(new TypeError('x is undefined')), false)
    assert.equal(isChunkLoadError('failed to fetch dynamically imported module'), false)
    assert.equal(isChunkLoadError(null), false)
    assert.equal(isChunkLoadError(undefined), false)
    assert.equal(isChunkLoadError({}), false)
  })
})
