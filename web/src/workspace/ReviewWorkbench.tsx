import { List } from 'lucide-react'
import { useMemo, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { RightSidebarSlot } from './WorkspaceContext.tsx'
import { useWorkspace } from './workspaceContextValue.ts'
import { groupWorkbenchEntries, type WorkbenchEntry, type WorkbenchGroup } from './workbenchModel.ts'

const GROUPS: WorkbenchGroup[] = ['cards', 'questions']

export function ReviewWorkbench({
  entries,
  activeKey,
  onSelect,
  heading,
  description,
  actions,
  children,
}: {
  entries: WorkbenchEntry[]
  activeKey: string | null
  onSelect: (entry: WorkbenchEntry) => void
  heading: ReactNode
  description?: ReactNode
  actions?: ReactNode
  children: ReactNode
}) {
  const { t } = useTranslation()
  const { setMobileRightOpen } = useWorkspace()
  const groups = useMemo(() => groupWorkbenchEntries(entries), [entries])
  const [tab, setTab] = useState<WorkbenchGroup>('cards')

  const activeEntry = entries.find((entry) => entry.key === activeKey)
  const selectedTab = activeEntry?.group ?? tab

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <RightSidebarSlot>
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="shrink-0 space-y-3 px-3 pt-4 pb-2">
            <div className="flex items-baseline justify-between gap-2">
              <h2 className="text-sm font-semibold text-ink">{t('workspace.workbench.list')}</h2>
            </div>
            <div className="rf-segments" role="group" aria-label={t('workspace.workbench.list')}>
              {GROUPS.map((group) => (
                <button
                  key={group}
                  type="button"
                  aria-pressed={selectedTab === group}
                  onClick={() => setTab(group)}
                >
                  <span>{t(`workspace.workbench.${group}`)}</span>
                  <span className="text-ink-muted tabular-nums">{groups[group].length}</span>
                </button>
              ))}
            </div>
          </div>

          <nav
            className="rf-pane-scroll flex-1 space-y-1 overflow-y-auto px-3 pb-6"
            aria-label={t('workspace.workbench.list')}
          >
            {groups[selectedTab].length === 0 ? (
              <p className="px-2 py-6 text-center text-sm text-ink-muted">
                {t('workspace.workbench.empty')}
              </p>
            ) : (
              groups[selectedTab].map((entry) => (
                <button
                  key={entry.key}
                  type="button"
                  onClick={() => onSelect(entry)}
                  aria-current={entry.key === activeKey ? 'true' : undefined}
                  className={`w-full min-h-11 rounded-lg px-3 py-2 text-left transition-colors ${
                    entry.key === activeKey
                      ? 'bg-accent-soft text-accent'
                      : 'text-ink hover:bg-subtle'
                  }`}
                >
                  <span className="block truncate text-sm font-medium">{entry.title}</span>
                  {entry.subtitle && (
                    <span className="block truncate text-xs text-ink-muted">{entry.subtitle}</span>
                  )}
                </button>
              ))
            )}
          </nav>
        </div>
      </RightSidebarSlot>

      <div className="rf-pane-scroll flex-1 overflow-y-auto">
        <div className="rf-page mx-auto max-w-4xl space-y-5">
          <header className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0 flex-1 space-y-1">
              <h1 className="text-xl font-semibold tracking-tight text-ink">{heading}</h1>
              {description && <div className="text-sm text-ink-muted">{description}</div>}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <button
                type="button"
                onClick={() => setMobileRightOpen(true)}
                aria-label={t('workspace.workbench.openList')}
                className="rf-btn rf-btn-quiet rf-btn-sm lg:hidden"
              >
                <List className="h-4 w-4" />
              </button>
              {actions}
            </div>
          </header>
          {children}
        </div>
      </div>
    </div>
  )
}
