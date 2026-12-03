import { Check, FileSearch } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Fragment, type ReactNode } from 'react'
import { useCardQuestions } from '../api/hooks/useKnowledgeCards'
import type { ContentBlock, KnowledgeCard } from '../api/types'
import { BlockRenderer } from '../blocks/BlockRenderer'
import { useWorkspace } from '../workspace/workspaceContextValue'

export function KnowledgeCardView({
  card,
  onOpenAnchor,
  onOpenRelatedQuestions,
  openingQuestions = false,
  checked = false,
  onToggleChecked,
  showCardLink = false,
  level = 3,
  size = 'normal',
  titleEditor,
  blocksEditor,
  renderBlock,
}: {
  card: KnowledgeCard
  onOpenAnchor?: (anchorId: string) => void
  onOpenRelatedQuestions?: (card: KnowledgeCard) => void
  openingQuestions?: boolean
  checked?: boolean
  onToggleChecked?: (cardId: string) => void
  showCardLink?: boolean
  /** Heading level that fits the page outline. */
  level?: 1 | 2 | 3 | 4
  size?: 'page' | 'normal' | 'small'
  /** Replaces the read-only title in inline editing mode. */
  titleEditor?: ReactNode
  /** Replaces the read-only block list in inline editing mode. */
  blocksEditor?: ReactNode
  /** Renders one block in read mode; proposal drafts keep pins adjustable. */
  renderBlock?: (block: ContentBlock, index: number) => ReactNode
}) {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const { data: related } = useCardQuestions(onOpenRelatedQuestions ? card.id : undefined)
  const relatedCount = related?.count ?? 0
  const hasNoRelated = related !== undefined && related.count === 0
  const Heading = `h${level}` as 'h1' | 'h2' | 'h3' | 'h4'
  const headingSize =
    size === 'page' ? 'text-2xl tracking-tight' : size === 'small' ? 'text-base' : 'text-lg'
  const hasSources = card.anchor_ids.length > 0 && Boolean(onOpenAnchor)

  return (
    <article id={`card-${card.id}`}>
      <header className="flex items-start gap-1">
        <div className="min-w-0 flex-1">
          {titleEditor ?? (
            <Heading
              className={`${headingSize} font-semibold ${checked ? 'text-ink-muted line-through' : 'text-ink'}`}
            >
              {card.title}
            </Heading>
          )}
          <p className="rf-meta mt-0.5">
            <span>
              {[...(size === 'page' ? [card.subject] : []), ...card.topics].join(
                t('common.listSeparator'),
              )}
            </span>
            <span className={card.verification === 'verified' ? '' : 'font-medium text-warn'}>
              {card.verification === 'verified' ? t('common.verified') : t('common.unchecked')}
            </span>
          </p>
        </div>
        {onToggleChecked && (
          <button
            type="button"
            role="checkbox"
            aria-checked={checked}
            onClick={() => onToggleChecked(card.id)}
            aria-label={t('workspace.sidebar.markDone', { title: card.title })}
            title={t('workspace.sidebar.markDoneShort')}
            className="group -mt-1 -mr-2 flex h-11 w-11 shrink-0 items-center justify-center rounded-lg"
          >
            <CheckMark checked={checked} />
          </button>
        )}
      </header>

      <div className="mt-4 space-y-4">
        {blocksEditor ??
          card.blocks.map((block, idx) => (
            <Fragment key={`${card.id}-block-${idx}`}>
              {renderBlock ? renderBlock(block, idx) : <BlockRenderer block={block} />}
            </Fragment>
          ))}
      </div>

      {(hasSources || onOpenRelatedQuestions || showCardLink) && (
        <footer className="mt-5 flex flex-wrap items-center gap-2">
          {onOpenRelatedQuestions && (
            <button
              type="button"
              onClick={() => onOpenRelatedQuestions(card)}
              disabled={openingQuestions || hasNoRelated}
              className="rf-btn rf-btn-soft rf-btn-sm"
            >
              {hasNoRelated
                ? t('workspace.sidebar.noRelatedQuestions')
                : relatedCount > 0
                  ? t('workspace.sidebar.relatedQuestionsCount', { count: relatedCount })
                  : t('workspace.sidebar.relatedQuestions')}
            </button>
          )}
          {hasSources &&
            card.anchor_ids.map((anchorId, idx) => (
              <button
                key={anchorId}
                type="button"
                onClick={() => onOpenAnchor?.(anchorId)}
                className="rf-btn rf-btn-ghost"
              >
                <FileSearch className="h-4 w-4" />
                {card.anchor_ids.length > 1
                  ? t('reading.sourceAnchorNo', { no: idx + 1 })
                  : t('reading.sourceAnchor')}
              </button>
            ))}
          {showCardLink && (
            <button
              type="button"
              onClick={() =>
                openTab({
                  id: `card:${card.id}`,
                  kind: 'card',
                  path: `/cards/${encodeURIComponent(card.id)}`,
                  title: card.title,
                })
              }
              className="rf-btn rf-btn-ghost"
            >
              {t('reading.openCard')}
            </button>
          )}
        </footer>
      )}
    </article>
  )
}

/** Round check used by the note and its outline. */
export function CheckMark({ checked }: { checked: boolean }) {
  return (
    <span
      className={`flex h-5 w-5 items-center justify-center rounded-full border transition-colors ${
        checked
          ? 'border-accent bg-accent text-on-accent'
          : 'border-control bg-surface text-transparent group-hover:border-accent'
      }`}
    >
      <Check className="h-3 w-3 stroke-[2.5]" />
    </span>
  )
}
