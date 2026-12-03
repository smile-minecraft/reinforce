import { ArrowLeft, FileText, Pencil } from 'lucide-react'
import { useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useParams } from 'react-router'
import { ApiError } from '../api/client'
import { useKnowledgeCardsByIds } from '../api/hooks/useKnowledgeCards'
import { useProposal, useUpdateProposalOperation } from '../api/hooks/useProposals'
import type {
  BatchOperation,
  ContentBlock,
  KnowledgeCard,
  Note,
  ReviseableEntity,
  ValidationReport,
} from '../api/types'
import { BlockRenderer } from '../blocks/BlockRenderer'
import { KnowledgeCardView } from '../components/KnowledgeCardView'
import { ErrorNotice, Notice } from '../components/Notice'
import { InlineCardEditor } from '../editor/InlineCardEditor.tsx'
import { InlineExamSetEditor } from '../editor/InlineExamSetEditor.tsx'
import { InlineNoteEditor } from '../editor/InlineNoteEditor.tsx'
import { InlineQuestionEditor } from '../editor/InlineQuestionEditor.tsx'
import { InlineQuestionGroupEditor } from '../editor/InlineQuestionGroupEditor.tsx'
import { buildOperationWrite } from '../editor/inlineDraftSave.ts'
import type { InlineSaveAdapter } from '../editor/inlineRevisionState.ts'
import type { ContentPinField } from '../editor/KnowledgeFieldsEditor.tsx'
import { PinCalibrationBlock } from '../triage/PinCalibrationBlock.tsx'
import {
  formatShortTimestamp,
  getProposalSummaryTitle,
  operationDataAt,
} from '../triage/proposalHelpers.ts'
import { ValidationBanner } from '../triage/ValidationBanner.tsx'
import {
  getVisibleProposalOperations,
  mergeLatestPinCoords,
} from '../workspace/workbenchModel.ts'
import { canLeaveCurrentPage } from '../workspace/unsavedGuard.ts'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { ExamSetInfo } from './readers/ExamSetReading'
import { NoteReading } from './readers/NoteReading'
import { QuestionReading } from './readers/QuestionReading'
import { SharedStemSection } from './readers/QuestionGroupReading'
import type { ReadingBlockRenderer } from './readers/ReadingBlocks'

export function DraftPage() {
  const { id } = useParams()
  return <DraftPageContent key={id ?? ''} id={id} />
}

