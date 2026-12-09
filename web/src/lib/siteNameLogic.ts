/**
 * Pure fallback for the displayed site name: a configured name wins when it
 * is not blank after trimming; otherwise the product default applies. The
 * configured value is returned as-is (the server stores it trimmed).
 */
export function resolveSiteName(siteName: string | null | undefined, defaultName: string): string {
  return siteName && siteName.trim() ? siteName : defaultName
}
