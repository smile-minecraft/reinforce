import { useTranslation } from 'react-i18next'
import { useMeta } from '../api/hooks/useAuth'
import { resolveSiteName } from './siteNameLogic.ts'

export { resolveSiteName } from './siteNameLogic.ts'

/**
 * The single source for the displayed site name. Reads the meta query's
 * site_name; null or blank falls back to the localized product name.
 * This hook is the only place allowed to read the product name for display.
 */
export function useSiteName(): string {
  const { t } = useTranslation()
  const { data: meta } = useMeta()
  return resolveSiteName(meta?.site_name, t('app.name'))
}

/** The product default site name, for placeholders and hint copy. */
export function useDefaultSiteName(): string {
  const { t } = useTranslation()
  return t('app.name')
}
