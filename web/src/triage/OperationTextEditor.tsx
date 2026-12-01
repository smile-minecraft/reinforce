import { AlertTriangle, Check, Loader2 } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { ApiError, extractValidationReport } from '../api/client'
import { useUpdateProposalOperation } from '../api/hooks/useProposals'
import type {
  BatchOperation,
  ContentBlock,
  ExamSet,
  KnowledgeCard,
  Note,
  OutlineNode,
  QuestionCard,
  QuestionGroup,
  ValidationErrorItem,
  ValidationReport,
} from '../api/types'
import { BlockWysiwygEditor } from '../editor/BlockWysiwygEditor.tsx'
import { KnowledgeFieldsEditor, type ContentPinField } from '../editor/KnowledgeFieldsEditor.tsx'
import { QuestionFieldsEditor } from '../editor/QuestionFieldsEditor.tsx'
import { updateContentBlockText } from '../editor/markdownEditorState.ts'
import { mergeLatestPinCoords } from '../workspace/workbenchModel.ts'
import { PinCalibrationBlock } from './PinCalibrationBlock.tsx'
import { getFieldValidationErrors } from './proposalHelpers.ts'
import { FieldErrorList } from './ValidationBanner.tsx'

function patchFields<T extends object>(value: T, fields: Partial<T>): T {
  return { ...value, ...fields }
}

function flattenSectionPaths(
  nodes: OutlineNode[],
  prefix: number[] = [],
): Array<{ path: number[]; node: Extract<OutlineNode, { type: 'section' }> }> {
  const result: Array<{ path: number[]; node: Extract<OutlineNode, { type: 'section' }> }> = []
  nodes.forEach((node, index) => {
    if (node.type !== 'section') return
    const path = [...prefix, index]
    result.push({ path, node })
    result.push(...flattenSectionPaths(node.children, path))
  })
  return result
}

function updateSection(
  nodes: OutlineNode[],
  path: number[],
  updater: (node: Extract<OutlineNode, { type: 'section' }>) => Extract<OutlineNode, { type: 'section' }>,
): OutlineNode[] {
  const [head, ...rest] = path
  return nodes.map((node, index) => {
    if (index !== head || node.type !== 'section') return node
    if (rest.length === 0) return updater(node)
    return { ...node, children: updateSection(node.children, rest, updater) }
  })
}

