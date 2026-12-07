import { useTranslation } from 'react-i18next'
import {
  currentMockPersona,
  MOCK_PERSONA_IDS,
  MOCK_PERSONA_STORAGE_KEY,
  type MockPersonaId,
} from '../api/mock/library'

/**
 * Mock-only account switcher, so a reviewer can compare what a learner, the
 * record owner, a contributor and an administrator are allowed to do.
 */
export default function MockPersonaSwitcher() {
  const { t } = useTranslation()
  const current = currentMockPersona().id

  function choose(next: MockPersonaId) {
    try {
      window.sessionStorage.setItem(MOCK_PERSONA_STORAGE_KEY, next)
    } catch {
      // Without session storage the URL parameter still selects the account.
    }
    const url = new URL(window.location.href)
    url.searchParams.set('mockUser', next)
    // Every cached read carries `can` for the old account, so start over.
    window.location.assign(url.toString())
  }

  return (
    <label className="block space-y-1 px-1 text-xs font-medium text-ink-muted">
      <span>{t('mockPersona.label')}</span>
      <select
        value={current}
        onChange={(event) => choose(event.target.value as MockPersonaId)}
        className="rf-field min-h-9 w-full py-1 text-sm"
      >
        {MOCK_PERSONA_IDS.map((id) => (
          <option key={id} value={id}>
            {t(`mockPersona.${id}`)}
          </option>
        ))}
      </select>
    </label>
  )
}
