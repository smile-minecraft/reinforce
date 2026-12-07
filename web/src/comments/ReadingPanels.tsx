import { History, MessageSquare, X } from 'lucide-react'
import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { canOf } from '../api/access'
import type { ContentAccess, ReviseEntityKind, ReviseableEntity } from '../api/types'
import { useComments } from '../api/hooks/useComments'
import { CommentPanel } from './CommentPanel'
import { VersionHistoryPanel } from '../versions/VersionHistoryPanel'
import { selectorFromSelection, locateInBlock } from './anchorLogic'

type PanelKind = 'comments' | 'versions'

interface Props {
  kind: ReviseEntityKind
  /** The record being read; `can` decides whether either panel exists. */
  entity: ContentAccess & ReviseableEntity
  /** Rendered text of every commentable block, for the detached split. */
  blockTexts: string[]
  /** Blocks the reader may select, with the ref their quotes carry. */
  blocks: { ref: string; text: string }[]
  children: ReactNode
}

/**
 * Wraps a reading page with its comment and history rail. Private records
 * render the bare page: no selection capture, no buttons, no drawer.
 * On wide screens the rail is the right sidebar; on phones the same panels
 * open as a bottom drawer, one screen-tall sheet at a time.
 */
export function ReadingPanels({ kind, entity, blockTexts, blocks, children }: Props) {
  const { t } = useTranslation()
  const can = canOf(entity)
  const canComment = can.comment
  const canHistory = entity.visibility !== 'private'
  const [panel, setPanel] = useState<PanelKind | null>(null)
  const [pending, setPending] = useState<ReturnType<typeof selectorFromSelection> | null>(null)
  const [selectionBox, setSelectionBox] = useState<{ x: number; y: number } | null>(null)
  const pendingRef = useRef(pending)
  pendingRef.current = pending
  const rootRef = useRef<HTMLDivElement>(null)
  const { data: threads } = useComments(kind, entity.id, canComment)
  const openCount = (threads ?? []).filter((thread) => !thread.resolved).length

  const captureSelection = useCallback(() => {
    if (!canComment) return
    const selection = window.getSelection()
    if (!selection || selection.isCollapsed) return
    const text = selection.toString().trim()
    if (!text) {
      setSelectionBox(null)
      return
    }
    const anchorNode = selection.anchorNode
    if (!anchorNode) return
    const host = anchorNode.nodeType === Node.ELEMENT_NODE ? (anchorNode as Element) : anchorNode.parentElement
    const blockEl = host?.closest<HTMLElement>('[data-comment-block]')
    if (!blockEl || !rootRef.current?.contains(blockEl)) return
    const ref = blockEl.dataset.commentBlock ?? null
    const blockText = blockEl.textContent ?? ''
    const rect = selection.getRangeAt(0).getBoundingClientRect()
    setSelectionBox({ x: rect.left + rect.width / 2, y: rect.top })
    if (panel === 'comments') {
      const sameSelection =
        pendingRef.current?.exact === text && pendingRef.current?.block_ref === ref
      if (!sameSelection) setPending(selectorFromSelection(text, blockText, ref))
    }
  }, [canComment, panel])

  useEffect(() => {
    if (!canComment) return
    const onUp = () => window.setTimeout(captureSelection, 0)
    document.addEventListener('mouseup', onUp)
    document.addEventListener('touchend', onUp)
    return () => {
      document.removeEventListener('mouseup', onUp)
      document.removeEventListener('touchend', onUp)
    }
  }, [canComment, captureSelection])

  const jumpToBlock = useCallback(
    (blockRef: string | null, exact: string) => {
      const root = rootRef.current
      if (!root) return
      const candidates = blockRef
        ? Array.from(root.querySelectorAll<HTMLElement>(`[data-comment-block="${CSS.escape(blockRef)}"]`))
        : []
      const all = Array.from(root.querySelectorAll<HTMLElement>('[data-comment-block]'))
      const pool = candidates.length > 0 ? candidates : all
      for (const el of pool) {
        const hit = locateInBlock({ exact, prefix: '', suffix: '' }, el.textContent ?? '')
        if (hit) {
          el.scrollIntoView({ behavior: 'smooth', block: 'center' })
          return
        }
      }
      pool[0]?.scrollIntoView({ behavior: 'smooth', block: 'center' })
    },
    [],
  )

  const panelBody = (onClose: () => void) => (
    <>
      <div className="flex shrink-0 gap-1 border-b border-border p-2" role="tablist" aria-label={t('comments.title')}>
        <button
          type="button"
          role="tab"
          aria-selected={panel === 'comments'}
          onClick={() => setPanel('comments')}
          className={`rf-btn rf-btn-sm ${panel === 'comments' ? 'rf-btn-primary' : 'rf-btn-ghost'}`}
        >
          <MessageSquare className="h-4 w-4" />
          {t('comments.title')}
          {openCount > 0 && <span className="tabular-nums">({openCount})</span>}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={panel === 'versions'}
          onClick={() => setPanel('versions')}
          className={`rf-btn rf-btn-sm ${panel === 'versions' ? 'rf-btn-primary' : 'rf-btn-ghost'}`}
        >
          <History className="h-4 w-4" />
          {t('versions.title')}
        </button>
        <button type="button" onClick={onClose} aria-label={t('common.close')} className="rf-icon-btn ml-auto">
          <X className="h-5 w-5" />
        </button>
      </div>
      {panel === 'comments' ? (
        <CommentPanel
          kind={kind}
          id={entity.id}
          canComment={canComment}
          blockTexts={blockTexts}
          pendingAnchor={pending}
          onPendingConsumed={() => setPending(null)}
          onJumpToBlock={jumpToBlock}
          onClose={onClose}
        />
      ) : (
        <VersionHistoryPanel kind={kind} id={entity.id} entity={entity} onClose={onClose} />
      )}
    </>
  )

  if (!canComment && !canHistory) {
    return <div ref={rootRef}>{children}</div>
  }

  return (
    <div ref={rootRef} className="flex min-h-0 flex-1 flex-col">
      <div className="flex flex-wrap items-center gap-2 px-1 pb-3">
        {canComment && (
          <button
            type="button"
            onClick={() => setPanel(panel === 'comments' ? null : 'comments')}
            aria-expanded={panel === 'comments'}
            className="rf-btn rf-btn-quiet rf-btn-sm"
          >
            <MessageSquare className="h-4 w-4" />
            {t('comments.title')}
            {openCount > 0 && <span className="tabular-nums">({openCount})</span>}
          </button>
        )}
        {canHistory && (
          <button
            type="button"
            onClick={() => setPanel(panel === 'versions' ? null : 'versions')}
            aria-expanded={panel === 'versions'}
            className="rf-btn rf-btn-quiet rf-btn-sm"
          >
            <History className="h-4 w-4" />
            {t('versions.title')}
          </button>
        )}
        {canComment && <span className="text-xs text-ink-muted">{t('comments.selectHint')}</span>}
      </div>

      <div className="flex min-h-0 flex-1 gap-6">
        <div className="min-w-0 flex-1">{children}</div>
        {panel && (
          <aside
            className="sticky top-4 hidden max-h-[calc(100dvh-6rem)] w-80 shrink-0 flex-col overflow-hidden rounded-2xl border border-border bg-surface shadow-sm lg:flex"
            aria-label={panel === 'comments' ? t('comments.title') : t('versions.title')}
          >
            {panelBody(() => setPanel(null))}
          </aside>
        )}
      </div>

      {panel === null && selectionBox && (
        <button
          type="button"
          onClick={() => {
            const selection = window.getSelection()
            const text = selection?.toString().trim() ?? ''
            const anchorNode = selection?.anchorNode
            if (text && anchorNode) {
              const host = anchorNode.nodeType === Node.ELEMENT_NODE ? (anchorNode as Element) : anchorNode.parentElement
              const blockEl = host?.closest<HTMLElement>('[data-comment-block]')
              if (blockEl && rootRef.current?.contains(blockEl)) {
                setPending(selectorFromSelection(text, blockEl.textContent ?? '', blockEl.dataset.commentBlock ?? null))
              }
            }
            setSelectionBox(null)
            setPanel('comments')
          }}
          className="rf-btn rf-btn-primary rf-btn-sm fixed z-40 -translate-x-1/2 shadow-lg"
          style={{ left: selectionBox.x, top: selectionBox.y - 44 }}
        >
          <MessageSquare className="h-4 w-4" />
          {t('comments.floating')}
        </button>
      )}

      {panel && (
        <div className="fixed inset-0 z-50 flex items-end lg:hidden" role="dialog" aria-modal="true" aria-label={panel === 'comments' ? t('comments.title') : t('versions.title')}>
          <button type="button" aria-label={t('common.close')} tabIndex={-1} onClick={() => setPanel(null)} className="fixed inset-0 rf-scrim" />
          <div className="relative z-10 flex max-h-[85dvh] w-full flex-col rounded-t-2xl border-t border-border bg-surface shadow-xl">
            {panelBody(() => setPanel(null))}
          </div>
        </div>
      )}
    </div>
  )
}
