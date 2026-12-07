import type { TFunction } from 'i18next'

type DateLocale = string | string[]

/**
 * Format an ISO timestamp for the current UI language.
 *
 * Server timestamps stay ISO strings on the wire; presentation follows
 * i18next.language, so switching zh-TW / en also re-renders dates in the
 * matching locale. Missing timestamps render as the caller fallback
 * (usually an em dash or a localized never).
 */
export function formatDateTime(
  value: string | null | undefined,
  locale: DateLocale,
  fallback = '—',
): string {
  if (!value) return fallback
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return fallback
  return new Intl.DateTimeFormat(locale, {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(date)
}

export function formatDate(
  value: string | null | undefined,
  locale: DateLocale,
  fallback = '—',
): string {
  if (!value) return fallback
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return fallback
  return new Intl.DateTimeFormat(locale, {
    dateStyle: 'medium',
  }).format(date)
}

/** Convenience wrapper for components that already hold a translator. */
export function formatDateTimeForT(
  value: string | null | undefined,
  t: TFunction,
  fallback = '—',
): string {
  return formatDateTime(value, languageOf(t), fallback)
}

function languageOf(t: TFunction): DateLocale {
  const language = (t as { language?: string }).language
  return language ?? 'zh-TW'
}
