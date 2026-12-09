import { useTranslation } from 'react-i18next'
import type { ExamSet, SourceKind } from '../api/types.ts'
import { useUnsavedGuard } from '../workspace/unsavedGuard.ts'
import { AutoGrowTextarea, EditTextField } from './InlineControls.tsx'
import { InlineRevisionBar } from './InlineRevision.tsx'
import { useInlineRevision, type InlineSaveAdapter } from './inlineRevisionState.ts'
import {
  EXAM_SOURCE_KINDS,
  formatNumberField,
  parseNumberField,
  setExamSetField,
} from './questionEntityModel.ts'

const FIELD_CLASS =
  'mt-1 min-h-11 w-full rounded-block border border-border bg-canvas px-2.5 text-sm text-ink'

/** Edits the exam fields a reader can check against the paper in front of them. */
export function InlineExamSetEditor({
  examSet,
  onDone,
  saveAdapter,
}: {
  examSet: ExamSet
  onDone: () => void
  /** Writes into a proposal draft instead of the exam itself. */
  saveAdapter?: InlineSaveAdapter<ExamSet>
}) {
  const { t } = useTranslation()
  const revision = useInlineRevision(examSet, 'exam_set', saveAdapter)
  useUnsavedGuard(true, revision.dirty)
  const draft = revision.draft

  return (
    <div className="space-y-5">
      <div className="text-xs font-medium text-accent">{t('editor.inline.badge')}</div>

      <header>
        <AutoGrowTextarea
          label={t('triage.fieldTitle')}
          value={draft.title}
          onChange={(value) => revision.setDraft(setExamSetField(draft, { title: value }))}
          className="text-2xl font-semibold tracking-tight"
        />
      </header>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <EditTextField
          label={t('triage.fieldSubject')}
          value={draft.subject}
          onChange={(value) => revision.setDraft(setExamSetField(draft, { subject: value }))}
        />
        <label className="block min-w-0 space-y-1 text-xs text-ink-muted">
          <span>{t('editor.examSourceKind')}</span>
          <select
            aria-label={t('editor.examSourceKind')}
            value={draft.source_kind}
            onChange={(event) =>
              revision.setDraft(
                setExamSetField(draft, { source_kind: event.target.value as SourceKind }),
              )
            }
            className={FIELD_CLASS}
          >
            {EXAM_SOURCE_KINDS.map((source) => (
              <option key={source} value={source}>
                {t(`questionPages.examSet.sourceKinds.${source}`)}
              </option>
            ))}
          </select>
        </label>
        <label className="block text-xs font-medium text-ink">
          {t('editor.examYear')}
          <input
            type="number"
            inputMode="numeric"
            value={formatNumberField(draft.exam_year)}
            onChange={(event) =>
              revision.setDraft(
                setExamSetField(draft, { exam_year: parseNumberField(event.target.value) }),
              )
            }
            className={FIELD_CLASS}
          />
        </label>
        <label className="block text-xs font-medium text-ink">
          {t('editor.expectedQuestions')}
          <input
            type="number"
            inputMode="numeric"
            value={formatNumberField(draft.expected_questions)}
            onChange={(event) =>
              revision.setDraft(
                setExamSetField(draft, {
                  expected_questions: parseNumberField(event.target.value),
                }),
              )
            }
            className={FIELD_CLASS}
          />
        </label>
      </div>

      <InlineRevisionBar
        dirty={revision.dirty}
        canPublish={revision.canPublish}
        publishNow={revision.publishNow}
        setPublishNow={revision.setPublishNow}
        saving={revision.saving}
        onSave={() => void revision.save()}
        onDone={onDone}
        error={revision.error}
        conflict={revision.conflict}
        onReload={revision.reload}
        saved={revision.saved}
        report={revision.report}
      />
    </div>
  )
}
