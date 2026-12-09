import { useTranslation } from 'react-i18next'
import { useKnowledgeCardsByIds } from '../../api/hooks/useKnowledgeCards'
import type { KnowledgeCard, Note } from '../../api/types'
import { MarkdownBlock } from '../../blocks/MarkdownBlock'
import { KnowledgeCardView } from '../../components/KnowledgeCardView'
import { Pill, PillRow } from '../../components/Pill'
import { flattenOutlineIntoChapters } from './noteOutline'

/**
 * A note as its reading page lays it out. The study page keeps its own
 * read/unread folding; this is the plain reading body a proposal draft shows.
 */
export function NoteReading({
  note,
  resolveCard,
}: {
  note: Note
  /** Cards staged in the same proposal are not stored yet, so they are injected. */
  resolveCard?: (cardId: string) => KnowledgeCard | null
}) {
  const { t } = useTranslation()
  const { chapters } = flattenOutlineIntoChapters(note.outline, note.title)
  const stagedMisses = chapters
    .flatMap((chapter) => chapter.cards.map((entry) => entry.cardId))
    .filter((cardId) => !resolveCard?.(cardId))
  const queries = useKnowledgeCardsByIds(Array.from(new Set(stagedMisses)))
  const loaded = new Map(
    queries.flatMap((query) => (query.data ? [[query.data.id, query.data] as const] : [])),
  )

  return (
    <article className="space-y-6">
      <header className="space-y-2">
        <PillRow>
          <Pill tone="accent">{note.subject}</Pill>
        </PillRow>
        <h3 className="text-2xl font-semibold tracking-tight text-ink">{note.title}</h3>
      </header>

      {chapters.map((chapter) => {
        const Heading = chapter.depth === 0 ? 'h4' : 'h5'
        return (
          <section key={chapter.id} className="space-y-4">
            <Heading
              className={
                chapter.depth === 0
                  ? 'text-xl font-semibold tracking-tight text-ink'
                  : 'text-lg font-semibold text-ink'
              }
            >
              {chapter.heading}
            </Heading>
            {chapter.introMarkdown && (
              <div className="max-w-[65ch]">
                <MarkdownBlock text={chapter.introMarkdown} />
              </div>
            )}
            <div className="space-y-10 pt-2">
              {chapter.cards.map((entry) => {
                const card = resolveCard?.(entry.cardId) ?? loaded.get(entry.cardId)
                return card ? (
                  <KnowledgeCardView key={entry.key} card={card} level={4} showCardLink />
                ) : (
                  <p
                    key={entry.key}
                    className="rounded-block bg-canvas px-5 py-4 text-sm text-ink-muted"
                  >
                    {t('reading.missingCard')}
                  </p>
                )
              })}
            </div>
          </section>
        )
      })}
    </article>
  )
}
