/**
 * One place that decides whether the reader may leave the current page.
 *
 * Every surface with something to lose registers a guard: an inline editor
 * with unsaved text, an image still uploading. Every way out asks this module:
 * an internal link, closing the browser tab, and the workspace switching or
 * closing a tab (through `canLeaveCurrentPage`). Keeping a single registry
 * means one question per attempt to leave, never two stacked dialogs, and a
 * surface cannot be forgotten by one of the exits.
 *
 * This module stays free of i18n so it can be tested on its own;
 * `unsavedGuard.ts` supplies the default wording.
 */

export interface LeaveGuard {
  /** Whether leaving now would lose something. */
  isDirty: () => boolean
  /**
   * The question to ask instead of the generic unsaved-changes one, when this
   * guard knows better what leaving costs (an upload in flight, for example).
   */
  message?: () => string
  /** Runs once the reader confirms leaving, such as cancelling a transfer. */
  onLeave?: () => void
}

const guards = new Map<string, LeaveGuard>()
let installed = false
let fallbackMessage: () => string = () => ''

/** Sets the generic question asked when no dirty guard brings its own. */
export function setFallbackLeaveMessage(message: () => string): void {
  fallbackMessage = message
}

function dirtyGuards(): LeaveGuard[] {
  return [...guards.values()].filter((guard) => guard.isDirty())
}

/**
 * The question for this attempt to leave. A guard with its own question
 * outranks the generic one, because it names what is actually lost.
 */
export function leaveMessage(dirty: readonly LeaveGuard[] = dirtyGuards()): string {
  const specific = dirty.find((guard) => guard.message)
  return specific?.message?.() ?? fallbackMessage()
}

export function hasUnsavedChanges(): boolean {
  return dirtyGuards().length > 0
}

/** Asks once; on yes, every dirty guard lets go of what it was holding. */
export function confirmDiscard(): boolean {
  const dirty = dirtyGuards()
  if (!window.confirm(leaveMessage(dirty))) return false
  for (const guard of dirty) guard.onLeave?.()
  return true
}

/** Returns true when navigation may continue. */
export function canLeaveCurrentPage(): boolean {
  return !hasUnsavedChanges() || confirmDiscard()
}

function install(): void {
  if (installed || typeof window === 'undefined' || typeof document === 'undefined') return
  installed = true

  window.addEventListener('beforeunload', (event) => {
    if (!hasUnsavedChanges()) return
    event.preventDefault()
    // Chrome and Safari require a non-empty return value.
    event.returnValue = leaveMessage()
  })

  // react-router's BrowserRouter has no data router blocker, so internal
  // anchors are intercepted while something would be lost.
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

/** Registers a guard for as long as its surface needs it; returns the cleanup. */
export function registerLeaveGuard(id: string, guard: LeaveGuard): () => void {
  install()
  guards.set(id, guard)
  return () => {
    guards.delete(id)
  }
}