function DraftPageContent({ id }: { id: string | undefined }) {
  const { t } = useTranslation()
  const { setTabTitle } = useWorkspace()
  const { data: proposal, isLoading, error, refetch } = useProposal(id)
  const updateOperation = useUpdateProposalOperation()
  const [editingIndex, setEditingIndex] = useState<number | null>(null)
  const [validationReport, setValidationReport] = useState<ValidationReport | null>(null)

  useEffect(() => {
    if (id && proposal) setTabTitle(`draft:${id}`, getProposalSummaryTitle(proposal))
  }, [id, proposal, setTabTitle])

  const operations = useMemo(
    () => (proposal ? getVisibleProposalOperations(proposal) : []),
    [proposal],
  )

  // A note may point at cards this proposal stages, so they count as available
  // without another round trip to the store.
  const stagedCards = useMemo(() => {
    const map = new Map<string, KnowledgeCard>()
    for (const { op } of operations) {
      if (op.op === 'knowledge_card' && op.data.id) map.set(op.data.id, op.data)
    }
    return map
  }, [operations])

  const referencedCardIds = useMemo(() => {
    const ids = new Set<string>()
    for (const { op } of operations) {
      if (op.op === 'note') {
        for (const node of op.data.outline) {
          if (node.type === 'card_ref') ids.add(node.card_id)
          else collectSectionCardIds(node.children, ids)
        }
      }
      if (op.op === 'question_card') {
        for (const option of op.data.options) {
          for (const cardId of option.linked_card_ids) ids.add(cardId)
        }
      }
    }
    for (const cardId of stagedCards.keys()) ids.delete(cardId)
    return Array.from(ids)
  }, [operations, stagedCards])

  const referencedQueries = useKnowledgeCardsByIds(referencedCardIds)
  const cardById = useMemo(() => {
    const map = new Map(stagedCards)
    for (const query of referencedQueries) {
      if (query.data) map.set(query.data.id, query.data)
    }
    return map
  }, [stagedCards, referencedQueries])

  if (error instanceof ApiError && error.status === 403) {
    return (
      <div className="mx-auto max-w-3xl px-4 py-10 sm:px-6">
        <div className="rounded-xl border border-warn/40 bg-warn-soft p-6 text-center">
          <h1 className="text-base font-semibold text-ink">{t('triage.ownerOnlyTitle')}</h1>
          <p className="mt-1 text-sm text-ink-muted">{t('triage.ownerOnlyDesc')}</p>
        </div>
      </div>
    )
  }

  if (isLoading) {
    return (
      <div className="flex flex-1 items-center justify-center text-sm text-ink-muted">
        {t('common.loading')}
      </div>
    )
  }

  if (error || !proposal) {
    return (
      <div className="p-6">
        <ErrorNotice error={error} onRetry={() => void refetch()} backTo="/triage" />
      </div>
    )
  }

  const canEdit = proposal.status === 'pending'
  const proposalId = proposal.id

  /** Writes one operation back into the proposal and returns the new baseline. */
  function operationAdapter<T extends ReviseableEntity>(
    index: number,
    original: T,
  ): InlineSaveAdapter<T> {
    return {
      reload: () => void refetch(),
      // A proposal draft is edited before it exists, so there is nothing to publish.
      publishable: false,
      save: async (draft) => {
        // Pin coordinates live in the same payload but are saved on their own,
        // so the newest ones win over whatever the draft still holds.
        const merged = mergeLatestPinCoords(draft, original) as T
        const write = buildOperationWrite(original, merged)
        if (!write) return original
        const updated = await updateOperation.mutateAsync({
          id: proposalId,
          index,
          body: write,
        })
        return (operationDataAt(updated, index) ?? write.data) as T
      },
    }
  }

  function renderDraftBlock(operationIndex: number): ReadingBlockRenderer {
    return (block: ContentBlock, blockIndex: number, field: ContentPinField) => {
      if (block.type !== 'interactive_pins') return <BlockRenderer block={block} />
      return (
        <PinCalibrationBlock
          proposalId={proposalId}
          target={{ operation_index: operationIndex, field, block_index: blockIndex }}
          resourceId={block.resource_id}
          overlayResourceId={block.overlay_resource_id}
          pins={block.pins}
          readOnly={!canEdit}
          onValidationError={setValidationReport}
        />
      )
    }
  }

  function renderEditor(op: BatchOperation, index: number) {
    const onDone = () => {
      if (canLeaveCurrentPage()) setEditingIndex(null)
    }
    switch (op.op) {
      case 'knowledge_card':
        return (
          <InlineCardEditor
            card={op.data}
            onDone={onDone}
            saveAdapter={operationAdapter(index, op.data)}
          />
        )
      case 'question_card':
        return (
          <InlineQuestionEditor
            question={op.data}
            onDone={onDone}
            saveAdapter={operationAdapter(index, op.data)}
          />
        )
      case 'question_group':
        return (
          <InlineQuestionGroupEditor
            group={op.data}
            onDone={onDone}
            saveAdapter={operationAdapter(index, op.data)}
          />
        )
      case 'exam_set':
        return (
          <InlineExamSetEditor
            examSet={op.data}
            onDone={onDone}
            saveAdapter={operationAdapter(index, op.data)}
          />
        )
      case 'note':
        return (
          <InlineNoteEditor
            note={op.data}
            availableCards={availableCards}
            renderCard={renderStagedCard}
            onDone={onDone}
            saveAdapter={operationAdapter(index, op.data)}
          />
        )
      default:
        return null
    }
  }

  const availableCards = Array.from(cardById.values()).map((card) => ({
    id: card.id,
    title: card.title,
  }))

  function renderStagedCard(cardId: string, key: string) {
    const card = cardById.get(cardId)
    if (!card) return null
    return <KnowledgeCardView key={key} card={card} level={4} size="small" />
  }

  function renderBody(op: BatchOperation, index: number) {
    switch (op.op) {
      case 'knowledge_card':
        return (
          <KnowledgeCardView
            card={op.data}
            level={3}
            size="page"
            renderBlock={(block, blockIndex) =>
              renderDraftBlock(index)(block, blockIndex, 'blocks')
            }
          />
        )
      case 'question_card':
        return (
          <QuestionReading
            question={op.data}
            group={null}
            examSetLabel={null}
            onOpenExamSet={null}
            onOpenAnchor={null}
            renderBlock={renderDraftBlock(index)}
          />
        )
      case 'question_group':
        return (
          <div className="space-y-4">
            <h3 className="text-2xl font-semibold tracking-tight text-ink">
              {op.data.title ?? t('questionPages.group.untitled')}
            </h3>
            <SharedStemSection
              blocks={op.data.shared_stem_blocks}
              renderBlock={renderDraftBlock(index)}
            />
          </div>
        )
      case 'exam_set':
        return (
          <div className="space-y-3">
            <header className="space-y-1">
              <p className="text-xs font-medium text-ink-muted">{op.data.subject}</p>
              <h3 className="text-2xl font-semibold tracking-tight text-ink">{op.data.title}</h3>
            </header>
            <ExamSetInfo examSet={op.data} />
          </div>
        )
      case 'note':
        return <NoteReading note={op.data} resolveCard={(cardId) => cardById.get(cardId) ?? null} />
      case 'resource':
        return (
          <div className="flex flex-wrap items-center gap-2 text-xs text-ink-muted">
            <FileText className="h-4 w-4 text-accent" />
            <span className="font-medium text-ink">{op.data.title}</span>
            <span className="rounded bg-subtle px-2 py-0.5">{op.data.kind}</span>
            <span className="rounded bg-subtle px-2 py-0.5">{op.data.export_policy}</span>
          </div>
        )
      default:
        return null
    }
  }

  return (
    <div className="rf-pane-scroll flex-1 overflow-y-auto">
      <div className="mx-auto max-w-3xl space-y-6 px-5 py-6 sm:px-8">
        <header className="space-y-3">
          <div className="flex flex-wrap items-center gap-2">
            <span className="rounded-full border border-warn/50 bg-warn-soft px-2.5 py-0.5 text-xs font-semibold text-warn">
              {t('drafts.badge')}
            </span>
            <span className="text-xs font-medium text-ink-muted">
              {t(`triage.status.${proposal.status}`)}
            </span>
            <span className="text-xs text-ink-muted">
              {t('triage.submittedBy', { actor: proposal.submitted_by })}
            </span>
            <span className="text-xs text-ink-muted">
              {formatShortTimestamp(proposal.updated_at)}
            </span>
          </div>
          <h1 className="text-2xl font-semibold tracking-tight text-ink">
            {getProposalSummaryTitle(proposal)}
          </h1>
          <p className="text-sm text-ink-muted">{t('drafts.reviewHint')}</p>
          <div className="flex flex-wrap gap-2">
            <Link
              to={`/triage/${encodeURIComponent(proposal.id)}`}
              className="rf-btn rf-btn-quiet rf-btn-sm"
            >
              <ArrowLeft className="h-4 w-4" />
              {t('drafts.backToReview')}
            </Link>
          </div>
        </header>

        {!canEdit && (
          <Notice tone={proposal.status === 'rejected' ? 'bad' : 'info'}>
            {t('triage.alreadyReviewed', { status: t(`triage.status.${proposal.status}`) })}
          </Notice>
        )}

        <ValidationBanner report={validationReport} />

        {operations.length === 0 ? (
          <Notice tone="info">{t('drafts.empty')}</Notice>
        ) : (
          operations.map(({ op, index }, position) => {
            const editableKind =
              op.op === 'knowledge_card' ||
              op.op === 'question_card' ||
              op.op === 'question_group' ||
              op.op === 'exam_set' ||
              op.op === 'note'
            const editing = editingIndex === index
            return (
              <article
                key={`${op.op}:${index}`}
                id={`draft-op-${index}`}
                className="scroll-mt-4 space-y-4 rounded-2xl border border-dashed border-warn/50 bg-surface p-4 sm:p-6"
              >
                <header className="flex flex-wrap items-center justify-between gap-2 border-b border-border pb-2">
                  <h2 className="text-sm font-semibold text-ink">
                    {position + 1}. {t(`triage.ops.${op.op}`)}
                  </h2>
                  <div className="flex items-center gap-2">
                    <span className="rounded-full border border-warn/50 bg-warn-soft px-2 py-0.5 text-xs font-medium text-warn">
                      {t('drafts.badge')}
                    </span>
                    {canEdit && editableKind && (
                      <button
                        type="button"
                        aria-expanded={editing}
                        onClick={() =>
                          setEditingIndex((current) => (current === index ? null : index))
                        }
                        className="rf-btn rf-btn-quiet rf-btn-sm"
                      >
                        <Pencil className="h-4 w-4" />
                        {editing ? t('editor.inline.done') : t('editor.inline.editButton')}
                      </button>
                    )}
                  </div>
                </header>
                {editing ? renderEditor(op, index) : renderBody(op, index)}
              </article>
            )
          })
        )}
      </div>
    </div>
  )
}

function collectSectionCardIds(nodes: Note['outline'], ids: Set<string>): void {
  for (const node of nodes) {
    if (node.type === 'card_ref') ids.add(node.card_id)
    else collectSectionCardIds(node.children, ids)
  }
}
