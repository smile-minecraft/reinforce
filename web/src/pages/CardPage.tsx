import { Pencil } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useParams } from 'react-router'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import {
  useGraphNeighbors,
  useKnowledgeCard,
  useKnowledgeCardsByIds,
} from '../api/hooks/useKnowledgeCards'
import { useCreateSession } from '../api/hooks/useStudySession'
import { AnchorDrawer } from '../components/AnchorDrawer'
import { KnowledgeCardView } from '../components/KnowledgeCardView'
import { CardTagRow, PillRow } from '../components/Pill'
import { ErrorNotice, Notice } from '../components/Notice'
import { LiveCardEditor } from '../editor/live/LiveCardEditor.tsx'
import { blocksToMarkdown } from '../editor/live/documentModel.ts'
import { UnsavedDraftNotice } from '../editor/live/DraftNotices.tsx'
import { saveSessionConfig } from '../study/sessionConfig'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { canLeaveCurrentPage } from '../workspace/unsavedGuard.ts'
import { useEditingMode } from '../workspace/editQuery.ts'
import { canOf } from '../api/access'
import { AccessPills } from '../library/AccessPills'
import { PublishAction } from '../library/PublishAction'
import { useDirectWriteAdapter } from '../library/directWrite'
import { ReadingPanels } from '../comments/ReadingPanels.tsx'
import { commentableBlocks } from '../comments/commentableBlocks.ts'
import type { KnowledgeCard } from '../api/types'

export function CardPage() {
  const { id } = useParams()
  const { t } = useTranslation()
  const { openTab, setTabTitle } = useWorkspace()
  const { data: card, isLoading, error, refetch } = useKnowledgeCard(id)
  const { data: neighbors = [] } = useGraphNeighbors('card', id, 1)
  const createSession = useCreateSession()

  const [activeAnchorId, setActiveAnchorId] = useState<string | null>(null)
  const [drillError, setDrillError] = useState<string | null>(null)
  const [editing, setEditing] = useEditingMode()
  const saveAdapter = useDirectWriteAdapter<KnowledgeCard>('knowledge_card', id ?? '')

  useEffect(() => {
    if (id && card?.title) {
      setTabTitle(`card:${id}`, card.title)
    }
  }, [id, card?.title, setTabTitle])

  async function drillCard() {
    if (!card) return
    setDrillError(null)
    try {
      const res = await createSession.mutateAsync({
        mode: 'topic_drill',
        knowledge_card_ids: [card.id],
      })
      if (res.question_count === 0) {
        setDrillError(t('study.options.emptySessionError'))
        return
      }
      const cfg = { mode: 'topic_drill' as const, secondsPerQuestion: null, totalTimeSecs: null }
      saveSessionConfig(res.session_id, cfg)
      openTab({
        id: `session:${res.session_id}`,
        kind: 'session',
        path: `/study/session/${encodeURIComponent(res.session_id)}`,
        titleKey: 'workspace.tabs.reviewWithTitle',
        navOptions: { title: card.title },
        navState: cfg,
      })
    } catch (err) {
      setDrillError(localizedErrorMessage(err, asApiErrorTranslator(t)))
    }
  }

  if (isLoading) {
    return (
      <div className="flex flex-1 items-center justify-center text-sm text-ink-muted">
        {t('common.loading')}
      </div>
    )
  }

  if (error || !card) {
    return (
      <div className="p-6">
        <ErrorNotice error={error} onRetry={() => void refetch()} backTo="/" />
      </div>
    )
  }

  const relatedIds = [
    ...new Set(
      neighbors
        .filter((n) => n.endpoint.kind === 'card' && n.endpoint.id !== card.id)
        .map((n) => n.endpoint.id),
    ),
  ]

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="rf-page space-y-10">
        <div className="space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <PillRow label={t('access.label')}>
              <AccessPills entity={card} />
            </PillRow>
            <div className="flex flex-wrap items-center gap-2">
              {!editing && <PublishAction root={{ kind: 'knowledge_card', data: card }} />}
              {!editing && canOf(card).edit && (
                <button
                  type="button"
                  onClick={() => setEditing(true)}
                  className="rf-btn rf-btn-quiet rf-btn-sm"
                >
                  <Pencil className="h-4 w-4" />
                  {t('editor.inline.editButton')}
                </button>
              )}
            </div>
          </div>
          {drillError && <Notice tone="warn">{drillError}</Notice>}
          {!editing && canOf(card).edit && (
            <UnsavedDraftNotice
              kind="card"
              id={card.id}
              opened={{ title: card.title, markdown: blocksToMarkdown(card.blocks) }}
              onContinue={() => setEditing(true)}
            />
          )}
          {editing ? (
            <LiveCardEditor
              card={card}
              saveAdapter={saveAdapter}
              onDone={() => {
                if (canLeaveCurrentPage()) setEditing(false)
              }}
            />
          ) : card.visibility === 'public' && canOf(card).comment ? (
            <ReadingPanels
              kind="knowledge_card"
              entity={card}
              blockTexts={commentableBlocks(card).map((block) => block.text)}
              blocks={commentableBlocks(card)}
            >
              <KnowledgeCardView
                card={card}
                level={1}
                size="page"
                onOpenAnchor={setActiveAnchorId}
                onOpenRelatedQuestions={() => void drillCard()}
                openingQuestions={createSession.isPending}
              />
            </ReadingPanels>
          ) : (
            <KnowledgeCardView
              card={card}
              level={1}
              size="page"
              onOpenAnchor={setActiveAnchorId}
              onOpenRelatedQuestions={() => void drillCard()}
              openingQuestions={createSession.isPending}
            />
          )}
        </div>

        {relatedIds.length > 0 && (
          <section>
            <h2 className="mb-2 text-base font-semibold text-ink">{t('reading.relatedNodes')}</h2>
            <RelatedCards ids={relatedIds} />
          </section>
        )}

        <AnchorDrawer anchorId={activeAnchorId} onClose={() => setActiveAnchorId(null)} />
      </div>
    </div>
  )
}

function RelatedCards({ ids }: { ids: string[] }) {
  const { openTab } = useWorkspace()
  const queries = useKnowledgeCardsByIds(ids)
  return (
    <ul className="rf-list">
      {ids.map((id, index) => {
        const related = queries[index]?.data
        if (!related) return null
        return (
          <li key={id}>
            <button
              type="button"
              onClick={() =>
                openTab({
                  id: `card:${id}`,
                  kind: 'card',
                  path: `/cards/${encodeURIComponent(id)}`,
                  title: related.title,
                })
              }
              className="rf-row"
            >
              <span className="min-w-0 space-y-1.5">
                <span className="block font-medium text-ink">{related.title}</span>
                <CardTagRow subject={related.subject} topics={related.topics} />
              </span>
            </button>
          </li>
        )
      })}
    </ul>
  )
}
