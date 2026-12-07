import { FileText, Layers, Send, X } from 'lucide-react'
import { useEffect, useId, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { canOf, isPrivate } from '../api/access'
import { ApiError } from '../api/client'
import { useKnowledgeCardsByIds } from '../api/hooks/useKnowledgeCards'
import { useResourcesByIds } from '../api/hooks/useResources'
import { useProposals, usePublishEntity } from '../api/hooks/useProposals'
import type { ContentAccess, KnowledgeCard, Resource, ReviseEntityKind } from '../api/types'
import { parseProposalTarget } from '../api/types'
import { Notice } from '../components/Notice'
import { Pill } from '../components/Pill'
import { publishBundle, referencedBy, type PublishRoot } from './publishBundle'

/**
 * "Push to the public library" on a private record the viewer owns. The
 * dialog lists what travels along before anything is sent; once a request
 * waits, the page says so and links to it instead of offering a second send.
 */
export function PublishAction({ root }: { root: PublishRoot & { data: ContentAccess } }) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const show = isPrivate(root.data) && canOf(root.data).publish
  const pendingQuery = useProposals('pending', { mine: true, enabled: show })
  const waiting = (pendingQuery.data ?? []).find((proposal) => {
    const target = parseProposalTarget(proposal.target)
    return target.kind === root.kind && target.id === root.data.id
  })
  if (!show) return null

  const dialog = open && (
    <PublishDialog
      root={root}
      replacing={Boolean(waiting?.outdated)}
      onClose={() => setOpen(false)}
    />
  )

  if (waiting && !waiting.outdated) {
    // The dialog stays mounted so its "sent" step survives the list refresh.
    return (
      <>
        <Link
          to={`/triage/${encodeURIComponent(waiting.id)}`}
          className="rf-btn rf-btn-soft rf-btn-sm"
          title={t('publish.waitingHint')}
        >
          <Send className="h-4 w-4" aria-hidden="true" />
          {t('publish.waiting')}
        </Link>
        {dialog}
      </>
    )
  }

  return (
    <>
      <button type="button" onClick={() => setOpen(true)} className="rf-btn rf-btn-soft rf-btn-sm">
        <Send className="h-4 w-4" aria-hidden="true" />
        {waiting ? t('publish.sendAgain') : t('publish.button')}
      </button>
      {dialog}
    </>
  )
}

