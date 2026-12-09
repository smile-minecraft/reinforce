import { FileQuestion } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useKnowledgeCard, useKnowledgeCards } from '../../api/hooks/useKnowledgeCards'
import { useCreateEntity } from '../../api/hooks/useLibrary'
import type { KnowledgeCard, Note, OutlineNode } from '../../api/types.ts'
import { KnowledgeCardView } from '../../components/KnowledgeCardView.tsx'
import { ListSkeleton } from '../../components/Notice.tsx'
import { useUnsavedGuard } from '../../workspace/unsavedGuard.ts'
import { AutoGrowTextarea } from '../InlineControls.tsx'
import { InlineRevisionBar } from '../InlineRevision.tsx'
import { useInlineRevision, type InlineSaveAdapter } from '../inlineRevisionState.ts'
import { embedTargetFor, resolveEmbedTarget, type CardCandidate } from './cardCompletion.ts'
import { markdownToOutline, outlineToMarkdown, type DocIssue } from './documentModel.ts'
import { IssueList } from './LiveCardEditor.tsx'
import { LiveMarkdownEditor } from './LiveMarkdownEditor.tsx'
import { DraftOffer } from './DraftNotices.tsx'
import { useLocalDraft } from './useLocalDraft.ts'

function candidateOf(card: Pick<KnowledgeCard, 'id' | 'title' | 'subject'>): CardCandidate {
  return { id: card.id, title: card.title, subject: card.subject }
}

/** Visible cards first, then any referenced card the list did not include. */
function mergeCandidates(...lists: CardCandidate[][]): CardCandidate[] {
  const seen = new Map<string, CardCandidate>()
  for (const list of lists) for (const card of list) if (!seen.has(card.id)) seen.set(card.id, card)
  return [...seen.values()]
}

/**
 * A note in the live preview editor: headings are sections, `![[card]]`
 * lines embed knowledge cards, and `[[` searches the cards this account can
 * see (or creates a new private one).
 */
export function LiveNoteEditor(props: {
  note: Note
  /** Cards the note already references, with titles when known. */
  referencedCards: CardCandidate[]
  onDone: () => void
  saveAdapter: InlineSaveAdapter<Note>
}) {
  const { t } = useTranslation()
  const visible = useKnowledgeCards()
  if (visible.isLoading) return <ListSkeleton rows={3} label={t('common.loading')} />
  return (
    <LiveNoteEditorReady
      {...props}
      initialCards={mergeCandidates((visible.data ?? []).map(candidateOf), props.referencedCards)}
    />
  )
}

function toMarkdown(outline: OutlineNode[], cards: CardCandidate[]): string {
  return outlineToMarkdown(outline, (cardId) => {
    const card = cards.find((item) => item.id === cardId)
    return card ? embedTargetFor(card, cards) : cardId
  })
}

interface EditorDoc {
  key: number
  source: OutlineNode[]
  initial: string
  current: string
}

