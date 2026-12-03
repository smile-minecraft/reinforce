import { useTranslation } from 'react-i18next'
import type { KnowledgeCard } from '../api/types.ts'
import { KnowledgeCardView } from '../components/KnowledgeCardView.tsx'
import { useUnsavedGuard } from '../workspace/unsavedGuard.ts'
import { AutoGrowTextarea } from './InlineControls.tsx'
import { InlineContentEditor } from './InlineContentEditor.tsx'
import { InlineRevisionBar } from './InlineRevision.tsx'
import { useInlineRevision, type InlineSaveAdapter } from './inlineRevisionState.ts'

export function InlineCardEditor({
  card,
  onDone,
  saveAdapter,
}: {
  card: KnowledgeCard
  onDone: () => void
  /** Writes into a proposal draft instead of the card itself. */
  saveAdapter?: InlineSaveAdapter<KnowledgeCard>
}) {
  const { t } = useTranslation()
  const revision = useInlineRevision(card, 'knowledge_card', saveAdapter)
  useUnsavedGuard(true, revision.dirty)
  const draft = revision.draft

  return (
    <div className="space-y-4">
      <div className="text-xs font-medium text-accent">{t('editor.inline.badge')}</div>
      <KnowledgeCardView
        card={draft}
        level={1}
        size="page"
        titleEditor={
          <AutoGrowTextarea
            label={t('editor.inline.title')}
            value={draft.title}
            onChange={(value) => revision.setDraft({ ...draft, title: value })}
            className="text-2xl font-semibold tracking-tight"
          />
        }
        blocksEditor={
          <InlineContentEditor
            blocks={draft.blocks}
            onChange={(blocks) => revision.setDraft({ ...draft, blocks })}
          />
        }
      />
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
