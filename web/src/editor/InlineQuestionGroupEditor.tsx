import { useTranslation } from 'react-i18next'
import type { QuestionGroup } from '../api/types.ts'
import { useUnsavedGuard } from '../workspace/unsavedGuard.ts'
import { AutoGrowTextarea } from './InlineControls.tsx'
import { InlineContentEditor } from './InlineContentEditor.tsx'
import { InlineRevisionBar } from './InlineRevision.tsx'
import { useInlineRevision } from './inlineRevisionState.ts'
import { setQuestionGroupTitle, setSharedStemBlocks } from './questionEntityModel.ts'

/** Edits a question group's title and the stem its questions share. */
export function InlineQuestionGroupEditor({
  group,
  onDone,
}: {
  group: QuestionGroup
  onDone: () => void
}) {
  const { t } = useTranslation()
  const revision = useInlineRevision(group, 'question_group')
  useUnsavedGuard(true, revision.dirty)
  const draft = revision.draft

  return (
    <div className="space-y-5">
      <div className="text-xs font-medium text-accent">{t('editor.inline.badge')}</div>

      <header>
        <AutoGrowTextarea
          label={t('questionPages.group.titleLabel')}
          value={draft.title ?? ''}
          placeholder={t('questionPages.group.untitled')}
          onChange={(value) => revision.setDraft(setQuestionGroupTitle(draft, value))}
          className="text-2xl font-semibold tracking-tight"
        />
      </header>

      <section className="space-y-2">
        <h2 className="text-sm font-semibold text-ink">
          {t('questionPages.group.sharedStemHeading')}
        </h2>
        <InlineContentEditor
          blocks={draft.shared_stem_blocks}
          label={t('questionPages.group.sharedStemBlockLabel')}
          onChange={(blocks) => revision.setDraft(setSharedStemBlocks(draft, blocks))}
        />
      </section>

      <InlineRevisionBar
        dirty={revision.dirty}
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
