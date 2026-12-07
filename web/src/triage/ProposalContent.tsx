import { FileText } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useKnowledgeCardsByIds } from '../api/hooks/useKnowledgeCards'
import type { BatchOperation, KnowledgeCard, Proposal } from '../api/types'
import { KnowledgeCardView } from '../components/KnowledgeCardView'
import { EmptyState } from '../components/Notice'
import { Pill, PillRow } from '../components/Pill'
import { outlineCardIds } from '../library/publishBundle'
import { ExamSetInfo } from '../pages/readers/ExamSetReading'
import { NoteReading } from '../pages/readers/NoteReading'
import { QuestionReading } from '../pages/readers/QuestionReading'
import { SharedStemSection } from '../pages/readers/QuestionGroupReading'
import { getVisibleProposalOperations } from '../workspace/workbenchModel'
import { diffOperation } from './diff'
import { DiffView } from './DiffView'
import { baseOperationFor, operationKey } from './proposalHelpers'

function operationTitle(op: BatchOperation): string | null {
  switch (op.op) {
    case 'knowledge_card':
    case 'note':
    case 'exam_set':
    case 'resource':
      return op.data.title
    case 'question_group':
      return op.data.title
    default:
      return null
  }
}

/** One record rendered the way readers will see it once it is public. */
function OperationBody({
  op,
  resolveCard,
}: {
  op: BatchOperation
  resolveCard: (cardId: string) => KnowledgeCard | null
}) {
  const { t } = useTranslation()
  switch (op.op) {
    case 'knowledge_card':
      return <KnowledgeCardView card={op.data} level={3} size="page" />
    case 'note':
      return <NoteReading note={op.data} resolveCard={resolveCard} />
    case 'question_card':
      return (
        <QuestionReading
          question={op.data}
          group={null}
          examSetLabel={null}
          onOpenExamSet={null}
          onOpenAnchor={null}
        />
      )
    case 'question_group':
      return (
        <div className="space-y-4">
          <h3 className="text-2xl font-semibold tracking-tight text-ink">
            {op.data.title ?? t('questionPages.group.untitled')}
          </h3>
          <SharedStemSection blocks={op.data.shared_stem_blocks} />
        </div>
      )
    case 'exam_set':
      return (
        <div className="space-y-3">
          <PillRow>
            <Pill tone="accent">{op.data.subject}</Pill>
          </PillRow>
          <h3 className="text-2xl font-semibold tracking-tight text-ink">{op.data.title}</h3>
          <ExamSetInfo examSet={op.data} />
        </div>
      )
    case 'resource':
      return (
        <div className="flex flex-wrap items-center gap-2 text-sm text-ink-muted">
          <FileText className="h-4 w-4 text-accent" aria-hidden="true" />
          <span className="font-medium text-ink">{op.data.title}</span>
          <Pill>{op.data.kind}</Pill>
        </div>
      )
    default:
      return null
  }
}

/** A change shows its differences first; the finished result is one tap away. */
function ChangedOperation({
  before,
  after,
  resolveCard,
  cardTitle,
}: {
  before: BatchOperation
  after: BatchOperation
  resolveCard: (cardId: string) => KnowledgeCard | null
  cardTitle: (cardId: string) => string
}) {
  const { t } = useTranslation()
  const [view, setView] = useState<'diff' | 'result'>('diff')
  const fields = useMemo(() => diffOperation(before, after, cardTitle), [before, after, cardTitle])
  return (
    <div className="space-y-4">
      <div className="rf-segments" role="group" aria-label={t('review.viewLabel')}>
        <button type="button" aria-pressed={view === 'diff'} onClick={() => setView('diff')}>
          {t('review.viewDiff')}
        </button>
        <button type="button" aria-pressed={view === 'result'} onClick={() => setView('result')}>
          {t('review.viewResult')}
        </button>
      </div>
      {view === 'diff' ? (
        <DiffView fields={fields} />
      ) : (
        <OperationBody op={after} resolveCard={resolveCard} />
      )}
    </div>
  )
}

/**
 * Everything a request would make public, rendered in full on the review
 * page. Cards a note embeds appear inside the note rather than twice.
 * `onReachedEnd` fires once the reader has scrolled to the last record.
 */
