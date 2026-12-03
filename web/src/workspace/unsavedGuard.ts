import { useEffect, useState } from 'react'
import i18n from '../i18n'

interface Guard {
  isDirty: () => boolean
}

const guards = new Map<string, Guard>()
let installed = false

function message(): string {
  return i18n.t('editor.inline.leaveConfirm')
}

function install() {
  if (installed || typeof window === 'undefined') return
  installed = true

  window.addEventListener('beforeunload', (event) => {
    if (!hasUnsavedChanges()) return
    event.preventDefault()
    // Chrome and Safari require a non-empty return value.
    event.returnValue = message()
  })

  // react-router's BrowserRouter has no data router blocker, so internal
  // anchors are intercepted while an inline editor is dirty.
  document.addEventListener(
    'click',
    (event) => {
      if (event.defaultPrevented || !hasUnsavedChanges()) return
      if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
        return
      }
      const target = event.target
      if (!(target instanceof Element)) return
      const anchor = target.closest('a[href]') as HTMLAnchorElement | null
      if (!anchor || anchor.target === '_blank' || anchor.hasAttribute('download')) return
      const url = new URL(anchor.href, window.location.href)
      if (url.origin !== window.location.origin) return
      if (!confirmDiscard()) {
        event.preventDefault()
        event.stopPropagation()
      }
    },
    true,
  )
}

export function hasUnsavedChanges(): boolean {
  for (const guard of guards.values()) {
    if (guard.isDirty()) return true
  }
  return false
}

export function confirmDiscard(): boolean {
  return window.confirm(message())
}

/** Registers a dirty flag for as long as the inline editing surface is mounted. */
export function registerUnsavedGuard(id: string, isDirty: () => boolean): () => void {
  install()
  guards.set(id, { isDirty })
  return () => {
    guards.delete(id)
  }
}

/** Returns true when navigation may continue. */
export function canLeaveCurrentPage(): boolean {
  return !hasUnsavedChanges() || confirmDiscard()
}

let nextGuardId = 0

export function useUnsavedGuard(active: boolean, dirty: boolean): void {
  const [dirtyBox] = useState({ current: dirty })
  dirtyBox.current = dirty
  const [id] = useState(() => `inline-edit-${++nextGuardId}`)

  useEffect(() => {
    if (!active) return
    return registerUnsavedGuard(id, () => dirtyBox.current)
  }, [active, id, dirtyBox])
}
