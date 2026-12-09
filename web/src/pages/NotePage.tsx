import { FileOutput, Pencil } from 'lucide-react'
import { useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useParams } from 'react-router'
import { isCardCollapsed, isChapterCollapsed } from '../anim/collapse'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import { useKnowledgeCardsByIds } from '../api/hooks/useKnowledgeCards'
import { useNote } from '../api/hooks/useNotes'
import { useCreateSession } from '../api/hooks/useStudySession'
import type { KnowledgeCard, Note } from '../api/types'
import { MarkdownBlock } from '../blocks/MarkdownBlock'
import { AnchorDrawer } from '../components/AnchorDrawer'
import { CheckMark, KnowledgeCardView } from '../components/KnowledgeCardView'
import { ErrorNotice, ListSkeleton, Notice } from '../components/Notice'
import { Pill, PillRow } from '../components/Pill'
import { LiveNoteEditor } from '../editor/live/LiveNoteEditor.tsx'
import { UnsavedDraftNotice } from '../editor/live/DraftNotices.tsx'
import { canOf } from '../api/access'
import { AccessPills } from '../library/AccessPills'
import { PublishAction } from '../library/PublishAction'
import { useDirectWriteAdapter } from '../library/directWrite'
import { saveSessionConfig } from '../study/sessionConfig'
import { RightSidebarSlot } from '../workspace/WorkspaceContext'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { canLeaveCurrentPage } from '../workspace/unsavedGuard.ts'
import { flattenOutlineIntoChapters, type OutlineCardEntry } from './readers/noteOutline'
import { useEditingMode } from '../workspace/editQuery.ts'
import { ReadingPanels } from '../comments/ReadingPanels.tsx'
import { noteBlockTexts, noteCommentableBlocks } from '../comments/commentableBlocks.ts'

const CHECKED_STORAGE_PREFIX = 'reinforce:noteChecked:v1:'

function loadCheckedSet(noteId: string | undefined): Set<string> {
  if (!noteId || typeof window === 'undefined') return new Set()
  try {
    const raw = window.localStorage.getItem(`${CHECKED_STORAGE_PREFIX}${noteId}`)
    if (!raw) return new Set()
    const parsed = JSON.parse(raw)
    return Array.isArray(parsed) ? new Set(parsed.filter((x) => typeof x === 'string')) : new Set()
  } catch {
    return new Set()
  }
}

function saveCheckedSet(noteId: string | undefined, checked: Set<string>) {
  if (!noteId || typeof window === 'undefined') return
  try {
    window.localStorage.setItem(
      `${CHECKED_STORAGE_PREFIX}${noteId}`,
      JSON.stringify(Array.from(checked)),
    )
  } catch {
    // Ignore storage quota errors
  }
}

export function NotePage() {
  const { id } = useParams()
  return <NotePageContent key={id ?? ''} id={id} />
}

