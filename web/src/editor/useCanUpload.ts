import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'

/**
 * Whether this account may store new files.
 *
 * The server answers `can_upload()` with the same rule as proposal rights for a
 * browser session, so the session capability it already exposes is the signal;
 * a token-scoped caller cannot reach the inline editor anyway.
 */
export function useCanUpload(): boolean {
  const status = useAuthStatus()
  const session = useAuthSession(Boolean(status.data?.authenticated))
  return Boolean(session.data?.caps?.includes('submit'))
}