export function ProposalContent({
  proposal,
  onReachedEnd,
}: {
  proposal: Proposal
  onReachedEnd: () => void
}) {
  const { t } = useTranslation()
  const operations = useMemo(() => getVisibleProposalOperations(proposal), [proposal])

  const stagedCards = useMemo(() => {
    const map = new Map<string, KnowledgeCard>()
    for (const { op } of operations) {
      if (op.op === 'knowledge_card' && op.data.id) map.set(op.data.id, op.data)
    }
    return map
  }, [operations])

  const embedded = useMemo(() => {
    const ids = new Set<string>()
    for (const { op } of operations) {
      if (op.op === 'note') for (const id of outlineCardIds(op.data.outline ?? [])) ids.add(id)
    }
    return ids
  }, [operations])

  // Cards a note links that are already public load from the library.
  const outsideIds = useMemo(
    () => Array.from(embedded).filter((id) => !stagedCards.has(id)),
    [embedded, stagedCards],
  )
  const outsideQueries = useKnowledgeCardsByIds(outsideIds)
  const outsideTitles = new Map(
    outsideQueries.flatMap((query) => (query.data ? [[query.data.id, query.data.title] as const] : [])),
  )

  const resolveCard = (cardId: string) => stagedCards.get(cardId) ?? null
  const cardTitle = (cardId: string) =>
    stagedCards.get(cardId)?.title ?? outsideTitles.get(cardId) ?? cardId

  // A card staged only to travel with a note is read inside that note.
  const travelling = operations.filter(
    ({ op }) => op.op === 'knowledge_card' && embedded.has(op.data.id) && !baseOperationFor(proposal, op),
  )
  const shown = operations.filter((entry) => !travelling.includes(entry))

  const endRef = useRef<HTMLDivElement>(null)
  const reachedRef = useRef(onReachedEnd)
  useEffect(() => {
    reachedRef.current = onReachedEnd
  }, [onReachedEnd])
  useEffect(() => {
    const node = endRef.current
    if (!node) return
    if (typeof IntersectionObserver === 'undefined') {
      reachedRef.current()
      return
    }
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        reachedRef.current()
        observer.disconnect()
      }
    })
    observer.observe(node)
    return () => observer.disconnect()
  }, [proposal.id])

  if (operations.length === 0) {
    return <EmptyState>{t('review.emptyRequest')}</EmptyState>
  }

  return (
    <div className="space-y-10">
      {shown.map(({ op, index }) => {
        const base = baseOperationFor(proposal, op)
        const title = operationTitle(op)
        return (
          <article
            key={operationKey(op) ?? `op-${index}`}
            aria-label={title ?? t(`triage.ops.${op.op}`)}
            className="space-y-4"
          >
            <PillRow>
              <Pill tone="accent">{t(`triage.ops.${op.op}`)}</Pill>
              <Pill tone={base ? 'warn' : 'ok'}>
                {base ? t('review.recordChanged') : t('review.recordNew')}
              </Pill>
            </PillRow>
            {base ? (
              <ChangedOperation
                before={base}
                after={op}
                resolveCard={resolveCard}
                cardTitle={cardTitle}
              />
            ) : (
              <OperationBody op={op} resolveCard={resolveCard} />
            )}
          </article>
        )
      })}
      {travelling.length > 0 && (
        <section className="space-y-2" aria-labelledby={`travel-${proposal.id}`}>
          <h3 id={`travel-${proposal.id}`} className="text-sm font-semibold text-ink">
            {t('review.travellingHeading', { count: travelling.length })}
          </h3>
          <p className="text-sm text-ink-muted">{t('review.travellingHint')}</p>
          <ul className="flex flex-wrap gap-2">
            {travelling.map(({ op }) => (
              <li key={operationKey(op) ?? op.op}>
                <Pill tone="ok">{operationTitle(op) ?? t(`triage.ops.${op.op}`)}</Pill>
              </li>
            ))}
          </ul>
        </section>
      )}
      <div ref={endRef} className="flex items-center gap-3 text-xs text-ink-muted">
        <span className="h-px flex-1 bg-border" aria-hidden="true" />
        <span>{t('review.endOfContent')}</span>
        <span className="h-px flex-1 bg-border" aria-hidden="true" />
      </div>
    </div>
  )
}
