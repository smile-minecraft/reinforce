import { useEffect, useState } from 'react'
import i18n from '../i18n'
import { registerLeaveGuard, setFallbackLeaveMessage } from './leaveGuard'

export { canLeaveCurrentPage, confirmDiscard, hasUnsavedChanges } from './leaveGuard'

setFallbackLeaveMessage(() => i18n.t('editor.inline.leaveConfirm'))

/** Registers a dirty flag for as long as the inline editing surface is mounted. */
export function registerUnsavedGuard(id: string, isDirty: () => boolean): () => void {
  return registerLeaveGuard(id, { isDirty })
}

export interface UnsavedGuardOptions {
  /** Asked instead of the unsaved-changes question while this guard is dirty. */
  message?: string
  /** Runs once the reader confirms leaving. */
  onLeave?: () => void
}

let nextGuardId = 0

export function useUnsavedGuard(
  active: boolean,
  dirty: boolean,
  { message, onLeave }: UnsavedGuardOptions = {},
): void {
  const [id] = useState(() => `inline-edit-${++nextGuardId}`)

  useEffect(() => {
    if (!active) return
    return registerLeaveGuard(id, {
      isDirty: () => dirty,
      message: message === undefined ? undefined : () => message,
      onLeave,
    })
  }, [active, dirty, id, message, onLeave])
}