function LiveNoteEditorReady({
  note,
  initialCards,
  onDone,
  saveAdapter,
}: {
  note: Note
  initialCards: CardCandidate[]
  referencedCards: CardCandidate[]
  onDone: () => void
  saveAdapter: InlineSaveAdapter<Note>
}) {
  const { t } = useTranslation()
  const revision = useInlineRevision(note, 'note', saveAdapter)
  useUnsavedGuard(true, revision.dirty)
  const createEntity = useCreateEntity()
  const draft = revision.draft

  const [created, setCreated] = useState<CardCandidate[]>([])
  const cards = useMemo(() => mergeCandidates(initialCards, created), [initialCards, created])
  // Parsing happens inside CodeMirror callbacks; a card created a moment ago
  // must resolve before React has re-rendered.
  const cardsRef = useRef(cards)
  useEffect(() => {
    cardsRef.current = mergeCandidates(cardsRef.current, cards)
  }, [cards])

  const [doc, setDoc] = useState<EditorDoc>(() => {
    const markdown = toMarkdown(draft.outline, initialCards)
    return { key: 0, source: draft.outline, initial: markdown, current: markdown }
  })
  const [issues, setIssues] = useState<DocIssue[]>([])
  const [blockedSave, setBlockedSave] = useState(false)

  if (draft.outline !== doc.source) {
    const markdown = toMarkdown(draft.outline, cards)
    setDoc({ key: doc.key + 1, source: draft.outline, initial: markdown, current: markdown })
    setIssues([])
  }

  const local = useLocalDraft({
    kind: 'note',
    id: note.id,
    title: draft.title,
    markdown: doc.current,
    baseUpdatedAt: note.updated_at ?? null,
    dirty: revision.dirty,
  })

  function applyMarkdown(markdown: string, title = draft.title, remount = false) {
    const parsed = markdownToOutline(
      markdown,
      (target) => resolveEmbedTarget(cardsRef.current, target)?.id ?? null,
    )
    setIssues(parsed.issues)
    if (parsed.issues.length === 0) setBlockedSave(false)
    setDoc((current) =>
      remount
        ? { key: current.key + 1, source: parsed.outline, initial: markdown, current: markdown }
        : { ...current, source: parsed.outline, current: markdown },
    )
    revision.setDraft({ ...draft, title, outline: parsed.outline })
  }

  async function createCard(title: string): Promise<CardCandidate | null> {
    try {
      const entity = (await createEntity.mutateAsync({
        kind: 'knowledge_card',
        data: { title, subject: note.subject },
      })) as unknown as KnowledgeCard
      const candidate = candidateOf({ id: entity.id, title: entity.title ?? title, subject: entity.subject ?? note.subject })
      cardsRef.current = mergeCandidates(cardsRef.current, [candidate])
      setCreated((current) => [...current, candidate])
      return candidate
    } catch {
      return null
    }
  }

  return (
    <div className="space-y-4">
      {local.offer && (
        <DraftOffer
          draft={local.offer}
          currentUpdatedAt={note.updated_at ?? null}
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
        kind="note"
        initialValue={doc.initial}
        label={t('editor.live.noteBody')}
        placeholderText={t('editor.live.notePlaceholder')}
        cards={cards}
        onCreateCard={createCard}
        renderEmbed={(target) => <EmbeddedCard target={target} cards={cards} />}
        onChange={(markdown) => {
          local.markTouched()
          applyMarkdown(markdown)
        }}
      />
      <IssueList issues={issues} blocking={blockedSave} />
      <InlineRevisionBar
        dirty={revision.dirty}
        canPublish={revision.canPublish}
        publishNow={revision.publishNow}
        setPublishNow={revision.setPublishNow}
        saving={revision.saving || createEntity.isPending}
        onSave={() => {
          // Saving now would drop the text the outline cannot hold.
          if (issues.length > 0) {
            setBlockedSave(true)
            return
          }
          void revision.save()
        }}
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

function EmbeddedCard({ target, cards }: { target: string; cards: CardCandidate[] }) {
  const { t } = useTranslation()
  const match = resolveEmbedTarget(cards, target)
  const { data: card, isLoading } = useKnowledgeCard(match?.id)
  if (!match) {
    return (
      <div className="flex items-center gap-2 rounded-block border border-dashed border-warn/60 bg-warn-soft px-3 py-2.5 text-sm text-warn">
        <FileQuestion className="h-4 w-4 shrink-0" aria-hidden />
        {t('editor.live.embedMissing', { target })}
      </div>
    )
  }
  if (isLoading || !card) return <ListSkeleton rows={1} label={t('common.loading')} />
  return (
    <div className="rf-live-embed rounded-block border border-border bg-surface px-4 py-3">
      <KnowledgeCardView card={card} level={3} size="small" showCardLink />
      {card.blocks.length === 0 && (
        <p className="mt-1 text-sm text-ink-muted">{t('editor.live.embedEmpty')}</p>
      )}
    </div>
  )
}
