import { Play, Search, X } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ApiError } from '../api/client'
import { useKnowledgeCards } from '../api/hooks/useKnowledgeCards'
import { useNotes } from '../api/hooks/useNotes'
import { useSearch } from '../api/hooks/useQuestions'
import { useCreateSession } from '../api/hooks/useStudySession'
import { useSubjectGroups } from '../api/hooks/useSubjectGroups'
import type { OutlineNode, SessionMode, SubjectGroup } from '../api/types'
import { plainText } from '../blocks/plainText'
import { EmptyState, ListSkeleton, Notice } from '../components/Notice'
import { SubjectGroupTree } from '../components/SubjectGroupTree'
import { saveSessionConfig } from '../study/sessionConfig'
import { RightSidebarSlot } from '../workspace/WorkspaceContext'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { resolveGroupSubjects } from '../workspace/workspaceLogic'

function countCardsInOutline(nodes: OutlineNode[]): number {
  let count = 0
  for (const node of nodes) {
    if (node.type === 'card_ref') count += 1
    else count += countCardsInOutline(node.children)
  }
  return count
}

export function ReadingHomePage() {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const [selectedGroupId, setSelectedGroupId] = useState<string | null>(null)
  const [selectedSubject, setSelectedSubject] = useState<string>('')
  const [searchInput, setSearchInput] = useState('')
  const [launchError, setLaunchError] = useState<string | null>(null)

  const {
    data: notes = [],
    isLoading: loadingNotes,
    isError: notesError,
    refetch: refetchNotes,
  } = useNotes()
  const {
    data: cards = [],
    isLoading: loadingCards,
    isError: cardsError,
    refetch: refetchCards,
  } = useKnowledgeCards()
  const { data: subjectGroups = [] } = useSubjectGroups()
  const {
    data: searchResults = [],
    isFetching: searching,
    isError: searchError,
    refetch: refetchSearch,
  } = useSearch(searchInput)
  const createSession = useCreateSession()

  const subjects = useMemo(() => {
    const set = new Set<string>()
    for (const n of notes) set.add(n.subject)
    for (const c of cards) set.add(c.subject)
    return Array.from(set).sort()
  }, [notes, cards])

  const activeGroup = useMemo(
    () => (selectedGroupId ? subjectGroups.find((g) => g.id === selectedGroupId) ?? null : null),
    [subjectGroups, selectedGroupId],
  )

  const groupSubjects = useMemo(
    () => (selectedGroupId ? resolveGroupSubjects(subjectGroups, selectedGroupId) : null),
    [subjectGroups, selectedGroupId],
  )

  const filteredNotes = useMemo(() => {
    let list = notes
    if (groupSubjects) {
      const allowed = new Set(groupSubjects)
      list = list.filter((n) => allowed.has(n.subject))
    }
    if (selectedSubject) {
      list = list.filter((n) => n.subject === selectedSubject)
    }
    return list
  }, [notes, groupSubjects, selectedSubject])

  const filteredCards = useMemo(() => {
    let list = cards
    if (groupSubjects) {
      const allowed = new Set(groupSubjects)
      list = list.filter((c) => allowed.has(c.subject))
    }
    if (selectedSubject) {
      list = list.filter((c) => c.subject === selectedSubject)
    }
    return list
  }, [cards, groupSubjects, selectedSubject])

  async function quickStart(mode: SessionMode, groupOverride?: SubjectGroup) {
    setLaunchError(null)
    const targetGroup = groupOverride ?? activeGroup
    try {
      const res = await createSession.mutateAsync({
        mode,
        subject_group_id: targetGroup?.id,
        subject: !targetGroup && selectedSubject ? selectedSubject : undefined,
      })
      if (res.question_count === 0) {
        setLaunchError(t('study.options.emptySessionError'))
        return
      }
      const cfg = { mode, secondsPerQuestion: null, totalTimeSecs: null }
      saveSessionConfig(res.session_id, cfg)
      const label = targetGroup
        ? t('workspace.tabs.reviewWithTitle', { title: targetGroup.name })
        : t('workspace.tabs.reviewWithTitle', { title: t(`study.modes.${mode}.name`) })
      openTab({
        id: `session:${res.session_id}`,
        kind: 'session',
        path: `/study/session/${encodeURIComponent(res.session_id)}`,
        title: label,
        navState: cfg,
      })
    } catch (err) {
      setLaunchError(err instanceof ApiError ? err.message : t('common.errorGeneric'))
    }
  }

  const hasSearch = searchInput.trim().length > 0

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {/* Right Sidebar: Nested Subject Groups Tree */}
      <RightSidebarSlot>
        <div className="rf-pane-scroll flex-1 overflow-y-auto p-3">
          <SubjectGroupTree
            groups={subjectGroups}
            availableSubjects={subjects}
            selectedGroupId={selectedGroupId}
            onSelectGroup={(gid) => {
              setSelectedGroupId(gid)
              setSelectedSubject('')
            }}
            onReviewGroup={(group) => void quickStart('daily_due', group)}
            editable
          />
        </div>
      </RightSidebarSlot>

      <div className="rf-pane-scroll flex-1 overflow-y-auto">
        <div className="rf-page space-y-8">
          <header className="space-y-4">
            <div className="max-w-[65ch]">
              <h1 className="text-2xl font-semibold tracking-tight text-ink">
                {activeGroup ? activeGroup.name : t('reading.dailyDueBannerTitle')}
              </h1>
              <p className="mt-1.5 text-sm text-ink-muted">
                {activeGroup
                  ? groupSubjects && groupSubjects.length > 0
                    ? t('workspace.groups.selectedGroupSummary', {
                        count: groupSubjects.length,
                        subjects: groupSubjects.join(t('common.listSeparator')),
                      })
                    : t('workspace.groups.groupHasNoSubjects')
                  : t('reading.dailyDueBannerDesc')}
              </p>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={createSession.isPending}
                onClick={() => void quickStart('daily_due')}
                className="rf-btn rf-btn-primary"
              >
                <Play className="h-4 w-4 fill-current" />
                {activeGroup ? t('workspace.groups.reviewThisGroup') : t('reading.startDailyDue')}
              </button>
              <button
                type="button"
                disabled={createSession.isPending}
                onClick={() => void quickStart('weakness_drill')}
                className="rf-btn rf-btn-quiet"
              >
                {t('reading.startWeakness')}
              </button>
            </div>

            {launchError && <Notice tone="warn">{launchError}</Notice>}
          </header>

          <div className="space-y-3">
            <div className="relative">
              <Search className="pointer-events-none absolute top-1/2 left-3 h-4 w-4 -translate-y-1/2 text-ink-muted" />
              <input
                type="search"
                value={searchInput}
                onChange={(e) => setSearchInput(e.target.value)}
                aria-label={t('common.search')}
                placeholder={t('common.search')}
                className="rf-field rf-search"
              />
              {hasSearch && (
                <button
                  type="button"
                  onClick={() => setSearchInput('')}
                  aria-label={t('common.clearSearch')}
                  className="rf-icon-btn absolute top-1/2 right-0.5 -translate-y-1/2"
                >
                  <X className="h-4 w-4" />
                </button>
              )}
            </div>

            {!hasSearch && (subjects.length > 1 || activeGroup) && (
              <div className="flex flex-wrap items-center gap-1.5">
                {activeGroup && (
                  <button
                    type="button"
                    aria-pressed
                    onClick={() => setSelectedGroupId(null)}
                    aria-label={t('workspace.groups.clearNamed', { name: activeGroup.name })}
                    className="rf-chip"
                  >
                    {activeGroup.name}
                    <X className="h-3.5 w-3.5" />
                  </button>
                )}
                <button
                  type="button"
                  aria-pressed={selectedSubject === '' && selectedGroupId === null}
                  onClick={() => {
                    setSelectedSubject('')
                    setSelectedGroupId(null)
                  }}
                  className="rf-chip"
                >
                  {t('common.allSubjects')}
                </button>
                {subjects.map((subj) => (
                  <button
                    key={subj}
                    type="button"
                    aria-pressed={selectedSubject === subj}
                    onClick={() => setSelectedSubject(selectedSubject === subj ? '' : subj)}
                    className="rf-chip"
                  >
                    {subj}
                  </button>
                ))}
              </div>
            )}
          </div>

          {hasSearch ? (
            <section className="space-y-3" aria-live="polite">
              <h2 className="text-base font-semibold text-ink">
                {t('reading.searchResultsHeading')}
              </h2>

              {searching && searchResults.length === 0 ? (
                <ListSkeleton label={t('common.loading')} />
              ) : searchError ? (
                <Notice
                  tone="bad"
                  action={
                    <button
                      type="button"
                      onClick={() => void refetchSearch()}
                      className="rf-btn rf-btn-quiet"
                    >
                      {t('common.retry')}
                    </button>
                  }
                >
                  {t('reading.searchFailed')}
                </Notice>
              ) : searchResults.length === 0 ? (
                <EmptyState>{t('reading.noSearchResults')}</EmptyState>
              ) : (
                <ul className="rf-list">
                  {searchResults.map((hit) => {
                    if (hit.kind === 'note' || hit.kind === 'knowledge_card') {
                      const isNote = hit.kind === 'note'
                      return (
                        <li key={`${hit.kind}-${hit.id}`}>
                          <button
                            type="button"
                            onClick={() =>
                              openTab({
                                id: `${isNote ? 'note' : 'card'}:${hit.id}`,
                                kind: isNote ? 'note' : 'card',
                                path: `/${isNote ? 'notes' : 'cards'}/${encodeURIComponent(hit.id)}`,
                                title: hit.title,
                              })
                            }
                            className="rf-row"
                          >
                            <span className="min-w-0 font-medium text-ink">{hit.title}</span>
                            <span className="shrink-0 text-sm text-ink-muted">
                              {isNote ? t('reading.kindNote') : t('reading.kindCard')}
                            </span>
                          </button>
                        </li>
                      )
                    }
                    const previewText = plainText(hit.title)
                    return (
                      <li
                        key={`q-${hit.id}`}
                        className="flex min-h-13 items-center justify-between gap-4 py-3"
                      >
                        <span className="line-clamp-2 min-w-0 text-ink">
                          {previewText || t('reading.kindQuestion')}
                        </span>
                        <span className="shrink-0 text-sm text-ink-muted">
                          {t('reading.kindQuestion')}
                        </span>
                      </li>
                    )
                  })}
                </ul>
              )}
            </section>
          ) : (
            <>
              <section>
                <SectionHeading
                  title={t('reading.notesHeading')}
                  count={loadingNotes || notesError ? null : filteredNotes.length}
                />
                {loadingNotes ? (
                  <ListSkeleton label={t('common.loading')} />
                ) : notesError ? (
                  <Notice
                    tone="bad"
                    action={
                      <button
                        type="button"
                        onClick={() => void refetchNotes()}
                        className="rf-btn rf-btn-quiet"
                      >
                        {t('common.retry')}
                      </button>
                    }
                  >
                    {t('reading.notesFailed')}
                  </Notice>
                ) : filteredNotes.length === 0 ? (
                  <EmptyState>{t('reading.noNotes')}</EmptyState>
                ) : (
                  <ul className="rf-list">
                    {filteredNotes.map((note) => {
                      const sections = note.outline
                        .filter((n) => n.type === 'section')
                        .map((n) => n.heading)
                        .join(t('common.listSeparator'))
                      return (
                        <li key={note.id}>
                          <button
                            type="button"
                            onClick={() =>
                              openTab({
                                id: `note:${note.id}`,
                                kind: 'note',
                                path: `/notes/${encodeURIComponent(note.id)}`,
                                title: note.title,
                              })
                            }
                            className="rf-row"
                          >
                            <span className="min-w-0 space-y-0.5">
                              <span className="block text-base font-semibold text-ink">
                                {note.title}
                              </span>
                              <span className="line-clamp-2 text-sm text-ink-muted">
                                {[note.subject, sections].filter(Boolean).join('　')}
                              </span>
                            </span>
                            <span className="shrink-0 text-sm text-ink-muted tabular-nums">
                              {t('reading.cardCount', {
                                count: countCardsInOutline(note.outline),
                              })}
                            </span>
                          </button>
                        </li>
                      )
                    })}
                  </ul>
                )}
              </section>

              <section>
                <SectionHeading
                  title={t('reading.cardsHeading')}
                  count={loadingCards || cardsError ? null : filteredCards.length}
                />
                {loadingCards ? (
                  <ListSkeleton label={t('common.loading')} />
                ) : cardsError ? (
                  <Notice
                    tone="bad"
                    action={
                      <button
                        type="button"
                        onClick={() => void refetchCards()}
                        className="rf-btn rf-btn-quiet"
                      >
                        {t('common.retry')}
                      </button>
                    }
                  >
                    {t('reading.cardsFailed')}
                  </Notice>
                ) : filteredCards.length === 0 ? (
                  <EmptyState>{t('reading.noCards')}</EmptyState>
                ) : (
                  <ul className="rf-list">
                    {filteredCards.map((card) => (
                      <li key={card.id}>
                        <button
                          type="button"
                          onClick={() =>
                            openTab({
                              id: `card:${card.id}`,
                              kind: 'card',
                              path: `/cards/${encodeURIComponent(card.id)}`,
                              title: card.title,
                            })
                          }
                          className="rf-row"
                        >
                          <span className="min-w-0 space-y-0.5">
                            <span className="block font-medium text-ink">{card.title}</span>
                            <span className="line-clamp-1 text-sm text-ink-muted">
                              {[card.subject, ...card.topics].join(t('common.listSeparator'))}
                            </span>
                          </span>
                          {card.verification !== 'verified' && (
                            <span className="shrink-0 text-sm font-medium text-warn">
                              {t('common.unchecked')}
                            </span>
                          )}
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </section>
            </>
          )}
        </div>
      </div>
    </div>
  )
}

function SectionHeading({ title, count }: { title: string; count: number | null }) {
  const { t } = useTranslation()
  return (
    <div className="mb-2 flex items-baseline justify-between gap-3">
      <h2 className="text-base font-semibold text-ink">{title}</h2>
      {count !== null && (
        <span className="text-sm text-ink-muted tabular-nums">
          {t('reading.subjectCount', { count })}
        </span>
      )}
    </div>
  )
}
