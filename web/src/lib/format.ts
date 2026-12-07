export function formatDateTime(iso: string, language: string | undefined): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return new Intl.DateTimeFormat(language, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  }).format(date);
}

export function formatDateTimeFull(
  value: string | null | undefined,
  language: string | string[] | undefined,
  fallback = '-',
): string {
  if (!value) return fallback;
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return fallback === '-' ? value : fallback;
  return new Intl.DateTimeFormat(language, {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(date);
}

export function formatDate(
  value: string | null | undefined,
  language: string | string[] | undefined,
  fallback = '—',
): string {
  if (!value) return fallback;
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return fallback;
  return new Intl.DateTimeFormat(language, {
    dateStyle: 'medium',
  }).format(date);
}

export interface ByteSizeLabels {
  b: string;
  kb: string;
  mb: string;
}

export function formatByteSize(
  bytes: number,
  language: string | undefined,
  labels: ByteSizeLabels,
): string {
  const nf = (maximumFractionDigits: number) =>
    new Intl.NumberFormat(language, { maximumFractionDigits });
  if (bytes < 1024) return nf(0).format(bytes) + ' ' + labels.b;
  if (bytes < 1024 * 1024) return nf(1).format(bytes / 1024) + ' ' + labels.kb;
  return nf(2).format(bytes / (1024 * 1024)) + ' ' + labels.mb;
}

export function formatNumber(value: number, language: string | undefined): string {
  return new Intl.NumberFormat(language).format(value);
}
