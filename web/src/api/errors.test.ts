import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'
import i18next from 'i18next'
// Errors are built structurally here: client.ts uses extensionless imports
// that Node test runner cannot resolve, and classifyApiError is structural.
function ApiError(status: number, code: string, message: string) {
  return Object.assign(new Error(message), { name: 'ApiError', status, code })
}
import {
  classifyApiError,
  isNotFoundApiError,
  isRateLimitedError,
  isRetryableApiError,
  localizedErrorKey,
  localizedErrorMessage,
  localizedErrorMessageFor,
  retryAfterSeconds,
  technicalErrorDetail,
} from './errors.ts'

function translate(en: Record<string, string>, zhTW: Record<string, string>) {
  return (locale: 'en' | 'zh-TW') => (key: string, options?: Record<string, unknown>) => {
    let text = locale === 'en' ? (en[key] ?? key) : (zhTW[key] ?? key)
    if (options) {
      for (const [k, v] of Object.entries(options)) {
        text = text.replaceAll(`{{${k}}}`, String(v))
      }
    }
    return text
  }
}

function flatten(value: unknown, prefix = ''): Record<string, string> {
  if (typeof value === 'string') return { [prefix]: value }
  if (!value || typeof value !== 'object' || Array.isArray(value)) return {}
  return Object.fromEntries(
    Object.entries(value as Record<string, unknown>).flatMap(([key, child]) =>
      Object.entries(flatten(child, prefix ? `${prefix}.${key}` : key)),
    ),
  )
}

function loadLocale(locale: string): Record<string, string> {
  const path = new URL(`../i18n/locales/${locale}.json`, import.meta.url)
  return flatten(JSON.parse(readFileSync(path, 'utf8')) as Record<string, unknown>)
}

const en = loadLocale('en')
const zhTW = loadLocale('zh-TW')
const tr = translate(en, zhTW)

describe('classifyApiError', () => {
  it('maps 401 to unauthorized', () => {
    const err = ApiError(401, 'unauthorized', 'token expired')
    assert.equal(classifyApiError(err), 'unauthorized')
    assert.equal(localizedErrorKey(err), 'common.errors.unauthorized')
  })

  it('maps invalid credentials to a dedicated category', () => {
    const err = ApiError(401, 'invalid_credentials', 'bad username or password')
    assert.equal(classifyApiError(err), 'invalidCredentials')
    assert.equal(localizedErrorKey(err), 'common.errors.invalidCredentials')
  })

  it('maps 403 to forbidden', () => {
    const err = ApiError(403, 'forbidden', 'no permission')
    assert.equal(classifyApiError(err), 'forbidden')
    assert.equal(localizedErrorKey(err), 'common.errors.forbidden')
  })

  it('maps 404 and not_found code to notFound', () => {
    assert.equal(classifyApiError(ApiError(404, 'http_404', 'missing')), 'notFound')
    assert.equal(classifyApiError(ApiError(404, 'not_found', 'missing')), 'notFound')
    assert.equal(isNotFoundApiError(ApiError(404, 'not_found', 'missing')), true)
    assert.equal(isRetryableApiError(ApiError(404, 'not_found', 'missing')), false)
  })

  it('maps 409 to conflict', () => {
    const err = ApiError(409, 'conflict', 'version mismatch')
    assert.equal(classifyApiError(err), 'conflict')
    assert.equal(localizedErrorKey(err), 'common.errors.conflict')
    assert.equal(isRetryableApiError(err), false)
  })

  it('maps 422 to validation', () => {
    const err = ApiError(422, 'validation_error', 'field is required')
    assert.equal(classifyApiError(err), 'validation')
    assert.equal(localizedErrorKey(err), 'common.errors.validation')
  })

  it('maps network failures (status 0, network_error, TypeError) to network', () => {
    assert.equal(classifyApiError(ApiError(0, 'network_error', 'offline')), 'network')
    assert.equal(classifyApiError(new TypeError('Failed to fetch')), 'network')
    assert.equal(isRetryableApiError(ApiError(0, 'network_error', 'offline')), true)
  })

  it('maps 429 to rateLimited and reads wait seconds', () => {
    const err = Object.assign(new Error('slow down'), { name: 'ApiError', status: 429, code: 'too_many_requests', retryAfter: 42, details: { retry_after_secs: 42 } })
    assert.equal(classifyApiError(err), 'rateLimited')
    assert.equal(isRateLimitedError(err), true)
    assert.equal(retryAfterSeconds(err), 42)
    assert.equal(localizedErrorKey(err), 'common.errors.rateLimited')
    assert.ok(localizedErrorMessageFor(err, tr('en'), { seconds: 42 }).includes('42'))
  })

  it('maps other failures to generic', () => {
    const err = ApiError(500, 'internal_error', 'boom')
    assert.equal(classifyApiError(err), 'generic')
    assert.equal(localizedErrorKey(err), 'common.errorGeneric')
    assert.equal(isRetryableApiError(err), true)
    assert.equal(classifyApiError(new Error('plain failure')), 'generic')
  })
})

