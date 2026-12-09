import { BookOpen, FileText, Folder, Inbox, Layers, ListChecks, ClipboardList } from 'lucide-react'
import { useMemo, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { useLibraryTree } from '../api/hooks/useLibrary'
import type { LibraryEntry, LibraryTree } from '../api/types'
import { SubjectTree, TreeItem, TreeNotice } from '../components/SubjectTree'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { entityPath, entityTabKind } from './entityRoutes'
import { buildMineTree, type MineFolder, type MineSubject } from './libraryModel'

const EMPTY_TREE: LibraryTree = { folders: [], entries: [] }
const ICONS = {
  note: FileText,
  knowledge_card: Layers,
  exam_set: ClipboardList,
  question_card: ListChecks,
  question_group: ListChecks,
} as const

/** A read-only outline of "Mine" for the side panel; creating happens on the page. */
export function MySidebarTree() {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const treeQuery = useLibraryTree()
  const model = useMemo(() => buildMineTree(treeQuery.data?.mine ?? EMPTY_TREE), [treeQuery.data])

  function entry(item: LibraryEntry, level: number): ReactNode {
    return (
      <TreeItem
        key={`side:${item.kind}:${item.id}`}
        id={`side:${item.kind}:${item.id}`}
        level={level}
        label={item.title || t('reading.missingTitle')}
        icon={ICONS[item.kind]}
        onActivate={() =>
          openTab({
            id: `${entityTabKind(item.kind)}:${item.id}`,
            kind: entityTabKind(item.kind),
            path: entityPath(item.kind, item.id),
            ...(item.title ? { entityTitle: item.title } : { titleKey: 'reading.missingTitle' }),
          })
        }
      />
    )
  }

  function subject(node: MineSubject, level: number, scope: string): ReactNode {
    const items = [
      ...node.notes,
      ...node.cards,
      ...node.exams.map((exam) => exam.exam),
      ...node.questions,
    ]
    return (
      <TreeItem
        key={`side-subject:${scope}:${node.name}`}
        id={`side-subject:${scope}:${node.name}`}
        level={level}
        label={node.name}
        icon={BookOpen}
        hasChildren={items.length > 0}
      >
        {items.map((item) => entry(item, level + 1))}
      </TreeItem>
    )
  }

  function folder(node: MineFolder, level: number): ReactNode {
    return (
      <TreeItem
        key={`side-folder:${node.folder.id}`}
        id={`side-folder:${node.folder.id}`}
        level={level}
        label={node.folder.name}
        icon={Folder}
        hasChildren={node.children.length > 0 || node.subjects.length > 0}
      >
        {node.children.map((child) => folder(child, level + 1))}
        {node.subjects.map((item) => subject(item, level + 1, node.folder.id))}
      </TreeItem>
    )
  }

  return (
    <section aria-labelledby="side-mine-heading" className="space-y-1">
      <h2 id="side-mine-heading" className="px-1 text-xs font-semibold text-ink-muted">
        {t('library.mineHeading')}
      </h2>
      {treeQuery.isLoading ? null : model.isEmpty ? (
        <TreeNotice level={1}>{t('library.mineHint')}</TreeNotice>
      ) : (
        <SubjectTree label={t('library.treeLabel')} storageKey="reinforce:side-mine-tree:v1">
          {model.folders.map((node) => folder(node, 1))}
          {model.ungrouped.length > 0 && (
            <TreeItem id="side:ungrouped" level={1} label={t('library.ungrouped')} icon={Inbox} hasChildren>
              {model.ungrouped.map((item) => subject(item, 2, 'root'))}
            </TreeItem>
          )}
        </SubjectTree>
      )}
    </section>
  )
}