function NotePageContent({ id }: { id: string | undefined }) {
  const { t } = useTranslation()
  const { openTab, setTabTitle, setMobileRightOpen } = useWorkspace()
  const { data: note, isLoading, error, refetch } = useNote(id)
  const createSession = useCreateSession()

  const [activeAnchorId, setActiveAnchorId] = useState<string | null>(null)
  const [checkedByNote, setCheckedByNote] = useState<Record<string, Set<string>>>(() =>
    id ? { [id]: loadCheckedSet(id) } : {},
  )
  const [showChecked, setShowChecked] = useState(false)
  const [reviewError, setReviewError] = useState<string | null>(null)
  const [openingCardId, setOpeningCardId] = useState<string | null>(null)
  const [editing, setEditing] = useEditingMode()
  const saveAdapter = useDirectWriteAdapter<Note>('note', id ?? '')

  const checkedKeys = useMemo(
    () => (id ? (checkedByNote[id] ?? loadCheckedSet(id)) : new Set<string>()),
    [id, checkedByNote],
  )

  useEffect(() => {
    if (id && note?.title) {
      setTabTitle(`note:${id}`, note.title)
    }
  }, [id, note?.title, setTabTitle])

  const { chapters, allCardIds } = useMemo(
    () =>
      note
        ? flattenOutlineIntoChapters(note.outline, note.title)
        : { chapters: [], allCardIds: [] },
    [note],
  )

  const uniqueCardIds = useMemo(() => Array.from(new Set(allCardIds)), [allCardIds])
  const cardQueries = useKnowledgeCardsByIds(uniqueCardIds)

  const cardMap = useMemo(() => {
    const map = new Map<string, { card?: KnowledgeCard; loading: boolean; error: boolean }>()
    uniqueCardIds.forEach((cid, i) => {
      const q = cardQueries[i]
      map.set(cid, {
        card: q?.data,
        loading: q?.isLoading ?? false,
        error: q?.isError ?? false,
      })
    })
    return map
  }, [uniqueCardIds, cardQueries])

  const allTags = useMemo(() => {
    const tags = new Set<string>()
    if (note) tags.add(note.subject)
    for (const cid of uniqueCardIds) {
      const card = cardMap.get(cid)?.card
      if (card) {
        for (const topic of card.topics) tags.add(topic)
      }
    }
    return Array.from(tags)
  }, [note, uniqueCardIds, cardMap])

  const allEntries = useMemo(() => chapters.flatMap((ch) => ch.cards), [chapters])
  const totalCount = allEntries.length
  const checkedCount = useMemo(
    () => allEntries.filter((entry) => checkedKeys.has(entry.key)).length,
    [allEntries, checkedKeys],
  )
  const allDismissed = totalCount > 0 && checkedCount >= totalCount && !showChecked

  function toggleChecked(entryKey: string) {
    if (!id) return
    setCheckedByNote((prev) => {
      const current = prev[id] ?? loadCheckedSet(id)
      const next = new Set(current)
      if (next.has(entryKey)) next.delete(entryKey)
      else next.add(entryKey)
      saveCheckedSet(id, next)
      return { ...prev, [id]: next }
    })
  }

  function resetChecked() {
    if (!id) return
    const empty = new Set<string>()
    saveCheckedSet(id, empty)
    setCheckedByNote((prev) => ({ ...prev, [id]: empty }))
  }

  function scrollToCard(entryKey: string, cardId: string) {
    if (checkedKeys.has(entryKey) && !showChecked) {
      toggleChecked(entryKey)
    }
    setMobileRightOpen(false)
    window.requestAnimationFrame(() => {
      const el = document.getElementById(`note-entry-${entryKey}`) ?? document.getElementById(`card-${cardId}`)
      el?.scrollIntoView({ behavior: 'smooth', block: 'start' })
    })
  }

  async function openRelatedQuestionsTab(card: KnowledgeCard) {
    setReviewError(null)
    setOpeningCardId(card.id)
    try {
      const res = await createSession.mutateAsync({
        mode: 'topic_drill',
        knowledge_card_ids: [card.id],
      })
      if (res.question_count === 0) {
        setReviewError(`${card.title}：${t('workspace.sidebar.noRelatedQuestions')}`)
        return
      }
      const cfg = {
        mode: 'topic_drill' as const,
        secondsPerQuestion: null,
        totalTimeSecs: null,
      }
      saveSessionConfig(res.session_id, cfg)
      openTab({
        id: `session:${res.session_id}`,
        kind: 'session',
        path: `/study/session/${encodeURIComponent(res.session_id)}`,
        titleKey: 'workspace.tabs.reviewWithTitle',
        navOptions: { title: card.title },
        navState: cfg,
      })
    } catch (err) {
      setReviewError(localizedErrorMessage(err, asApiErrorTranslator(t)))
    } finally {
      setOpeningCardId(null)
    }
  }

  function renderCardView(entry: OutlineCardEntry, level: 1 | 2 | 3 | 4) {
    const isChecked = checkedKeys.has(entry.key)
    const queryEntry = cardMap.get(entry.cardId)
    return (
      <div
        key={entry.key}
        id={`note-entry-${entry.key}`}
        className="rf-collapse-item scroll-mt-4"
        data-collapsed={isCardCollapsed(isChecked, showChecked)}
        inert={isCardCollapsed(isChecked, showChecked)}
      >
        <div className="rf-collapse-inner">
          <div className="pt-10">
            {!queryEntry || queryEntry.loading ? (
              <ListSkeleton rows={1} label={t('common.loading')} />
            ) : queryEntry.error || !queryEntry.card ? (
              <Notice tone="bad">{t('reading.missingCard')}</Notice>
            ) : (
              <KnowledgeCardView
                card={queryEntry.card}
                level={level}
                checked={isChecked}
                onToggleChecked={() => toggleChecked(entry.key)}
                onOpenAnchor={setActiveAnchorId}
                onOpenRelatedQuestions={(c) => void openRelatedQuestionsTab(c)}
                openingQuestions={openingCardId === queryEntry.card.id}
                showCardLink
              />
            )}
          </div>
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

  if (error || !note) {
    return (
      <div className="p-6">
        <ErrorNotice error={error} onRetry={() => void refetch()} backTo="/" />
      </div>
    )
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <RightSidebarSlot>
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="shrink-0 space-y-2 px-5 pt-4 pb-2">
            <div className="flex items-baseline justify-between gap-2">
              <h2 className="text-sm font-semibold text-ink">
                {t('workspace.sidebar.documentList')}
              </h2>
              <span className="text-sm text-ink-muted tabular-nums">
                {t('workspace.sidebar.checkedProgress', { done: checkedCount, total: totalCount })}
              </span>
            </div>
            {checkedCount > 0 && (
              <div className="-mx-3 flex flex-wrap">
                <button
                  type="button"
                  aria-pressed={showChecked}
                  onClick={() => setShowChecked((v) => !v)}
                  className="rf-btn rf-btn-ghost"
                >
                  {showChecked
                    ? t('workspace.sidebar.hideChecked')
                    : t('workspace.sidebar.showChecked')}
                </button>
                <button type="button" onClick={resetChecked} className="rf-btn rf-btn-ghost">
                  {t('workspace.sidebar.resetChecked')}
                </button>
              </div>
            )}
          </div>

          <nav
            className="rf-pane-scroll flex-1 space-y-4 overflow-y-auto px-3 pb-6"
            aria-label={t('workspace.sidebar.documentList')}
          >
            {chapters.map((chapter) => (
              <div key={chapter.id} style={{ paddingLeft: `${chapter.depth * 12}px` }}>
                <div className="px-2 py-1 text-xs font-semibold text-ink-muted">
                  {chapter.heading}
                </div>
                <ul>
                  {chapter.cards.map((entry, idx) => {
                    const card = cardMap.get(entry.cardId)?.card
                    const isChecked = checkedKeys.has(entry.key)
                    const label = card?.title ?? `${t('workspace.tabs.card')} ${idx + 1}`

                    return (
                      <li
                        key={entry.key}
                        className="flex items-center rounded-block transition-colors hover:bg-subtle"
                      >
                        <button
                          type="button"
                          onClick={() => scrollToCard(entry.key, entry.cardId)}
                          className={`min-h-10 min-w-0 flex-1 px-2 py-1.5 text-left text-sm ${
                            isChecked ? 'text-ink-muted line-through' : 'text-ink'
                          }`}
                        >
                          {label}
                        </button>
                        <button
                          type="button"
                          role="checkbox"
                          aria-checked={isChecked}
                          aria-label={t('workspace.sidebar.markDone', { title: label })}
                          onClick={() => toggleChecked(entry.key)}
                          className="group flex h-10 w-10 shrink-0 items-center justify-center rounded-control"
                        >
                          <CheckMark checked={isChecked} />
                        </button>
                      </li>
                    )
                  })}
                </ul>
              </div>
            ))}
          </nav>
        </div>
      </RightSidebarSlot>

      <div className="rf-pane-scroll flex-1 overflow-y-auto">
        <div className="rf-page">
          <header className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
            <div className="min-w-0 flex-[1_1_16rem]">
              {!editing && (
                <h1 className="text-2xl font-semibold tracking-tight text-ink">{note.title}</h1>
              )}
              {(note.visibility || note.owner) && (
                <PillRow className="mt-2" label={t('access.label')}>
                  <AccessPills entity={note} />
                </PillRow>
              )}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              {!editing && <PublishAction root={{ kind: 'note', data: note }} />}
              {!editing && canOf(note).edit && (
                <button
                  type="button"
                  onClick={() => setEditing(true)}
                  className="rf-btn rf-btn-quiet rf-btn-sm"
                >
                  <Pencil className="h-4 w-4" />
                  {t('editor.inline.editButton')}
                </button>
              )}
              <button
                type="button"
                onClick={() =>
                  openTab({
                    id: 'export',
                    kind: 'export',
                    path: '/export',
                    title: t('workspace.tabs.export'),
                  })
                }
                className="rf-btn rf-btn-quiet rf-btn-sm"
              >
                <FileOutput className="h-4 w-4" />
                {t('nav.exportShort')}
              </button>
            </div>
            {allTags.length > 0 && (
              <PillRow className="basis-full">
                {allTags.map((tag, idx) => (
                  <Pill key={`${idx}:${tag}`} tone={idx === 0 ? 'accent' : 'neutral'}>
                    {tag}
                  </Pill>
                ))}
              </PillRow>
            )}
          </header>

          {reviewError && (
            <div className="mt-6">
              <Notice tone="warn">{reviewError}</Notice>
            </div>
          )}

          {allDismissed && (
            <section className="mt-8 rounded-block bg-accent-soft p-6">
              <h2 className="text-base font-semibold text-ink">
                {t('workspace.sidebar.allCheckedTitle')}
              </h2>
              <p className="mt-1 text-sm text-ink">{t('workspace.sidebar.allCheckedDesc')}</p>
              <div className="mt-4 flex flex-wrap gap-2">
                <button type="button" onClick={resetChecked} className="rf-btn rf-btn-primary">
                  {t('workspace.sidebar.resetChecked')}
                </button>
                <button
                  type="button"
                  onClick={() => setShowChecked(true)}
                  className="rf-btn rf-btn-quiet"
                >
                  {t('workspace.sidebar.showChecked')}
                </button>
              </div>
            </section>
          )}

          {!editing && canOf(note).edit && (
            <div className="mt-4">
              <UnsavedDraftNotice kind="note" id={note.id} onContinue={() => setEditing(true)} />
            </div>
          )}

          {!editing && note.visibility === 'public' && canOf(note).comment ? (
            <ReadingPanels
              kind="note"
              entity={note}
              blockTexts={noteBlockTexts(
                note,
                new Map(
                  Array.from(cardMap.entries()).flatMap(([cid, entry]) =>
                    entry.card ? [[cid, entry.card] as const] : [],
                  ),
                ),
              )}
              blocks={noteCommentableBlocks(
                note,
                new Map(
                  Array.from(cardMap.entries()).flatMap(([cid, entry]) =>
                    entry.card ? [[cid, entry.card] as const] : [],
                  ),
                ),
              )}
            >
              {chapters.map((chapter) => (
                <section key={chapter.id} id={chapter.id} className="pt-8 first:pt-0">
                  {chapter.depth === 0 ? (
                    <h2 className="text-xl font-semibold tracking-tight text-ink">{chapter.heading}</h2>
                  ) : (
                    <h3 className="text-lg font-semibold text-ink">{chapter.heading}</h3>
                  )}
                  {chapter.introMarkdown && (
                    <div className="mt-1.5 max-w-[65ch]" data-comment-block={`note-intro:${chapter.id}`}>
                      <MarkdownBlock text={chapter.introMarkdown} />
                    </div>
                  )}
                  {chapter.cards.map((entry) => renderCardView(entry, chapter.depth === 0 ? 3 : 4))}
                </section>
              ))}
            </ReadingPanels>
          ) : editing ? (
            <LiveNoteEditor
              note={note}
              saveAdapter={saveAdapter}
              referencedCards={uniqueCardIds.flatMap((cardId) => {
                const card = cardMap.get(cardId)?.card
                return card ? [{ id: card.id, title: card.title, subject: card.subject }] : []
              })}
              onDone={() => {
                if (canLeaveCurrentPage()) setEditing(false)
              }}
            />
          ) : (
            chapters.map((chapter) => {
              const visibleCards = chapter.cards.filter(
                (entry) => showChecked || !checkedKeys.has(entry.key),
              )
              const chapterHidden = isChapterCollapsed(
                chapter.cards.length,
                visibleCards.length,
                showChecked,
              )

              return (
                <section
                  key={chapter.id}
                  id={chapter.id}
                  className="rf-collapse-item"
                  data-collapsed={chapterHidden}
                  inert={chapterHidden}
                >
                  <div className="rf-collapse-inner">
                    <div className={chapter.depth === 0 ? 'pt-12' : 'pt-8'}>
                      {chapter.depth === 0 ? (
                        <h2 className="text-xl font-semibold tracking-tight text-ink">
                          {chapter.heading}
                        </h2>
                      ) : (
                        <h3 className="text-lg font-semibold text-ink">{chapter.heading}</h3>
                      )}
                      {chapter.introMarkdown && (
                        <div className="mt-1.5 max-w-[65ch]">
                          <MarkdownBlock text={chapter.introMarkdown} />
                        </div>
                      )}
                    </div>

                    {chapter.cards.map((entry) =>
                      renderCardView(entry, chapter.depth === 0 ? 3 : 4),
                    )}
                  </div>
                </section>
              )
            })
          )}
        </div>
      </div>

      <AnchorDrawer anchorId={activeAnchorId} onClose={() => setActiveAnchorId(null)} />
    </div>
  )
}
