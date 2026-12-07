/**
 * Asking before an upload is abandoned.
 *
 * An unfinished upload is not an unsaved edit: nothing has been typed, and what
 * leaving costs is the picture the learner picked. The shared workspace guard
 * (`workspace/unsavedGuard.ts`) can only speak about unsaved changes, so the
 * upload surface registers the question it needs here. Confirming a leave
 * cancels the transfer, which keeps the page free of a block whose picture
 * never arrived.
 */

interface UploadGuard {
  /** The question to ask, in the language the page is in right now. */
  question: string
  /** Cancels the transfer, so nothing is inserted as the page goes away. */
  abandon: () => void
}

const guards = new Map<number, UploadGuard>()
let installed = false
let nextGuardId = 0

/** The upload that owns the question; the surface allows one at a time. */
function pendingGuard(): UploadGuard | null {
  let last: UploadGuard | null = null
  for (const guard of guards.values()) last = guard
  return last
}

function install(): void {
  if (installed || typeof window === 'undefined' || typeof document === 'undefined') return
  installed = true

  window.addEventListener('beforeunload', (event) => {
    const guard = pendingGuard()
    if (!guard) return
    event.preventDefault()
    // Chrome and Safari require a non-empty return value.
    event.returnValue = guard.question
  })

  // The app navigates with plain anchors, so a click is the moment to ask.
  document.addEventListener(
    'click',
    (event) => {
      // Another guard already stopped this click and asked its own question.
      if (event.defaultPrevented) return
      const guard = pendingGuard()
      if (!guard) return
      if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
        return
      }
      const target = event.target
      if (!(target instanceof Element)) return
      const anchor = target.closest('a[href]') as HTMLAnchorElement | null
      if (!anchor || anchor.target === '_blank' || anchor.hasAttribute('download')) return
      const url = new URL(anchor.href, window.location.href)
      if (url.origin !== window.location.origin) return
      if (window.confirm(guard.question)) {
        // Leaving abandons the picture, so no half-made block is left behind.
        guard.abandon()
        return
      }
      event.preventDefault()
      event.stopPropagation()
    },
    true,
  )
}

/** Registers one upload in flight; returns the cleanup that ends it. */
export function registerUploadLeaveGuard(question: string, abandon: () => void): () => void {
  install()
  const id = ++nextGuardId
  guards.set(id, { question, abandon })
  return () => {
    guards.delete(id)
  }
}
