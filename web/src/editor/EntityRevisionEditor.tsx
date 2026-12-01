import { AlertTriangle, Check, Loader2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ApiError, extractValidationReport } from '../api/client'
import { useReviseEntity } from '../api/hooks/useEntities'
import type {
  ExamSet,
  KnowledgeCard,
  Note,
  OutlineNode,
  QuestionCard,
  QuestionGroup,
  ReviseableEntity,
  ReviseEntityKind,
  SourceKind,
  ValidationReport,
} from '../api/types'
import { BlockWysiwygEditor } from './BlockWysiwygEditor.tsx'
import { KnowledgeFieldsEditor } from './KnowledgeFieldsEditor.tsx'
import { QuestionFieldsEditor } from './QuestionFieldsEditor.tsx'
import { updateContentBlockText } from './markdownEditorState.ts'
import { buildRevisePatch, needsExpectedUpdatedAt } from '../workspace/workbenchModel.ts'

const SOURCE_KINDS: SourceKind[] = ['past_exam', 'question_bank', 'original', 'custom']

function patchFields<T extends object>(value: T, fields: Partial<T>): T {
  return { ...value, ...fields }
}

function flattenSections(
  nodes: OutlineNode[],
  prefix: number[] = [],
): Array<{ path: number[]; node: Extract<OutlineNode, { type: 'section' }> }> {
  const result: Array<{ path: number[]; node: Extract<OutlineNode, { type: 'section' }> }> = []
  nodes.forEach((node, index) => {
    if (node.type !== 'section') return
    const path = [...prefix, index]
    result.push({ path, node })
    result.push(...flattenSections(node.children, path))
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

export function EntityRevisionEditor({
  kind,
  entity,
  onSaved,
}: {
  kind: ReviseEntityKind
  entity: ReviseableEntity
  onSaved: (message: string) => void
}) {
  const { t } = useTranslation()
  const revise = useReviseEntity()
  const [draft, setDraft] = useState<ReviseableEntity>(() => structuredClone(entity))
  const [publishNow, setPublishNow] = useState(false)
  const [errorMessage, setErrorMessage] = useState<string | null>(null)
  const [report, setReport] = useState<ValidationReport | null>(null)

  const inputClass = 'mt-1 min-h-11 w-full rounded-lg border border-border bg-canvas px-3 text-sm text-ink'

  async function handleSave() {
    setErrorMessage(null)
    setReport(null)
    try {
      const response = await revise.mutateAsync({
        kind,
        id: entity.id,
        body: {
          expected_updated_at: needsExpectedUpdatedAt(kind)
            ? (entity as { updated_at?: string }).updated_at ?? null
            : null,
          publish_now: publishNow,
          data: buildRevisePatch(draft),
        },
      })
      onSaved(
        response.published ? t('editor.savedPublished') : t('editor.savedStaged'),
      )
    } catch (error) {
      const validation = extractValidationReport(error)
      if (validation) {
        setReport(validation)
        return
      }
      if (error instanceof ApiError && error.status === 409) {
        setErrorMessage(t('editor.conflictError'))
        return
      }
      setErrorMessage(error instanceof Error ? error.message : t('common.errorGeneric'))
    }
  }

  function renderFields() {
    if (kind === 'knowledge_card') {
      const card = draft as KnowledgeCard
      return (
        <KnowledgeFieldsEditor
          card={card}
          onChange={(next) => setDraft(next)}
        />
      )
    }

    if (kind === 'question_card') {
      const question = draft as QuestionCard
      return <QuestionFieldsEditor question={question} onChange={(next) => setDraft(next)} />
    }

    if (kind === 'note') {
      const note = draft as Note
      return (
        <div className="space-y-4">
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
          {flattenSections(note.outline).map(({ path, node }) => (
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
        </div>
      )
    }

    if (kind === 'exam_set') {
      const examSet = draft as ExamSet
      return (
        <div className="space-y-4">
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
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <label className="block text-xs font-medium text-ink">
              {t('editor.examSourceKind')}
              <select
                value={examSet.source_kind}
                onChange={(e) =>
                  setDraft(patchFields(examSet, { source_kind: e.target.value as SourceKind }))
                }
                className={inputClass}
              >
                {SOURCE_KINDS.map((source) => (
                  <option key={source} value={source}>
                    {source}
                  </option>
                ))}
              </select>
            </label>
            <label className="block text-xs font-medium text-ink">
              {t('editor.examYear')}
              <input
                type="number"
                value={examSet.exam_year ?? ''}
                onChange={(e) =>
                  setDraft(
                    patchFields(examSet, {
                      exam_year: e.target.value ? Number(e.target.value) : null,
                    }),
                  )
                }
                className={inputClass}
              />
            </label>
            <label className="block text-xs font-medium text-ink">
              {t('editor.expectedQuestions')}
              <input
                type="number"
                value={examSet.expected_questions ?? ''}
                onChange={(e) =>
                  setDraft(
                    patchFields(examSet, {
                      expected_questions: e.target.value ? Number(e.target.value) : null,
                    }),
                  )
                }
                className={inputClass}
              />
            </label>
          </div>
        </div>
      )
    }

    const group = draft as QuestionGroup
    return (
      <div className="space-y-4">
        <label className="block text-xs font-medium text-ink">
          {t('triage.fieldTitle')}
          <input
            type="text"
            value={group.title ?? ''}
            onChange={(e) =>
              setDraft(patchFields(group, { title: e.target.value || null }))
            }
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
      </div>
    )
  }

  return (
    <div className="space-y-4">
      <div className="text-xs font-medium text-ink-muted">
        {t(`triage.ops.${kind}`)} · <span className="font-mono">{entity.id}</span>
      </div>

      {errorMessage && (
        <div role="alert" className="flex items-start gap-2 rounded-lg border border-warn/40 bg-warn-soft px-3 py-2.5 text-xs text-warn">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          <span>{errorMessage}</span>
        </div>
      )}
      {report && report.errors.length > 0 && (
        <div role="alert" className="rounded-lg border border-bad/40 bg-bad-soft p-3 text-xs text-bad">
          {t('editor.validationErrors', { count: report.errors.length })}
        </div>
      )}

      {renderFields()}

      <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border pt-3">
        <label className="inline-flex min-h-11 cursor-pointer items-center gap-2 text-sm text-ink select-none">
          <input
            type="checkbox"
            checked={publishNow}
            onChange={(e) => setPublishNow(e.target.checked)}
            className="h-4 w-4 accent-accent"
          />
          {t('editor.publishNow')}
        </label>
        <button
          type="button"
          disabled={revise.isPending}
          onClick={() => void handleSave()}
          className="inline-flex min-h-11 items-center gap-2 rounded-lg bg-accent px-4 text-sm font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
        >
          {revise.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : <Check className="h-4 w-4" />}
          <span>{revise.isPending ? t('common.saving') : t('editor.saveRevision')}</span>
        </button>
      </div>
    </div>
  )
}
