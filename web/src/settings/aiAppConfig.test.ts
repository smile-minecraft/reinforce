import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { AI_APPS, buildAppConfig, configCarriesKey, isValidConnectionName, mcpUrl, suggestedConnectionName } from './aiAppConfig.ts'
import { buildHttpConfig } from './settingsLogic.ts'

const byId = (id: string) => AI_APPS.find((app) => app.id === id)

describe('AI_APPS', () => {
  it('offers Claude, ChatGPT, Cursor and Other in order', () => {
    assert.deepEqual(AI_APPS.map((app) => app.id), ['claude', 'chatgpt', 'cursor', 'other'])
    assert.deepEqual(AI_APPS.map((app) => app.format), ['json', 'url', 'json', 'json'])
  })
})

describe('buildAppConfig', () => {
  it('gives JSON clients the filled-in config in invite mode', () => {
    const origin = 'https://r.example.org'
    assert.equal(buildAppConfig(byId('claude')!, origin, true, 'key-1'), buildHttpConfig(origin, true, 'key-1'))
    assert.equal(buildAppConfig(byId('cursor')!, origin, true, 'key-1'), buildHttpConfig(origin, true, 'key-1'))
    assert.equal(buildAppConfig(byId('other')!, origin, true, 'key-1'), buildHttpConfig(origin, true, 'key-1'))
  })

  it('gives ChatGPT the bare url, which signs in on first use', () => {
    assert.equal(buildAppConfig(byId('chatgpt')!, 'https://r.example.org/', true, 'key-1'), 'https://r.example.org/mcp')
  })

  it('gives key-free configs in single mode for every app', () => {
    for (const app of AI_APPS) {
      const text = buildAppConfig(app, 'http://127.0.0.1:3000/', false)
      assert.equal(text.includes('Authorization'), false, app.id)
      assert.equal(text.includes('<agent-token>'), false, app.id)
    }
    assert.deepEqual(JSON.parse(buildAppConfig(byId('claude')!, 'http://127.0.0.1:3000/', false)), {
      mcpServers: { reinforce: { url: 'http://127.0.0.1:3000/mcp' } },
    })
  })

  it('uses the placeholder until a key exists', () => {
    const text = buildAppConfig(byId('claude')!, 'https://r.example.org', true)
    assert.match(text, /Bearer <agent-token>/)
  })
})

describe('mcpUrl and configCarriesKey', () => {
  it('trims trailing slashes', () => {
    assert.equal(mcpUrl('http://localhost:3000///'), 'http://localhost:3000/mcp')
  })

  it('only JSON invite configs carry the key', () => {
    assert.equal(configCarriesKey(byId('claude')!, true), true)
    assert.equal(configCarriesKey(byId('chatgpt')!, true), false)
    assert.equal(configCarriesKey(byId('claude')!, false), false)
  })
})

describe('suggestedConnectionName', () => {
  it('always produces a name the server accepts', () => {
    for (const app of AI_APPS) {
      for (const plan of ['readonly', 'propose', 'full', 'custom']) {
        const name = suggestedConnectionName(app.name, plan)
        assert.ok(isValidConnectionName(name), name)
      }
    }
    assert.equal(suggestedConnectionName('ChatGPT', 'propose'), 'ChatGPT - read and propose')
    assert.ok(isValidConnectionName(suggestedConnectionName('助理 · 測試', 'full')))
  })
  it('rejects names the server refuses', () => {
    assert.equal(isValidConnectionName('Claude · 只能閱讀'), false)
    assert.equal(isValidConnectionName('a'.repeat(65)), false)
    assert.equal(isValidConnectionName('Claude - read only'), true)
  })
})
