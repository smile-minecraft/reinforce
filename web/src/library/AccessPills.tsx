import { useTranslation } from 'react-i18next'
import { useAuthSession } from '../api/hooks/useAuth'
import type { ContentAccess } from '../api/types'
import { Pill } from '../components/Pill'

/** Visibility and owner of one record, as the server reported them. */
export function AccessPills({ entity }: { entity: ContentAccess }) {
  const { t } = useTranslation()
  const { data: session } = useAuthSession()
  if (!entity.visibility && !entity.owner) return null
  const mine = Boolean(entity.owner && session?.user_id === entity.owner.id)
  return (
    <>
      {entity.visibility === 'private' ? (
<Pill tone="warn">{t('access.private')}</Pill>
      ) : entity.visibility === 'public' ? (
<Pill tone="info">{t('access.public')}</Pill>
      ) : null}
      {entity.owner && (
        <Pill tone={mine ? 'accent' : 'neutral'}>
          {mine ? t('access.ownerYou') : t('access.ownedBy', { name: entity.owner.display_name })}
        </Pill>
      )}
    </>
  )
}
