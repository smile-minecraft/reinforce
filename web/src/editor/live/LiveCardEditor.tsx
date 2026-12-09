import { AlertTriangle } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { ContentBlock, KnowledgeCard } from '../../api/types.ts'
import { useUnsavedGuard } from '../../workspace/unsavedGuard.ts'
import { AutoGrowTextarea } from '../InlineControls.tsx'
import { InlineRevisionBar } from '../InlineRevision.tsx'
import { useInlineRevision, type InlineSaveAdapter } from '../inlineRevisionState.ts'
import { blocksToMarkdown, markdownToBlocks, type DocIssue } from './documentModel.ts'
import { LiveMarkdownEditor } from './LiveMarkdownEditor.tsx'
import { DraftOffer } from './DraftNotices.tsx'
import { useLocalDraft } from './useLocalDraft.ts'

interface EditorDoc {
  /** Remounts CodeMirror when the text is replaced from outside. */
  key: number
  /** The blocks the editor text currently stands for. */
  source: ContentBlock[]
  initial: string
  current: string
}

function docFor(blocks: ContentBlock[], key: number, markdown = blocksToMarkdown(blocks)): EditorDoc {
  return { key, source: blocks, initial: markdown, current: markdown }
}

/**
 * A knowledge card in the live preview editor. The body is Markdown in the
 * editor and `blocks_json` everywhere else; each keystroke converts back so
 * the save path, dirty check and conflict handling stay the shared ones.
 */
export function LiveCardEditor({
  card,
  onDone,
  saveAdapter,
}: {
  card: KnowledgeCard
  onDone: () => void
  saveAdapter: InlineSaveAdapter<KnowledgeCard>
}) {
  const { t } = useTranslation()
  const revision = useInlineRevision(card, 'knowledge_card', saveAdapter)
  useUnsavedGuard(true, revision.dirty)
  const draft = revision.draft
  const [doc, setDoc] = useState<EditorDoc>(() => docFor(draft.blocks, 0))
  const [issues, setIssues] = useState<DocIssue[]>([])

  // The draft was replaced (reload, refetch while clean): show its text.
  if (draft.blocks !== doc.source) {
    setDoc(docFor(draft.blocks, doc.key + 1))
    setIssues([])
  }

  const local = useLocalDraft({
    kind: 'card',
    id: card.id,
    title: draft.title,
    markdown: doc.current,
    baseUpdatedAt: card.updated_at ?? null,
    dirty: revision.dirty,
  })

  function applyMarkdown(markdown: string, title = draft.title, remount = false) {
    const parsed = markdownToBlocks(markdown, card.blocks)
    setIssues(parsed.issues)
    setDoc((current) =>
      remount
        ? { key: current.key + 1, source: parsed.blocks, initial: markdown, current: markdown }
        : { ...current, source: parsed.blocks, current: markdown },
    )
    revision.setDraft({ ...draft, title, blocks: parsed.blocks })
  }

  return (
    <div className="space-y-4">
      {local.offer && (
        <DraftOffer
          draft={local.offer}
          currentUpdatedAt={card.updated_at ?? null}
          onRestore={() => {
            const restored = local.restore()
            if (restored) applyMarkdown(restored.markdown, restored.title, true)
          }}
          onDiscard={local.discard}
        />
      )}
      <h1 className="text-2xl font-semibold leading-snug tracking-tight text-ink">
        <AutoGrowTextarea
          label={t('editor.inline.title')}
          value={draft.title}
          onChange={(value) => {
            local.markTouched()
            revision.setDraft({ ...draft, title: value })
          }}
          placeholder={t('editor.live.titlePlaceholder')}
        />
      </h1>
      <LiveMarkdownEditor
        key={doc.key}
        kind="card"
        initialValue={doc.initial}
        label={t('editor.live.cardBody')}
        placeholderText={t('editor.live.cardPlaceholder')}
        onChange={(markdown) => {
          local.markTouched()
          applyMarkdown(markdown)
        }}
      />
      <IssueList issues={issues} />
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
        conflictBody={t('editor.live.conflictBody')}
        onReload={() => {
          revision.reload()
          local.afterReload()
        }}
        saved={revision.saved}
        report={revision.report}
      />
    </div>
  )
}

export function IssueList({ issues, blocking = false }: { issues: DocIssue[]; blocking?: boolean }) {
  const { t } = useTranslation()
  if (issues.length === 0) return null
  return (
    <div
      role={blocking ? 'alert' : 'status'}
      className={`rounded-block border p-3 text-sm ${blocking ? 'border-bad/40 bg-bad-soft text-bad' : 'border-warn/40 bg-warn-soft text-warn'}`}
    >
      <div className="flex items-center gap-2 font-medium">
        <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden />
        {blocking ? t('editor.live.issuesBlocking') : t('editor.live.issues')}
      </div>
      <ul className="mt-1.5 space-y-1 pl-6 text-ink">
        {issues.map((issue, index) => (
          <li key={`${issue.line}-${issue.code}-${index}`} className="list-disc">
            {t(`editor.live.issue.${issue.code}`, { line: issue.line + 1, detail: issue.detail ?? '' })}
          </li>
        ))}
      </ul>
    </div>
  )
}