export function OperationTextEditor({
  proposalId,
  op,
  opIndex,
  opErrors,
  onSaved,
  onCancel,
  onValidationError,
  renderPins,
}: {
  proposalId: string
  op: BatchOperation
  opIndex: number
  opErrors: ValidationErrorItem[]
  onSaved: () => void
  onCancel: () => void
  onValidationError: (report: ValidationReport) => void
  renderPins?: (
    block: Extract<ContentBlock, { type: 'interactive_pins' }>,
    target: { field: ContentPinField; blockIndex: number },
  ) => ReactNode
}) {
  const { t } = useTranslation()
  const updateOp = useUpdateProposalOperation()
  const [draft, setDraft] = useState<BatchOperation['data']>(() => structuredClone(op.data))
  const [errorMessage, setErrorMessage] = useState<string | null>(null)
  const liveDraft = mergeLatestPinCoords(draft, op.data)
  const inputClass = 'mt-1 min-h-11 w-full rounded-lg border border-border bg-canvas px-3 text-sm text-ink'

  async function handleSave() {
    setErrorMessage(null)
    try {
      await updateOp.mutateAsync({
        id: proposalId,
        index: opIndex,
        body: { data: mergeLatestPinCoords(draft, op.data) },
      })
      onSaved()
    } catch (error) {
      const report = extractValidationReport(error)
      if (report) {
        onValidationError(report)
        return
      }
      if (error instanceof ApiError && error.status === 404) {
        setErrorMessage(t('triage.serverUpdateRequired'))
        return
      }
      setErrorMessage(error instanceof Error ? error.message : t('common.errorGeneric'))
    }
  }

  function pinRenderer() {
    return (
      block: Extract<ContentBlock, { type: 'interactive_pins' }>,
      target: { field: ContentPinField; blockIndex: number },
    ) =>
      renderPins ? (
        renderPins(block, target)
      ) : (
        <PinCalibrationBlock
          proposalId={proposalId}
          target={{
            operation_index: opIndex,
            field: target.field,
            block_index: target.blockIndex,
          }}
          resourceId={block.resource_id}
          overlayResourceId={block.overlay_resource_id}
          pins={block.pins}
          onValidationError={onValidationError}
        />
      )
  }

  function renderFields() {
    if (op.op === 'knowledge_card') {
      const card = liveDraft as KnowledgeCard
      return (
        <div className="space-y-3">
          <KnowledgeFieldsEditor card={card} onChange={(next) => setDraft(next)} renderPins={pinRenderer()} />
          <FieldErrorList errors={getFieldValidationErrors(opErrors, ['title', 'blocks'])} />
        </div>
      )
    }

    if (op.op === 'question_card') {
      const question = liveDraft as QuestionCard
      return (
        <div className="space-y-3">
          <QuestionFieldsEditor question={question} onChange={(next) => setDraft(next)} renderPins={pinRenderer()} />
          <FieldErrorList
            errors={getFieldValidationErrors(opErrors, [
              'stem_blocks',
              'explanation_blocks',
              'options',
              'answer',
              'answer_basis',
              'answer_source_kind',
            ])}
          />
        </div>
      )
    }

    if (op.op === 'note') {
      const note = liveDraft as Note
      return (
        <div className="space-y-3">
          <label className="block text-xs font-medium text-ink">
            {t('triage.fieldTitle')}
            <input
              type="text"
              value={note.title}
              onChange={(e) => setDraft(patchFields(note, { title: e.target.value }))}
              className={inputClass}
            />
          </label>
          <label className="block text-xs font-medium text-ink">
            {t('triage.fieldSubject')}
            <input
              type="text"
              value={note.subject}
              onChange={(e) => setDraft(patchFields(note, { subject: e.target.value }))}
              className={inputClass}
            />
          </label>
          {flattenSectionPaths(note.outline).map(({ path, node }) => (
            <div key={path.join('.')} className="space-y-2 rounded-lg border border-border bg-subtle/40 p-3">
              <label className="block text-xs font-medium text-ink">
                {t('triage.fieldSectionHeading')}
                <input
                  type="text"
                  value={node.heading}
                  onChange={(e) =>
                    setDraft(
                      patchFields(note, {
                        outline: updateSection(note.outline, path, (section) => ({
                          ...section,
                          heading: e.target.value,
                        })),
                      }),
                    )
                  }
                  className={inputClass}
                />
              </label>
              <BlockWysiwygEditor
                value={node.intro_markdown ?? ''}
                label={t('triage.fieldSectionIntro')}
                onChange={(text) =>
                  setDraft(
                    patchFields(note, {
                      outline: updateSection(note.outline, path, (section) => ({
                        ...section,
                        intro_markdown: text || null,
                      })),
                    }),
                  )
                }
              />
            </div>
          ))}
          <FieldErrorList errors={getFieldValidationErrors(opErrors, ['title', 'outline'])} />
        </div>
      )
    }

    if (op.op === 'exam_set') {
      const examSet = liveDraft as ExamSet
      return (
        <div className="space-y-3">
          <label className="block text-xs font-medium text-ink">
            {t('triage.fieldTitle')}
            <input
              type="text"
              value={examSet.title}
              onChange={(e) => setDraft(patchFields(examSet, { title: e.target.value }))}
              className={inputClass}
            />
          </label>
          <label className="block text-xs font-medium text-ink">
            {t('triage.fieldSubject')}
            <input
              type="text"
              value={examSet.subject}
              onChange={(e) => setDraft(patchFields(examSet, { subject: e.target.value }))}
              className={inputClass}
            />
          </label>
          <FieldErrorList errors={getFieldValidationErrors(opErrors, ['title'])} />
        </div>
      )
    }

    const group = liveDraft as QuestionGroup
    return (
      <div className="space-y-3">
        <label className="block text-xs font-medium text-ink">
          {t('triage.fieldTitle')}
          <input
            type="text"
            value={group.title ?? ''}
            onChange={(e) => setDraft(patchFields(group, { title: e.target.value || null }))}
            className={inputClass}
          />
        </label>
        {group.shared_stem_blocks.map((block, index) =>
          block.type === 'markdown' ? (
            <BlockWysiwygEditor
              key={`shared-${index}`}
              value={block.text}
              label={t('triage.fieldStemMarkdown', { index: index + 1 })}
              onChange={(text) =>
                setDraft(
                  updateContentBlockText(
                    group as unknown as Record<string, unknown>,
                    'shared_stem_blocks',
                    index,
                    text,
                  ) as unknown as QuestionGroup,
                )
              }
            />
          ) : (
            <div key={`shared-other-${index}`} className="rounded-lg border border-border bg-subtle/40 p-3 text-xs text-ink-muted">
              {block.type}
            </div>
          ),
        )}
        <FieldErrorList errors={getFieldValidationErrors(opErrors, ['shared_stem_blocks'])} />
      </div>
    )
  }

  return (
    <div data-no-swipe="true" className="space-y-4">
      {errorMessage && (
        <div role="alert" className="flex items-start gap-2 rounded-lg border border-warn/40 bg-warn-soft px-3 py-2.5 text-xs text-warn">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          <span>{errorMessage}</span>
        </div>
      )}

      {renderFields()}

      <div className="flex flex-wrap justify-end gap-2 border-t border-border pt-3">
        <button
          type="button"
          disabled={updateOp.isPending}
          onClick={onCancel}
          className="min-h-11 rounded-lg border border-border bg-canvas px-4 text-sm font-medium text-ink hover:bg-subtle"
        >
          {t('triage.discardChanges')}
        </button>
        <button
          type="button"
          disabled={updateOp.isPending}
          onClick={() => void handleSave()}
          className="inline-flex min-h-11 items-center gap-2 rounded-lg bg-accent px-4 text-sm font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
        >
          {updateOp.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : <Check className="h-4 w-4" />}
          <span>{updateOp.isPending ? t('triage.saving') : t('triage.saveChanges')}</span>
        </button>
      </div>
    </div>
  )
}
