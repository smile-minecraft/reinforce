import {
  BookOpen,
  CircleHelp,
  ClipboardList,
  FileText,
  Folder,
  Hash,
  Inbox,
  Layers,
  ListOrdered,
  Play,
  Search,
  X,
} from 'lucide-react'
import { useMemo, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import { useKnowledgeCards } from '../api/hooks/useKnowledgeCards'
import { useNotes } from '../api/hooks/useNotes'
import {
  useExamSets,
  useQuestionGroups,
  useQuestionsBySubject,
  useSearch,
} from '../api/hooks/useQuestions'
import { useAuthSession, useAuthStatus } from '../api/hooks/useAuth'
import { useCreateSession } from '../api/hooks/useStudySession'
import { deriveManageAccess } from '../lib/authLogic'
import { useSubjectGroups } from '../api/hooks/useSubjectGroups'
import type { ExamSet, QuestionCard, SessionMode, SubjectGroup } from '../api/types'
import { EmptyState, ListSkeleton, Notice } from '../components/Notice'
import { Pill, PillToggle } from '../components/Pill'
import { SubjectGroupTree } from '../components/SubjectGroupTree'
import { SubjectTree, TreeItem, TreeNotice } from '../components/SubjectTree'
import { MyLibrarySection } from '../library/MyLibrarySection'
import { MySidebarTree } from '../library/MySidebarTree'
import { saveSessionConfig } from '../study/sessionConfig'
import {
  buildSubjectExamTree,
  buildSubjectTree,
  flattenSubjectFolders,
  SUBJECT_TREE_STORAGE_KEY,
  type SubjectExamBranch,
  type SubjectTreeCardRef,
  type SubjectTreeFolder,
  type SubjectTreeNote,
  type SubjectTreeSection,
  type SubjectTreeSubject,
} from '../workspace/subjectTree'
import { searchHitTarget } from '../workspace/searchTargets'
import { questionTitle, resolveGroupSubjects } from '../workspace/workspaceLogic'
import { RightSidebarSlot } from '../workspace/WorkspaceContext'
import { useWorkspace } from '../workspace/workspaceContextValue'

export function ReadingHomePage() {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const [selectedGroupId, setSelectedGroupId] = useState<string | null>(null)
  const [searchInput, setSearchInput] = useState('')
  const [launchError, setLaunchError] = useState<string | null>(null)

  const { data: authStatus } = useAuthStatus()
  const { data: session } = useAuthSession(Boolean(authStatus?.authenticated))
  const canManageGroups = deriveManageAccess(authStatus, session?.caps).subjects

  const notesQuery = useNotes()
  const cardsQuery = useKnowledgeCards()
  const subjectGroupsQuery = useSubjectGroups()
  const examSetsQuery = useExamSets()
  const searchQuery = useSearch(searchInput)
  const createSession = useCreateSession()

  // The public tree shows public records only; private ones live under "Mine".
  const notes = useMemo(
    () => (notesQuery.data ?? []).filter((note) => note.visibility !== 'private'),
    [notesQuery.data],
  )
  const cards = useMemo(
    () => (cardsQuery.data ?? []).filter((card) => card.visibility !== 'private'),
    [cardsQuery.data],
  )
  const subjectGroups = useMemo(() => subjectGroupsQuery.data ?? [], [subjectGroupsQuery.data])
  const examSets = useMemo(
    () => (examSetsQuery.data ?? []).filter((exam) => exam.visibility !== 'private'),
    [examSetsQuery.data],
  )
  const searchResults = searchQuery.data ?? []

  /** Every subject the reader can open something in. */
  const subjects = useMemo(() => {
    const set = new Set<string>()
    for (const note of notes) set.add(note.subject)
    for (const card of cards) set.add(card.subject)
    for (const exam of examSets) set.add(exam.subject)
    return Array.from(set).sort((a, b) => a.localeCompare(b))
  }, [notes, cards, examSets])

  const activeGroup = useMemo(
    () => (selectedGroupId ? (subjectGroups.find((group) => group.id === selectedGroupId) ?? null) : null),
    [subjectGroups, selectedGroupId],
  )

  const selectedSubjects = useMemo(
    () => (selectedGroupId ? resolveGroupSubjects(subjectGroups, selectedGroupId) : null),
    [subjectGroups, selectedGroupId],
  )

  const model = useMemo(
    () =>
      buildSubjectTree({
        groups: subjectGroups,
        subjects,
        notes,
        cards,
        restrictTo: selectedSubjects,
      }),
    [subjectGroups, subjects, notes, cards, selectedSubjects],
  )

  const examsBySubject = useMemo(() => {
    const map = new Map<string, ExamSet[]>()
    for (const exam of examSets) {
      const list = map.get(exam.subject) ?? []
      list.push(exam)
      map.set(exam.subject, list)
    }
    return map
  }, [examSets])

  // A default only for a first visit with no saved state: open every group so
  // the reader starts with a list of subjects instead of one closed row.
  const defaultExpandedIds = useMemo(
    () => flattenSubjectFolders(model.folders).map((folder) => `folder:${folder.id}`),
    [model.folders],
  )

  async function quickStart(mode: SessionMode, groupOverride?: SubjectGroup) {
    setLaunchError(null)
    const targetGroup = groupOverride ?? activeGroup
    try {
      const res = await createSession.mutateAsync({
        mode,
        subject_group_id: targetGroup?.id,
      })
      if (res.question_count === 0) {
        setLaunchError(t('study.options.emptySessionError'))
        return
      }
      const cfg = { mode, secondsPerQuestion: null, totalTimeSecs: null }
      saveSessionConfig(res.session_id, cfg)
      openTab({
        id: `session:${res.session_id}`,
        kind: 'session',
        path: `/study/session/${encodeURIComponent(res.session_id)}`,
        navState: cfg,
        titleKey: 'workspace.tabs.reviewWithTitle',
        navOptions: targetGroup ? { title: targetGroup.name } : { titleKey: `study.modes.${mode}.name` },
      })
    } catch (err) {
      setLaunchError(localizedErrorMessage(err, asApiErrorTranslator(t)))
    }
  }

  function openNote(note: SubjectTreeNote) {
    openTab({
      id: `note:${note.id}`,
      kind: 'note',
      path: `/notes/${encodeURIComponent(note.id)}`,
      title: note.title,
    })
  }

  function openCard(ref: SubjectTreeCardRef) {
    openTab({
      id: `card:${ref.cardId}`,
      kind: 'card',
      path: `/cards/${encodeURIComponent(ref.cardId)}`,
      ...(ref.title ? { entityTitle: ref.title } : { titleKey: 'reading.missingTitle' }),
    })
  }

  function renderCard(ref: SubjectTreeCardRef, id: string, level: number): ReactNode {
    return (
      <TreeItem
        key={id}
        id={id}
        level={level}
        label={ref.title ?? t('reading.missingTitle')}
        icon={Layers}
        muted={!ref.title}
        onActivate={() => openCard(ref)}
      />
    )
  }

  function renderSection(section: SubjectTreeSection, level: number): ReactNode {
    return (
      <TreeItem
        key={section.id}
        id={section.id}
        level={level}
        label={section.heading}
        icon={Hash}
        trailing={<TreeCount text={t('reading.cardCount', { count: section.cardCount })} />}
        hasChildren={section.cards.length > 0 || section.children.length > 0}
      >
        {section.children.map((child) => renderSection(child, level + 1))}
        {section.cards.map((ref, index) => renderCard(ref, `${section.id}:card:${index}`, level + 1))}
      </TreeItem>
    )
  }

  function renderNote(note: SubjectTreeNote, level: number): ReactNode {
    return (
      <TreeItem
        key={`note:${note.id}`}
        id={`note:${note.id}`}
        level={level}
        label={note.title}
        icon={FileText}
        trailing={<TreeCount text={t('reading.cardCount', { count: note.cardCount })} />}
        hasChildren={note.cards.length > 0 || note.sections.length > 0}
        onActivate={() => openNote(note)}
      >
        {note.sections.map((section) => renderSection(section, level + 1))}
        {note.cards.map((ref, index) => renderCard(ref, `note:${note.id}:card:${index}`, level + 1))}
      </TreeItem>
    )
  }

  function renderSubject(subject: SubjectTreeSubject, level: number): ReactNode {
    const folderId = `orphans:${subject.subject}`
    return (
      <TreeItem
        key={`subject:${subject.subject}`}
        id={`subject:${subject.subject}`}
        level={level}
        label={subject.subject}
        icon={BookOpen}
        hasChildren
      >
        {subject.notes.map((note) => renderNote(note, level + 1))}
        {subject.orphanCards.length > 0 && (
          <TreeItem
            id={folderId}
            level={level + 1}
            label={t('home.tree.ungroupedCards')}
            icon={Inbox}
            trailing={
              <TreeCount text={t('reading.cardCount', { count: subject.orphanCards.length })} />
            }
            hasChildren
          >
            {subject.orphanCards.map((ref, index) =>
              renderCard(ref, `${folderId}:${index}`, level + 2),
            )}
          </TreeItem>
        )}
        <SubjectQuestions
          subject={subject.subject}
          examSets={examsBySubject.get(subject.subject) ?? []}
          level={level + 1}
        />
      </TreeItem>
    )
  }

  function renderFolder(folder: SubjectTreeFolder, level: number): ReactNode {
    return (
      <TreeItem
        key={`folder:${folder.id}`}
        id={`folder:${folder.id}`}
        level={level}
        label={folder.name}
        icon={Folder}
        hasChildren
      >
        {folder.children.map((child) => renderFolder(child, level + 1))}
        {folder.subjects.map((subject) => renderSubject(subject, level + 1))}
      </TreeItem>
    )
  }

  const loading =
    notesQuery.isLoading || cardsQuery.isLoading || subjectGroupsQuery.isLoading
  const contentError = notesQuery.isError || cardsQuery.isError
  const hasSearch = searchInput.trim().length > 0

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {/* Right Sidebar: Nested Subject Groups Tree */}
      <RightSidebarSlot>
        <div className="rf-pane-scroll flex-1 space-y-6 overflow-y-auto p-3">
          <MySidebarTree />
          <section aria-labelledby="side-public-heading" className="space-y-1">
            <h2 id="side-public-heading" className="px-1 text-xs font-semibold text-ink-muted">
              {t('library.publicHeading')}
            </h2>
            <SubjectGroupTree
              groups={subjectGroups}
              availableSubjects={subjects}
              selectedGroupId={selectedGroupId}
              onSelectGroup={setSelectedGroupId}
              onReviewGroup={(group) => void quickStart('daily_due', group)}
              showManageLink={canManageGroups}
            />
          </section>
        </div>
      </RightSidebarSlot>

      <div className="rf-pane-scroll flex-1 overflow-x-hidden overflow-y-auto">
        <div>
          <header className="space-y-4 border-b border-border px-4 py-6 sm:px-6 lg:px-8">
            <div className="max-w-[65ch]">
              <h1 className="text-2xl font-semibold tracking-tight text-ink">
                {activeGroup ? activeGroup.name : t('reading.dailyDueBannerTitle')}
              </h1>
              <p className="mt-1.5 text-sm text-ink-muted">
                {activeGroup
                  ? selectedSubjects && selectedSubjects.length > 0
                    ? t('workspace.groups.selectedGroupSummary', {
                        count: selectedSubjects.length,
                        subjects: selectedSubjects.join(t('common.listSeparator')),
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

          <div className="max-w-xl space-y-3">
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

            {!hasSearch && activeGroup && (
              <div className="flex flex-wrap items-center gap-1.5">
                <PillToggle
                  pressed
                  onClick={() => setSelectedGroupId(null)}
                  aria-label={t('workspace.groups.clearNamed', { name: activeGroup.name })}
                >
                  {activeGroup.name}
                  <X className="h-3.5 w-3.5" aria-hidden="true" />
                </PillToggle>
              </div>
            )}
          </div>
          </header>

          {hasSearch ? (
            <section
              className="space-y-3 px-4 py-6 sm:px-6 lg:px-8"
              aria-live="polite"
              aria-labelledby="home-search-results-heading"
            >
              <h2 id="home-search-results-heading" className="text-base font-semibold text-ink">
                {t('reading.searchResultsHeading')}
              </h2>

              {searchQuery.isFetching && searchResults.length === 0 ? (
                <ListSkeleton label={t('common.loading')} />
              ) : searchQuery.isError ? (
                <Notice
                  tone="bad"
                  action={
                    <button
                      type="button"
                      onClick={() => void searchQuery.refetch()}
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
                    const target = searchHitTarget(hit)
                    return (
                      <li key={target.tabId}>
                        <button
                          type="button"
                          onClick={() =>
                            openTab({
                              id: target.tabId,
                              kind: target.kind,
                              path: target.path,
                              ...(target.title ? { entityTitle: target.title } : { titleKey: target.untitledKey }),
                            })
                          }
                          className="rf-row"
                        >
                          <span className="line-clamp-2 min-w-0 font-medium text-ink">
                            {target.title ?? t(target.untitledKey)}
                          </span>
                          <Pill tone={target.kind === 'note' ? 'accent' : 'info'}>
                            {t(target.labelKey)}
                          </Pill>
                        </button>
                      </li>
                    )
                  })}
                </ul>
              )}
            </section>
          ) : (
            <div className="grid lg:grid-cols-2">
              <div className="min-w-0 border-b border-border px-4 py-6 sm:px-6 lg:border-r lg:border-b-0 lg:px-8">
                <MyLibrarySection />
              </div>
              <div className="min-w-0 space-y-3 px-4 py-6 sm:px-6 lg:px-8">
                <div className="flex flex-wrap items-end justify-between gap-x-4 gap-y-1 border-b border-border pb-3">
                  <div className="min-w-0">
                    <h2 id="reading-tree-heading" className="text-lg font-semibold text-ink">
                      {t('library.publicHeading')}
                    </h2>
                    <p className="text-sm text-ink-muted">{t('library.publicHint')}</p>
                  </div>
                </div>
                {loading ? (
                  <ListSkeleton label={t('common.loading')} />
                ) : contentError ? (
                  <Notice
                    tone="bad"
                    action={
                      <button
                        type="button"
                        onClick={() => {
                          void notesQuery.refetch()
                          void cardsQuery.refetch()
                        }}
                        className="rf-btn rf-btn-quiet"
                      >
                        {t('common.retry')}
                      </button>
                    }
                  >
                    {t('home.tree.failed')}
                  </Notice>
                ) : model.isEmpty ? (
                  <EmptyState>{t('home.tree.empty')}</EmptyState>
                ) : (
                  <section aria-labelledby="reading-tree-heading">
                    <SubjectTree
                      label={t('home.tree.label')}
                      storageKey={SUBJECT_TREE_STORAGE_KEY}
                      defaultExpandedIds={defaultExpandedIds}
                    >
                      {model.folders.map((folder) => renderFolder(folder, 1))}
                      {model.ungrouped.length > 0 && (
                        <TreeItem
                          id="ungrouped:subjects"
                          level={1}
                          label={t('home.tree.ungrouped')}
                          icon={Inbox}
                          hasChildren
                        >
                          {model.ungrouped.map((subject) => renderSubject(subject, 2))}
                        </TreeItem>
                      )}
                    </SubjectTree>
                  </section>
                )}
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  )
}

function TreeCount({ text }: { text: string }) {
  return (
    <span className="rf-pill shrink-0 tabular-nums">
      <span className="rf-pill-count">{text}</span>
    </span>
  )
}

function SubjectQuestions({
  subject,
  examSets,
  level,
}: {
  subject: string
  examSets: ExamSet[]
  level: number
}) {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const questionsQuery = useQuestionsBySubject(subject)
  const questions = useMemo(() => questionsQuery.data ?? [], [questionsQuery.data])
  const questionsById = useMemo(
    () => new Map(questions.map((question) => [question.id, question])),
    [questions],
  )
  const examTree = useMemo(() => buildSubjectExamTree(examSets, questions), [examSets, questions])
  const examsById = useMemo(() => new Map(examSets.map((exam) => [exam.id, exam])), [examSets])

  if (questionsQuery.isLoading) {
    return <TreeNotice level={level}>{t('common.loading')}</TreeNotice>
  }
  if (questionsQuery.isError) {
    return (
      <TreeNotice
        level={level}
        tone="bad"
        action={
          <button
            type="button"
            onClick={() => void questionsQuery.refetch()}
            className="rf-btn rf-btn-quiet rf-btn-sm"
          >
            {t('common.retry')}
          </button>
        }
      >
        {t('home.tree.questionsFailed')}
      </TreeNotice>
    )
  }
  if (examTree.branches.length === 0 && examTree.looseQuestionIds.length === 0) return null

  return (
    <>
      {examTree.branches.map((branch) => {
        const exam = examsById.get(branch.examSetId)
        if (!exam) return null
        return (
          <TreeItem
            key={exam.id}
            id={`exam:${exam.id}`}
            level={level}
            label={exam.title}
            icon={ClipboardList}
            secondary={exam.exam_year === null ? null : String(exam.exam_year)}
            trailing={
              <TreeCount
                text={t('questionPages.group.questionCount', { count: branch.questionCount })}
              />
            }
            hasChildren={branch.questionCount > 0}
            onActivate={() =>
              openTab({
                id: `examSet:${exam.id}`,
                kind: 'examSet',
                path: `/exam-sets/${encodeURIComponent(exam.id)}`,
                title: exam.title,
              })
            }
          >
            <ExamQuestions
              exam={exam}
              branch={branch}
              questionsById={questionsById}
              level={level + 1}
            />
          </TreeItem>
        )
      })}

      {examTree.looseQuestionIds.length > 0 && (
        <TreeItem
          id={`loose-questions:${subject}`}
          level={level}
          label={t('home.tree.ungroupedQuestions')}
          icon={Inbox}
          trailing={
            <TreeCount
              text={t('questionPages.group.questionCount', {
                count: examTree.looseQuestionIds.length,
              })}
            />
          }
          hasChildren
        >
          {examTree.looseQuestionIds.map((id) => {
            const question = questionsById.get(id)
            return question ? (
              <QuestionItem key={question.id} question={question} level={level + 1} />
            ) : null
          })}
        </TreeItem>
      )}
    </>
  )
}

/** Groups and loose questions of one exam, read only when the exam is open. */
function ExamQuestions({
  exam,
  branch,
  questionsById,
  level,
}: {
  exam: ExamSet
  branch: SubjectExamBranch
  questionsById: Map<string, QuestionCard>
  level: number
}) {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const groupsQuery = useQuestionGroups(exam.id)

  const rows = useMemo(() => {
    const groups = groupsQuery.data ?? []
    const titles = new Map(groups.map((group) => [group.id, group.title]))
    const list = branch.groups.map((group) => ({
      id: group.groupId,
      title: titles.get(group.groupId) ?? null,
      questionIds: group.questionIds,
    }))
    // Groups with no questions yet still get a row, so the exam list stays complete.
    const listed = new Set(list.map((row) => row.id))
    for (const group of groups) {
      if (!listed.has(group.id)) list.push({ id: group.id, title: group.title, questionIds: [] })
    }
    return list
  }, [branch, groupsQuery.data])

  return (
    <>
      {groupsQuery.isLoading && <TreeNotice level={level}>{t('common.loading')}</TreeNotice>}

      {rows.map((row) => (
        <TreeItem
          key={row.id}
          id={`qgroup:${row.id}`}
          level={level}
          label={row.title ?? t('questionPages.group.untitled')}
          icon={ListOrdered}
          trailing={
            <TreeCount
              text={t('questionPages.group.questionCount', { count: row.questionIds.length })}
            />
          }
          hasChildren={row.questionIds.length > 0}
          onActivate={() =>
            openTab({
              id: `questionGroup:${row.id}`,
              kind: 'questionGroup',
              path: `/question-groups/${encodeURIComponent(row.id)}`,
              ...(row.title ? { entityTitle: row.title } : { titleKey: 'questionPages.group.untitled' }),
            })
          }
        >
          {row.questionIds.map((id) => {
            const question = questionsById.get(id)
            return question ? (
              <QuestionItem key={question.id} question={question} level={level + 1} />
            ) : null
          })}
        </TreeItem>
      ))}

      {branch.looseQuestionIds.map((id) => {
        const question = questionsById.get(id)
        return question ? (
          <QuestionItem key={question.id} question={question} level={level} />
        ) : null
      })}
    </>
  )
}

function QuestionItem({ question, level }: { question: QuestionCard; level: number }) {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const title = questionTitle(question)
  return (
    <TreeItem
      id={`question:${question.id}`}
      level={level}
      label={title}
      icon={CircleHelp}
      secondary={
        question.question_no === null
          ? null
          : t('workspace.sidebar.questionNumber', { no: question.question_no })
      }
      onActivate={() =>
        openTab({
          id: `question:${question.id}`,
          kind: 'question',
          path: `/questions/${encodeURIComponent(question.id)}`,
          title,
        })
      }
    />
  )
}
