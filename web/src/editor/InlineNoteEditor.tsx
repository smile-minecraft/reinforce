import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { Note, OutlineNode } from '../api/types.ts'
import { useUnsavedGuard } from '../workspace/unsavedGuard.ts'
import { AutoGrowTextarea, EditIconButton } from './InlineControls.tsx'
import { InlineMarkdownEditor } from './InlineMarkdownEditor.tsx'
import { InlineRevisionBar } from './InlineRevision.tsx'
import { useInlineRevision, type InlineSaveAdapter } from './inlineRevisionState.ts'
import {
  addSection,
  deleteSection,
  moveCardRef,
  moveSection,
  setCardRefs,
  setSectionHeading,
  setSectionIntro,
} from './inlineEntityModel.ts'

function SectionEditor({
  note,
  node,
  path,
  depth,
  activeIntro,
  setActiveIntro,
  availableCards,
  renderCard,
  onChange,
}: {
  note: Note
  node: Extract<OutlineNode, { type: 'section' }>
  path: number[]
  depth: number
  activeIntro: string | null
  setActiveIntro: (key: string | null) => void
  availableCards: Array<{ id: string; title: string }>
  renderCard: (cardId: string, key: string) => ReactNode
  onChange: (next: Note) => void
}) {
  const { t } = useTranslation()
  const key = path.join('.')
  const refs = node.children
    .map((child, index) => ({ child, index }))
    .filter((entry): entry is { child: Extract<OutlineNode, { type: 'card_ref' }>; index: number } =>
      entry.child.type === 'card_ref',
    )
    .map((entry) => entry.child.card_id)
  const introKey = `intro-${key}`

  return (
    <section className={depth === 0 ? 'pt-8' : 'pt-6'}>
      <div className="flex flex-wrap items-center gap-2">
        <div className="min-w-0 flex-1">
          <AutoGrowTextarea
            label={t('editor.inline.sectionHeading')}
            value={node.heading}
            onChange={(value) => onChange(setSectionHeading(note, path, value))}
            className={depth === 0 ? 'text-xl font-semibold tracking-tight' : 'text-lg font-semibold'}
          />
        </div>
        <EditIconButton
          label={t('editor.inline.sectionMoveUp')}
          onClick={() => onChange(moveSection(note, path, -1))}
          disabled={path[path.length - 1] === 0}
        >
          ↑
        </EditIconButton>
        <EditIconButton
          label={t('editor.inline.sectionMoveDown')}
          onClick={() => onChange(moveSection(note, path, 1))}
        >
          ↓
        </EditIconButton>
        <EditIconButton
          label={t('editor.inline.sectionDelete')}
          onClick={() => onChange(deleteSection(note, path))}
          danger
        >
          ×
        </EditIconButton>
      </div>

      <div className="mt-1.5 max-w-[65ch]">
        <InlineMarkdownEditor
          label={t('editor.inline.sectionIntro')}
          text={node.intro_markdown ?? ''}
          active={activeIntro === introKey}
          onActivate={() => setActiveIntro(introKey)}
          onDeactivate={() => setActiveIntro(null)}
          onChange={(value) => onChange(setSectionIntro(note, path, value))}
          onMove={() => {}}
          onDelete={() => onChange(setSectionIntro(note, path, ''))}
          canMoveUp={false}
          canMoveDown={false}
          showArrange={false}
        />
      </div>

      <div className="mt-4 space-y-2">
        <div className="text-xs font-semibold text-ink-muted">{t('editor.inline.cardRefs')}</div>
        {refs.map((cardId, index) => (
          <div key={`${key}-ref-${index}-${cardId}`} className="space-y-1 rounded-block border border-border bg-surface p-3">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="min-w-0 flex-1 truncate text-sm font-medium text-ink">
                {availableCards.find((card) => card.id === cardId)?.title ?? cardId}
              </span>
              <EditIconButton
                label={t('editor.inline.moveUp')}
                onClick={() => onChange(moveCardRef(note, path, cardId, -1))}
                disabled={index === 0}
              >
                ↑
              </EditIconButton>
              <EditIconButton
                label={t('editor.inline.moveDown')}
                onClick={() => onChange(moveCardRef(note, path, cardId, 1))}
                disabled={index === refs.length - 1}
              >
                ↓
              </EditIconButton>
              <EditIconButton
                label={t('editor.inline.cardRefDelete')}
                onClick={() => onChange(setCardRefs(note, path, refs.filter((_, i) => i !== index)))}
                danger
              >
                ×
              </EditIconButton>
            </div>
            {renderCard(cardId, `${key}-entry-${index}`)}
          </div>
        ))}
        <select
          aria-label={t('editor.inline.cardRefAdd')}
          value=""
          onChange={(event) => {
            if (!event.target.value) return
            onChange(setCardRefs(note, path, [...refs, event.target.value]))
          }}
          className="rf-inline-input min-h-11 w-full rounded-block border border-dashed border-border bg-surface px-2 text-sm text-ink"
        >
          <option value="">{availableCards.length ? t('editor.inline.cardRefAdd') : t('editor.inline.noCards')}</option>
          {availableCards
            .filter((card) => !refs.includes(card.id))
            .map((card) => (
              <option key={card.id} value={card.id}>
                {card.title}
              </option>
            ))}
        </select>
      </div>

      {node.children.map((child, index) =>
        child.type === 'section' ? (
          <SectionEditor
            key={`${key}-child-${index}`}
            note={note}
            node={child}
            path={[...path, index]}
            depth={depth + 1}
            activeIntro={activeIntro}
            setActiveIntro={setActiveIntro}
            availableCards={availableCards}
            renderCard={renderCard}
            onChange={onChange}
          />
        ) : null,
      )}

      <button
        type="button"
        onClick={() => onChange(addSection(note, path, t('editor.inline.sectionHeading')))}
        className="rf-inline-icon-btn mt-3 min-h-11 rounded-control border border-dashed border-border bg-surface px-3 text-xs text-ink-muted hover:border-accent hover:text-accent"
      >
        {t('editor.inline.sectionAdd')}
      </button>
    </section>
  )
}