function PublishDialog({
  root,
  replacing,
  onClose,
}: {
  root: PublishRoot & { data: ContentAccess }
  replacing: boolean
  onClose: () => void
}) {
  const { t } = useTranslation()
  const headingId = useId()
  const closeRef = useRef<HTMLButtonElement>(null)
  const publish = usePublishEntity()
  const [error, setError] = useState<string | null>(null)
  const [sentId, setSentId] = useState<string | null>(null)
  const ownerId = root.data.owner?.id ?? ''

  // Cards first, so their images can be followed in a second pass.
  const firstPass = useMemo(() => referencedBy(root, () => null), [root])
  const cardQueries = useKnowledgeCardsByIds(firstPass.cardIds)
  const cards = new Map<string, KnowledgeCard>(
    cardQueries.flatMap((query) => (query.data ? [[query.data.id, query.data] as const] : [])),
  )
  const refs = referencedBy(root, (id) => cards.get(id) ?? null)
  const resourceQueries = useResourcesByIds(refs.resourceIds)
  const resources = new Map<string, Resource>(
    resourceQueries.flatMap((query) => (query.data ? [[query.data.id, query.data] as const] : [])),
  )
  const cardsLoading = [...cardQueries, ...resourceQueries].some((query) => query.isLoading)
  const bundle = publishBundle(
    root,
    ownerId,
    (id) => cards.get(id) ?? null,
    (id) => resources.get(id) ?? null,
  )
  const travelling = bundle.cardIds.flatMap((id) => {
    const card = cards.get(id)
    return card ? [card] : []
  })
  const staysPublic = firstPass.cardIds.length - bundle.cardIds.length

  useEffect(() => {
    closeRef.current?.focus()
  }, [])

  async function send() {
    setError(null)
    try {
      const created = await publish.mutateAsync({ kind: root.kind as ReviseEntityKind, id: root.data.id })
      setSentId(created.id)
    } catch (err) {
      setError(
        err instanceof ApiError && err.status === 403
          ? t('publish.errorForbidden')
          : t('common.errorGeneric'),
      )
    }
  }

  const title = 'title' in root.data && root.data.title ? String(root.data.title) : t(`triage.ops.${root.kind}`)

  return (
    <div
      className="fixed inset-0 z-50 flex items-end justify-center sm:items-center sm:p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby={headingId}
      data-no-swipe="true"
      onKeyDown={(event) => {
        if (event.key === 'Escape' && !publish.isPending) onClose()
      }}
    >
      <button
        type="button"
        tabIndex={-1}
        aria-label={t('common.close')}
        disabled={publish.isPending}
        onClick={onClose}
        className="rf-scrim fixed inset-0"
      />
      <div className="relative z-10 flex max-h-[92dvh] w-full max-w-lg flex-col rounded-t-2xl border border-border bg-surface shadow-2xl sm:rounded-2xl">
        <div className="flex items-start justify-between gap-3 px-5 pt-5">
          <div className="min-w-0">
            <h2 id={headingId} className="text-lg font-semibold text-ink">
              {sentId ? t('publish.sentTitle') : t('publish.title')}
            </h2>
            {!sentId && (
              <p className="mt-1 text-sm text-pretty text-ink-muted">
                {replacing ? t('publish.replacingIntro') : t('publish.intro')}
              </p>
            )}
          </div>
          <button
            ref={closeRef}
            type="button"
            disabled={publish.isPending}
            onClick={onClose}
            aria-label={t('common.close')}
            className="rf-icon-btn -mr-2 -mt-1"
          >
            <X className="h-5 w-5" />
          </button>
        </div>

        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
          {sentId ? (
            <p className="text-sm text-ink">{t('publish.sentBody', { title })}</p>
          ) : (
            <>
              <section aria-labelledby={`${headingId}-list`} className="space-y-2">
                <h3 id={`${headingId}-list`} className="text-sm font-semibold text-ink">
                  {t('publish.bundleHeading')}
                </h3>
                <ul className="divide-y divide-border rounded-xl border border-border">
                  <li className="flex min-h-11 items-center gap-3 px-3 py-2.5">
                    <FileText className="h-4 w-4 shrink-0 text-accent" aria-hidden="true" />
                    <span className="min-w-0 flex-1 truncate text-sm font-medium text-ink">{title}</span>
                    <Pill tone="accent">{t(`triage.ops.${root.kind}`)}</Pill>
                  </li>
                  {travelling.map((card) => (
                    <li key={card.id} className="flex min-h-11 items-center gap-3 px-3 py-2.5">
                      <Layers className="h-4 w-4 shrink-0 text-ink-muted" aria-hidden="true" />
                      <span className="min-w-0 flex-1 truncate text-sm text-ink">{card.title}</span>
                      <Pill tone="warn">{t('publish.alsoPrivate')}</Pill>
                    </li>
                  ))}
                  {bundle.resourceIds.map((id) => (
                    <li key={id} className="flex min-h-11 items-center gap-3 px-3 py-2.5">
                      <FileText className="h-4 w-4 shrink-0 text-ink-muted" aria-hidden="true" />
                      <span className="min-w-0 flex-1 truncate text-sm text-ink">
                        {resources.get(id)?.title ?? t('publish.resource')}
                      </span>
                      <Pill tone="warn">{t('publish.alsoPrivate')}</Pill>
                    </li>
                  ))}
                </ul>
                {cardsLoading ? (
                  <p className="text-sm text-ink-muted">{t('publish.checking')}</p>
                ) : (
                  <div className="space-y-1 text-sm text-ink-muted">
                    <p>
                      {travelling.length + bundle.resourceIds.length > 0
                        ? t('publish.bundleCount', { count: travelling.length + bundle.resourceIds.length })
                        : t('publish.bundleNone')}
                    </p>
                    {staysPublic > 0 && <p>{t('publish.alreadyPublic', { count: staysPublic })}</p>}
                  </div>
                )}
              </section>
              <p className="text-sm text-ink-muted">{t('publish.afterSend')}</p>
              {error && <Notice tone="bad">{error}</Notice>}
            </>
          )}
        </div>

        <div className="pb-safe flex flex-wrap justify-end gap-2 border-t border-border px-5 py-4">
          {sentId ? (
            <>
              <Link to="/requests" className="rf-btn rf-btn-quiet">
                {t('publish.viewRequests')}
              </Link>
              <button type="button" className="rf-btn rf-btn-primary" onClick={onClose}>
                {t('publish.done')}
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                className="rf-btn rf-btn-quiet"
                disabled={publish.isPending}
                onClick={onClose}
              >
                {t('common.cancel')}
              </button>
              <button
                type="button"
                className="rf-btn rf-btn-primary"
                disabled={publish.isPending || cardsLoading}
                onClick={() => void send()}
              >
                <Send className="h-4 w-4" aria-hidden="true" />
                {publish.isPending ? t('publish.sending') : t('publish.send')}
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  )
}