describe('localizedErrorMessage', () => {
  it('never surfaces the backend message as primary copy', () => {
    const err = ApiError(401, 'invalid_credentials', 'RAW BACKEND invalid username or password')
    for (const locale of ['en', 'zh-TW'] as const) {
      const message = localizedErrorMessage(err, tr(locale))
      assert.ok(message.length > 0)
      assert.ok(!message.includes('RAW BACKEND'))
    }
  })

  it('gives login failures explicit localized copy in both languages', () => {
    const err = ApiError(401, 'invalid_credentials', 'invalid username or password')
    assert.equal(localizedErrorMessage(err, tr('en')), en['common.errors.invalidCredentials'])
    assert.equal(localizedErrorMessage(err, tr('zh-TW')), zhTW['common.errors.invalidCredentials'])
    assert.match(localizedErrorMessage(err, tr('en')), /username or password/i)
    assert.match(localizedErrorMessage(err, tr('zh-TW')), /帳號或密碼/)
  })

  it('keeps the raw backend text only in technical details', () => {
    const err = ApiError(422, 'validation_error', 'field title must not be empty')
    assert.equal(technicalErrorDetail(err), 'field title must not be empty')
    assert.ok(!localizedErrorMessage(err, tr('en')).includes('must not be empty'))
  })

  it('uses the shared i18n instance by default', async () => {
    const instance = i18next.createInstance()
    await instance.init({
      lng: 'en',
      resources: { en: { translation: en } },
      interpolation: { escapeValue: false },
    })
    const err = ApiError(403, 'forbidden', 'backend says no')
    assert.equal(localizedErrorMessage(err, (key) => instance.t(key) as string), en['common.errors.forbidden'])
  })
})

describe('error locale resources', () => {
  const keys = [
    'common.errors.unauthorized',
    'common.errors.forbidden',
    'common.errors.invalidCredentials',
    'common.errors.notFound',
    'common.errors.conflict',
    'common.errors.validation',
    'common.errors.network',
    'common.errors.technicalDetails',
    'common.errors.rateLimited',
    'auth.errors.setupUnavailable',
    'auth.errors.invalidSetupToken',
    'auth.errors.invalidResetToken',
    'agents.errors.ungrantable',
    'access.errors.lastAdmin',
    'access.errors.cannotDisableSelf',
  ]

  it('provides en and zh-TW copy for every category', () => {
    for (const key of keys) {
      assert.ok(en[key]?.trim(), `missing en: ${key}`)
      assert.ok(zhTW[key]?.trim(), `missing zh-TW: ${key}`)
      assert.ok(!en[key].includes('{{message}}'), `en ${key} must not interpolate backend message`)
      assert.ok(!zhTW[key].includes('{{message}}'), `zh-TW ${key} must not interpolate backend message`)
    }
  })
})