export function InlineNoteEditor({
  note,
  availableCards,
  renderCard,
  onDone,
  saveAdapter,
}: {
  note: Note
  availableCards: Array<{ id: string; title: string }>
  renderCard: (cardId: string, key: string) => ReactNode
  onDone: () => void
  /** Writes into a proposal draft instead of the note itself. */
  saveAdapter?: InlineSaveAdapter<Note>
}) {
  const { t } = useTranslation()
  const revision = useInlineRevision(note, 'note', saveAdapter)
  useUnsavedGuard(true, revision.dirty)
  const [activeIntro, setActiveIntro] = useState<string | null>(null)
  const draft = revision.draft

  return (
    <div className="space-y-4">
      <div className="text-xs font-medium text-accent">{t('editor.inline.badge')}</div>
      <header>
        <AutoGrowTextarea
          label={t('editor.inline.title')}
          value={draft.title}
          onChange={(value) => revision.setDraft({ ...draft, title: value })}
          className="text-2xl font-semibold tracking-tight"
        />
      </header>

      {draft.outline.map((node, index) =>
        node.type === 'section' ? (
          <SectionEditor
            key={`section-${index}`}
            note={draft}
            node={node}
            path={[index]}
            depth={0}
            activeIntro={activeIntro}
            setActiveIntro={setActiveIntro}
            availableCards={availableCards}
            renderCard={renderCard}
            onChange={revision.setDraft}
          />
        ) : null,
      )}
      <button
        type="button"
        onClick={() =>
          revision.setDraft(addSection(draft, [], t('editor.inline.sectionHeading')))
        }
        className="rf-inline-icon-btn min-h-11 rounded-control border border-dashed border-border bg-surface px-3 text-sm text-ink-muted hover:border-accent hover:text-accent"
      >
        {t('editor.inline.sectionAdd')}
      </button>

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
