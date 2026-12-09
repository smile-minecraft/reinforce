import {
  BookOpen,
  ClipboardList,
  FileText,
  Folder,
  FolderPlus,
  Inbox,
  Layers,
  ListChecks,
  MoreHorizontal,
  Pencil,
  Play,
  Plus,
  Trash2,
} from 'lucide-react'
import { useMemo, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { ApiError } from '../api/client'
import { useDeleteLibraryFolder, useLibraryTree } from '../api/hooks/useLibrary'
import { useCreateSession } from '../api/hooks/useStudySession'
import type { LibraryEntry, LibraryTree } from '../api/types'
import { Notice } from '../components/Notice'
import { SubjectTree, TreeItem, TreeNotice } from '../components/SubjectTree'
import { saveSessionConfig } from '../study/sessionConfig'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { ActionMenu, type ActionMenuItem } from './ActionMenu'
import { CreateDialog, type CreateIntent } from './CreateDialog'
import { entityPath, entityTabKind } from './entityRoutes'
import { buildMineTree, mineFolderIds, type MineFolder, type MineSubject } from './libraryModel'

const MINE_TREE_STORAGE_KEY = 'reinforce:mine-tree:v1'
const EMPTY_TREE: LibraryTree = { folders: [], entries: [] }

const KIND_ICONS = {
  note: FileText,
  knowledge_card: Layers,
  exam_set: ClipboardList,
  question_card: ListChecks,
  question_group: ListChecks,
} as const

/**
 * "Mine": the signed-in account's private folders, subjects and content. Every
 * account has it, including a brand-new one, which sees a guide instead.
 */
export function MyLibrarySection({ headingLevel = 2 }: { headingLevel?: 2 | 3 }) {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const treeQuery = useLibraryTree()
  const deleteFolder = useDeleteLibraryFolder()
  const createSession = useCreateSession()
  const [intent, setIntent] = useState<CreateIntent | null>(null)
  const [error, setError] = useState<string | null>(null)

  const mine = treeQuery.data?.mine ?? EMPTY_TREE
  const model = useMemo(() => buildMineTree(mine), [mine])
  // A first visit opens every folder and subject, so new content is in view.
  const defaultExpandedIds = useMemo(() => {
    const ids = mineFolderIds(model.folders).map((id) => `mine-folder:${id}`)
    function subjectIds(nodes: MineFolder[]): string[] {
      return nodes.flatMap((node) => [
        ...node.subjects.map((subject) => `mine-subject:${node.folder.id}:${subject.name}`),
        ...subjectIds(node.children),
      ])
    }
    ids.push(...subjectIds(model.folders))
    if (model.ungrouped.length > 0) {
      ids.push('mine:ungrouped', ...model.ungrouped.map((s) => `mine-subject:root:${s.name}`))
    }
    return ids
  }, [model.folders, model.ungrouped])
  const Heading = headingLevel === 2 ? 'h2' : 'h3'

  function contentItems(base: Omit<CreateIntent, 'kind'>): ActionMenuItem[] {
    return (['note', 'knowledge_card', 'question_card', 'exam_set'] as const).map((kind) => {
      const Icon = KIND_ICONS[kind]
      return {
        id: kind,
        label: t(`library.create.heading.${kind}`),
        icon: <Icon className="h-4 w-4 text-ink-muted" />,
        onSelect: () => setIntent({ ...base, kind }),
      }
    })
  }

  function openEntry(entry: LibraryEntry) {
    openTab({
      id: `${entityTabKind(entry.kind)}:${entry.id}`,
      kind: entityTabKind(entry.kind),
      path: entityPath(entry.kind, entry.id),
      title: entry.title || t('reading.missingTitle'),
    })
  }

  async function practice(subject: MineSubject) {
    setError(null)
    try {
      const res = await createSession.mutateAsync({
        mode: 'topic_drill',
        question_ids: subject.questionIds,
      })
      if (res.question_count === 0) {
        setError(t('study.options.emptySessionError'))
        return
      }
      const cfg = { mode: 'topic_drill' as const, secondsPerQuestion: null, totalTimeSecs: null }
      saveSessionConfig(res.session_id, cfg)
      openTab({
        id: `session:${res.session_id}`,
        kind: 'session',
        path: `/study/session/${encodeURIComponent(res.session_id)}`,
        navState: cfg,
        title: t('workspace.tabs.reviewWithTitle', { title: subject.name }),
      })
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : t('common.errorGeneric'))
    }
  }

  async function removeFolder(node: MineFolder) {
    if (!window.confirm(t('library.deleteFolderConfirm', { name: node.folder.name }))) return
    setError(null)
    try {
      await deleteFolder.mutateAsync(node.folder.id)
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : t('common.errorGeneric'))
    }
  }

  function renderEntry(entry: LibraryEntry, level: number): ReactNode {
    return (
      <TreeItem
        key={`mine:${entry.kind}:${entry.id}`}
        id={`mine:${entry.kind}:${entry.id}`}
        level={level}
        label={entry.title || t('reading.missingTitle')}
        icon={KIND_ICONS[entry.kind]}
        muted={!entry.title}
        onActivate={() => openEntry(entry)}
      />
    )
  }

  function renderSubject(subject: MineSubject, level: number, folderId: string | null): ReactNode {
    const id = `mine-subject:${folderId ?? 'root'}:${subject.name}`
    const empty =
      subject.notes.length + subject.cards.length + subject.exams.length + subject.questions.length ===
      0
    return (
      <TreeItem
        key={id}
        id={id}
        level={level}
        label={subject.name}
        icon={BookOpen}
        hasChildren
        actions={
          <>
            {subject.questionIds.length > 0 && (
              <button
                type="button"
                onClick={() => void practice(subject)}
                disabled={createSession.isPending}
                aria-label={t('library.practiceNamed', { name: subject.name })}
                title={t('library.practiceNamed', { name: subject.name })}
                className="rf-icon-btn h-11 w-11 shrink-0"
              >
                <Play className="h-4 w-4" />
              </button>
            )}
            <ActionMenu
              label={t('library.addHere', { name: subject.name })}
              trigger={<Plus className="h-4 w-4" />}
              items={contentItems({ folderId, subject: subject.name })}
            />
          </>
        }
      >
        {empty && <TreeNotice level={level + 1}>{t('library.emptySubject')}</TreeNotice>}
        {subject.notes.map((entry) => renderEntry(entry, level + 1))}
        {subject.cards.map((entry) => renderEntry(entry, level + 1))}
        {subject.exams.map(({ exam, questions }) => (
          <TreeItem
            key={`mine:exam:${exam.id}`}
            id={`mine:exam:${exam.id}`}
            level={level + 1}
            label={exam.title}
            icon={ClipboardList}
            trailing={
              <span className="rf-pill shrink-0 tabular-nums">
                <span className="rf-pill-count">
                  {t('library.questionCount', { count: questions.length })}
                </span>
              </span>
            }
            hasChildren={questions.length > 0}
            onActivate={() => openEntry(exam)}
          >
            {questions.map((entry) => renderEntry(entry, level + 2))}
          </TreeItem>
        ))}
        {subject.questions.map((entry) => renderEntry(entry, level + 1))}
      </TreeItem>
    )
  }

  function renderFolder(node: MineFolder, level: number): ReactNode {
    const id = `mine-folder:${node.folder.id}`
    const empty = node.children.length === 0 && node.subjects.length === 0
    return (
      <TreeItem
        key={id}
        id={id}
        level={level}
        label={node.folder.name}
        icon={Folder}
        hasChildren
        actions={
          <ActionMenu
            label={t('library.folderActions', { name: node.folder.name })}
            trigger={<MoreHorizontal className="h-4 w-4" />}
            items={[
              ...contentItems({ folderId: node.folder.id }),
              {
                id: 'subject',
                label: t('library.create.heading.subject'),
                icon: <BookOpen className="h-4 w-4 text-ink-muted" />,
                onSelect: () => setIntent({ kind: 'subject', folderId: node.folder.id }),
              },
              {
                id: 'folder',
                label: t('library.create.heading.folder'),
                icon: <FolderPlus className="h-4 w-4 text-ink-muted" />,
                onSelect: () => setIntent({ kind: 'folder', folderId: node.folder.id }),
              },
              {
                id: 'rename',
                label: t('library.rename'),
                icon: <Pencil className="h-4 w-4 text-ink-muted" />,
                onSelect: () => setIntent({ kind: 'renameFolder', folderId: node.folder.id }),
              },
              {
                id: 'delete',
                label: t('library.delete'),
                icon: <Trash2 className="h-4 w-4" />,
                tone: 'bad',
                onSelect: () => void removeFolder(node),
              },
            ]}
          />
        }
      >
        {empty && <TreeNotice level={level + 1}>{t('library.emptyFolder')}</TreeNotice>}
        {node.children.map((child) => renderFolder(child, level + 1))}
        {node.subjects.map((subject) => renderSubject(subject, level + 1, node.folder.id))}
      </TreeItem>
    )
  }

  const rootItems: ActionMenuItem[] = [
    ...contentItems({}),
    {
      id: 'folder',
      label: t('library.create.heading.folder'),
      icon: <FolderPlus className="h-4 w-4 text-ink-muted" />,
      onSelect: () => setIntent({ kind: 'folder' }),
    },
  ]

  return (
    <section aria-labelledby="mine-heading" className="space-y-3">
      <div className="flex flex-wrap items-end justify-between gap-x-4 gap-y-1 border-b border-border pb-3">
        <div className="min-w-0">
          <Heading id="mine-heading" className="text-lg font-semibold text-ink">
            {t('library.mineHeading')}
          </Heading>
          <p className="text-sm text-ink-muted">{t('library.mineHint')}</p>
        </div>
        {!model.isEmpty && (
          <ActionMenu
            label={t('library.newMenu')}
            trigger={
              <>
                <Plus className="h-4 w-4" />
                {t('library.new')}
              </>
            }
            triggerClassName="rf-btn rf-btn-quiet rf-btn-sm"
            items={rootItems}
          />
        )}
      </div>

      {error && <Notice tone="warn">{error}</Notice>}

      {treeQuery.isLoading ? (
        <p className="text-sm text-ink-muted">{t('common.loading')}</p>
      ) : treeQuery.isError ? (
        <Notice
          tone="bad"
          action={
            <button type="button" onClick={() => void treeQuery.refetch()} className="rf-btn rf-btn-quiet">
              {t('common.retry')}
            </button>
          }
        >
          {t('library.failed')}
        </Notice>
      ) : model.isEmpty ? (
        <div className="rf-mine-empty space-y-4 py-5">
          <div className="space-y-1.5">
            <p className="text-base font-semibold text-ink">{t('library.empty.title')}</p>
            <p className="max-w-[60ch] text-sm text-ink-muted">{t('library.empty.body')}</p>
          </div>
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              onClick={() => setIntent({ kind: 'note' })}
              className="rf-btn rf-btn-primary"
            >
              <FileText className="h-4 w-4" />
              {t('library.empty.firstNote')}
            </button>
            <button
              type="button"
              onClick={() => setIntent({ kind: 'question_card' })}
              className="rf-btn rf-btn-quiet"
            >
              <ListChecks className="h-4 w-4" />
              {t('library.empty.firstQuestion')}
            </button>
            <button
              type="button"
              onClick={() => setIntent({ kind: 'folder' })}
              className="rf-btn rf-btn-quiet"
            >
              <FolderPlus className="h-4 w-4" />
              {t('library.empty.folder')}
            </button>
          </div>
        </div>
      ) : (
        <SubjectTree
          label={t('library.treeLabel')}
          storageKey={MINE_TREE_STORAGE_KEY}
          defaultExpandedIds={defaultExpandedIds}
        >
          {model.folders.map((node) => renderFolder(node, 1))}
          {model.ungrouped.length > 0 && (
            <TreeItem
              id="mine:ungrouped"
              level={1}
              label={t('library.ungrouped')}
              icon={Inbox}
              hasChildren
            >
              {model.ungrouped.map((subject) => renderSubject(subject, 2, null))}
            </TreeItem>
          )}
        </SubjectTree>
      )}

      {intent && <CreateDialog intent={intent} mine={mine} onClose={() => setIntent(null)} />}
    </section>
  )
}
