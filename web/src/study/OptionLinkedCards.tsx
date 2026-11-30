import { ChevronDown, ChevronUp } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useKnowledgeCardsByIds } from '../api/hooks/useKnowledgeCards'
import { KnowledgeCardView } from '../components/KnowledgeCardView'

function LoadedCardsList({
  cardIds,
  onOpenAnchor,
}: {
  cardIds: string[]
  onOpenAnchor?: (anchorId: string) => void
}) {
  const { t } = useTranslation()
  const queries = useKnowledgeCardsByIds(cardIds)

  return (
    <div className="mt-3 space-y-6 border-t border-border pt-4">
      {queries.map((q, idx) => {
        if (q.isLoading) {
          return (
            <div key={cardIds[idx]} className="py-2 text-sm text-ink-muted">
              {t('common.loading')}
            </div>
          )
        }
        if (!q.data) return null
        return (
          <KnowledgeCardView
            key={q.data.id}
            card={q.data}
            level={4}
            size="small"
            showCardLink
            onOpenAnchor={onOpenAnchor}
          />
        )
      })}
    </div>
  )
}

export function OptionLinkedCards({
  cardIds,
  onOpenAnchor,
}: {
  cardIds: string[]
  onOpenAnchor?: (anchorId: string) => void
}) {
  const { t } = useTranslation()
  const [expanded, setExpanded] = useState(false)

  if (cardIds.length === 0) return null

  return (
    <div className="mt-2">
      <button
        type="button"
        onClick={(e) => {
          e.stopPropagation()
          setExpanded((v) => !v)
        }}
        aria-expanded={expanded}
        className="rf-btn rf-btn-ghost -ml-3"
      >
        <span>
          {expanded
            ? t('study.runner.grading.hideLinkedCards')
            : t('study.runner.grading.linkedCards', { count: cardIds.length })}
        </span>
        {expanded ? <ChevronUp className="h-4 w-4" /> : <ChevronDown className="h-4 w-4" />}
      </button>

      {expanded && <LoadedCardsList cardIds={cardIds} onOpenAnchor={onOpenAnchor} />}
    </div>
  )
}
