import {
  Activity,
  Bot,
  BookOpen,
  CircleHelp,
  ClipboardCheck,
  ClipboardList,
  FileOutput,
  FileText,
  GraduationCap,
  Home,
  Layers,
  ListOrdered,
  PanelLeft,
  PanelRight,
  Send,
  Settings,
  ShieldCheck,
  Globe,
  User,
  X,
} from 'lucide-react'
import {
  lazy,
  Suspense,
  useEffect,
  useRef,
  useState,
  type ComponentType,
  type PointerEvent as ReactPointerEvent,
} from 'react'
import { useTranslation } from 'react-i18next'
import { Link, Navigate, Outlet, useLocation } from 'react-router'
import { isMockMode } from '../api/client'
import { useAuthSession, useAuthStatus, useMeta } from '../api/hooks/useAuth'
import { deriveManageAccess, resolveUnauthenticatedRoute } from '../lib/authLogic'
import { useSiteName } from '../lib/useSiteName'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { documentTitleFor, type WorkspaceTabKind } from '../workspace/workspaceLogic'

// Loaded only in mock mode, so the mock accounts never reach a production bundle.
const MockPersonaSwitcher = lazy(() => import('./MockPersonaSwitcher'))

function tabIcon(kind: WorkspaceTabKind): ComponentType<{ className?: string }> {
  switch (kind) {
    case 'home':
      return Home
    case 'note':
      return FileText
    case 'card':
      return Layers
    case 'question':
      return CircleHelp
    case 'questionGroup':
      return ListOrdered
    case 'examSet':
      return ClipboardList
    case 'study':
    case 'session':
      return GraduationCap
    case 'analytics':
      return Activity
    case 'triage':
      return ClipboardCheck
    case 'requests':
      return Send
    case 'export':
      return FileOutput
    case 'agents':
      return Bot
    case 'access':
      return ShieldCheck
    case 'site':
      return Globe
    case 'settings':
      return Settings
    case 'login':
      return User
  }
}

interface NavItem {
  id: string
  kind: WorkspaceTabKind
  path: string
  label: string
  icon: ComponentType<{ className?: string }>
  match: (pathname: string) => boolean
}

interface NavGroup {
  id: string
  label: string
  items: NavItem[]
}

export function AppShell() {
  const { t } = useTranslation()
  const { data: authStatus } = useAuthStatus()
  const { data: meta } = useMeta()
  const siteName = useSiteName()
  const { data: session } = useAuthSession(Boolean(authStatus?.authenticated))
  const manage = deriveManageAccess(authStatus, session?.caps)
  // Anyone who can own private content can send it for review.
  const signedIn = Boolean(authStatus && (authStatus.auth_mode !== 'invite' || authStatus.authenticated))
  const location = useLocation()
  const mockActive = isMockMode()

  const {
    tabs,
    activeTabId,
    openTab,
    activateTab,
    closeTab,
    leftOpen,
    rightOpen,
    leftWidth,
    rightWidth,
    setLeftOpen,
    setRightOpen,
    setLeftWidth,
    setRightWidth,
    mobileLeftOpen,
    mobileRightOpen,
    setMobileLeftOpen,
    setMobileRightOpen,
    displayName,
    setRightPortalNode,
    setMobileRightPortalNode,
    hasCustomRightSidebar,
  } = useWorkspace()

  const [draggingSide, setDraggingSide] = useState<'left' | 'right' | null>(null)
  const dragStartRef = useRef<{ x: number; initialWidth: number }>({ x: 0, initialWidth: 224 })

  const activeTabRef = useRef<HTMLLIElement | null>(null)
  useEffect(() => {
    activeTabRef.current?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [activeTabId, tabs.length, hasCustomRightSidebar])

  // Keep the browser tab in sync with the active workspace tab. The shell only
  // renders inside the workspace, so standalone routes keep the static title.
  useEffect(() => {
    const active = tabs.find((tab) => tab.id === activeTabId)
    document.title = documentTitleFor(active?.title ?? '', siteName)
  }, [tabs, activeTabId, siteName])

  const showRight = rightOpen && hasCustomRightSidebar
  const drawerOpen = mobileLeftOpen || (mobileRightOpen && hasCustomRightSidebar)

  useEffect(() => {
    if (!drawerOpen) return
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      setMobileLeftOpen(false)
      setMobileRightOpen(false)
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [drawerOpen, setMobileLeftOpen, setMobileRightOpen])

  const needsSignIn = authStatus?.auth_mode === 'invite' && !authStatus.authenticated
  const routeDecision = resolveUnauthenticatedRoute({
    pathname: location.pathname,
    authMode: authStatus?.auth_mode,
    authenticated: authStatus?.authenticated,
    needsSetup: authStatus?.needs_owner_setup,
  })
  if (routeDecision.kind === 'redirect-login' || routeDecision.kind === 'redirect-setup') {
    return <Navigate to={routeDecision.to ?? '/login'} replace />
  }

  function startResize(side: 'left' | 'right', e: ReactPointerEvent<HTMLDivElement>) {
    e.preventDefault()
    e.currentTarget.setPointerCapture(e.pointerId)
    setDraggingSide(side)
    dragStartRef.current = {
      x: e.clientX,
      initialWidth: side === 'left' ? leftWidth : rightWidth,
    }
  }

  function moveResize(side: 'left' | 'right', e: ReactPointerEvent<HTMLDivElement>) {
    if (draggingSide !== side) return
    const dx = e.clientX - dragStartRef.current.x
    if (side === 'left') {
      setLeftWidth(dragStartRef.current.initialWidth + dx)
    } else {
      setRightWidth(dragStartRef.current.initialWidth - dx)
    }
  }

  function endResize(side: 'left' | 'right', e: ReactPointerEvent<HTMLDivElement>) {
    if (draggingSide !== side) return
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId)
    }
    setDraggingSide(null)
  }

  const navGroups: NavGroup[] = [
    {
      id: 'learn',
      label: t('nav.learnSection'),
      items: [
        {
          id: 'home',
          kind: 'home',
          path: '/',
          label: t('nav.reading'),
          icon: BookOpen,
          match: (p) => p === '/' || p.startsWith('/notes/') || p.startsWith('/cards/'),
        },
        {
          id: 'study',
          kind: 'study',
          path: '/study',
          label: t('nav.study'),
          icon: GraduationCap,
          match: (p) => p.startsWith('/study') || p === '/practical',
        },
        {
          id: 'analytics',
          kind: 'analytics',
          path: '/analytics',
          label: t('nav.analytics'),
          icon: Activity,
          match: (p) => p === '/analytics',
        },
        {
          id: 'export',
          kind: 'export',
          path: '/export',
          label: t('nav.export'),
          icon: FileOutput,
          match: (p) => p === '/export',
        },
      ],
    },
    {
      id: 'manage',
      label: t('nav.manageSection'),
      items: [
        signedIn && {
          id: 'requests',
          kind: 'requests' as const,
          path: '/requests',
          label: t('nav.requests'),
          icon: Send,
          match: (p: string) => p === '/requests',
        },
        manage.review && {
          id: 'triage',
          kind: 'triage' as const,
          path: '/triage',
          label: t('nav.triage'),
          icon: ClipboardCheck,
          match: (p: string) => p.startsWith('/triage'),
        },
        manage.agents && {
          id: 'agents',
          kind: 'agents' as const,
          path: '/manage/agents',
          label: t('nav.agents'),
          icon: Bot,
          match: (p: string) => p === '/manage/agents',
        },
        manage.access && {
          id: 'access',
          kind: 'access' as const,
          path: '/manage/access',
          label: t('nav.access'),
          icon: ShieldCheck,
          match: (p: string) => p === '/manage/access',
        },
        manage.site && {
          id: 'site',
          kind: 'site' as const,
          path: '/manage/site',
          label: t('nav.siteSettings'),
          icon: Globe,
          match: (p: string) => p === '/manage/site',
        },
      ].filter((item) => item !== false),
    },
  ]
  const settingsItem: NavItem = {
    id: 'settings',
    kind: 'settings',
    path: '/settings',
    label: t('nav.settings'),
    icon: Settings,
    match: (p) => p === '/settings',
  }

  function renderNavItem(item: NavItem, onNavigate?: () => void) {
    const Icon = item.icon
    const active = item.match(location.pathname)
    return (
      <button
        key={item.id}
        type="button"
        aria-current={active ? 'page' : undefined}
        onClick={() => {
          openTab({ id: item.id, kind: item.kind, path: item.path, title: item.label })
          onNavigate?.()
        }}
        className={`flex min-h-11 w-full items-center gap-2.5 px-3 text-left focus-visible:-outline-offset-2 text-sm lg:min-h-10 transition-colors ${
          active
            ? 'bg-accent-soft font-semibold text-accent'
            : 'font-medium text-ink-muted hover:bg-subtle hover:text-ink'
        }`}
      >
        <Icon className="h-4 w-4 shrink-0" />
        <span className="truncate">{item.label}</span>
      </button>
    )
  }

  function renderLeftNav(onNavigate?: () => void) {
    return (
      <nav className="flex flex-1 shrink-0 flex-col gap-6 py-4" aria-label={t('nav.label')}>
        {navGroups
          .filter((group) => group.items.length > 0)
          .map((group) => (
            <div key={group.id} role="group" aria-label={group.label}>
              <div className="px-3 pb-1.5 text-xs font-semibold text-ink-muted">{group.label}</div>
              {group.items.map((item) => renderNavItem(item, onNavigate))}
            </div>
          ))}

        <div className="mt-auto space-y-2 border-t border-border pt-2.5">
          {renderNavItem(settingsItem, onNavigate)}
          {mockActive && (
            <div className="bg-warn-soft px-3 py-1.5 text-xs font-medium text-warn">
              {t('app.mockActive')}
            </div>
          )}
          {mockActive && (
            <Suspense fallback={null}>
              <MockPersonaSwitcher />
            </Suspense>
          )}
        </div>
      </nav>
    )
  }

  return (
    <div className="flex h-dvh flex-col overflow-hidden bg-canvas text-ink">
      {/* Unified Three-Band Top Navigation Bar (Brand | Multi-Tab Bar | User Profile) */}
      <header className="flex h-13 shrink-0 items-stretch border-b border-border bg-surface">
        {/* Left Brand Cell */}
        <div
          className={`flex shrink-0 items-center justify-between gap-2 border-r border-border px-1 lg:px-3 ${
            leftOpen ? '' : 'lg:border-r-0'
          }`}
        >
          <div
            className="hidden items-center justify-between gap-2 lg:flex"
            style={{ width: leftOpen ? `${leftWidth - 24}px` : 'auto' }}
          >
            <button
              type="button"
              onClick={() =>
                openTab({ id: 'home', kind: 'home', path: '/', title: t('workspace.tabs.home') })
              }
              className="flex min-w-0 items-baseline gap-1.5 text-left"
            >
              <span className="text-base font-bold tracking-tight text-ink">{siteName}</span>
              {manage.showVersion && meta?.version && (
                <span className="font-mono text-xs text-ink-muted">{meta.version}</span>
              )}
            </button>
            <button
              type="button"
              onClick={() => setLeftOpen((v) => !v)}
              aria-label={t('workspace.sidebar.toggleLeft')}
              title={t('workspace.sidebar.toggleLeft')}
              className={`rf-icon-btn ${
                leftOpen
                  ? ''
                  : 'bg-accent-soft text-accent'
              }`}
            >
              <PanelLeft className="h-4 w-4" />
            </button>
          </div>

          {/* Mobile left drawer trigger */}
          <button
            type="button"
            onClick={() => setMobileLeftOpen(true)}
            aria-label={t('workspace.sidebar.toggleLeft')}
            className="rf-icon-btn lg:hidden"
          >
            <PanelLeft className="h-5 w-5" />
          </button>
        </div>

        {/* Open tabs */}
        <ul
          className="rf-tab-strip flex min-w-0 flex-1 items-stretch overflow-x-auto"
          aria-label={t('workspace.tabs.label')}
        >
          {tabs.map((tab) => {
            const Icon = tabIcon(tab.kind)
            const active = tab.id === activeTabId
            return (
              <li
                key={tab.id}
                ref={active ? activeTabRef : undefined}
                className={`flex h-full max-w-[220px] shrink-0 items-center text-sm transition-colors ${
                  active
                    ? 'bg-accent-soft font-semibold text-accent'
                    : 'text-ink-muted hover:bg-subtle hover:text-ink'
                }`}
              >
                <button
                  type="button"
                  aria-current={active ? 'page' : undefined}
                  onClick={() => activateTab(tab.id)}
                  className="flex h-full min-w-0 flex-1 items-center gap-2 pl-3 text-left"
                >
                  <Icon className="h-4 w-4 shrink-0" />
                  <span className="truncate">{tab.title}</span>
                </button>
                <button
                  type="button"
                  onClick={() => closeTab(tab.id)}
                  aria-label={`${t('workspace.tabs.closeTab')}: ${tab.title}`}
                  className="flex h-full w-10 shrink-0 items-center justify-center hover:text-ink lg:w-8"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </li>
            )
          })}
        </ul>

        {/* Right User Profile Cell */}
        <div
          className={`shrink-0 items-center justify-between gap-2 border-l border-border px-1 lg:flex lg:px-3 ${
            hasCustomRightSidebar ? 'flex' : 'hidden'
          } ${showRight ? '' : 'lg:border-l-0'}`}
        >
          <div
            className="hidden items-center justify-between gap-2 lg:flex"
            style={{ width: showRight ? `${rightWidth - 24}px` : 'auto' }}
          >
            {hasCustomRightSidebar && <button
              type="button"
              onClick={() => setRightOpen((v) => !v)}
              aria-label={t('workspace.sidebar.toggleRight')}
              title={t('workspace.sidebar.toggleRight')}
              className={`rf-icon-btn ${
                rightOpen
                  ? ''
                  : 'bg-accent-soft text-accent'
              }`}
            >
              <PanelRight className="h-4 w-4" />
            </button>}

            <button
              type="button"
              onClick={() =>
                openTab({
                  id: 'settings',
                  kind: 'settings',
                  path: '/settings',
                  title: t('workspace.tabs.settings'),
                })
              }
              className="ml-auto flex min-h-9 min-w-0 items-center gap-2 rounded-control px-1.5 hover:bg-subtle"
            >
              <span className="truncate text-sm font-medium text-ink">{displayName}</span>
              <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full border border-border bg-canvas text-ink-muted">
                <User className="h-3.5 w-3.5" />
              </span>
            </button>
          </div>

          {/* Mobile right drawer trigger */}
          {hasCustomRightSidebar && (
            <button
              type="button"
              onClick={() => setMobileRightOpen(true)}
              aria-label={t('workspace.sidebar.toggleRight')}
              className="rf-icon-btn lg:hidden"
            >
              <PanelRight className="h-5 w-5" />
            </button>
          )}
        </div>
      </header>

      {/* Invite Auth Notice Banner */}
      {needsSignIn && location.pathname !== '/login' && (
        <div className="shrink-0 border-b border-border bg-accent-soft px-4 py-2 text-sm text-ink">
          <div className="flex items-center justify-between gap-3">
            <span>{t('auth.subtitleInvite')}</span>
            <Link
              to="/login"
              className="rf-btn rf-btn-primary"
            >
              {t('nav.signIn')}
            </Link>
          </div>
        </div>
      )}

      {/* Three-Column Workbench Body */}
      <div className="flex min-h-0 flex-1 overflow-hidden">
        {/* Desktop Left Collapsible & Resizable Sidebar */}
        {leftOpen && (
          <>
            <aside
              style={{ width: `${leftWidth}px` }}
              className="rf-pane-scroll hidden shrink-0 flex-col overflow-y-auto bg-canvas lg:flex"
            >
              {renderLeftNav()}
            </aside>
            <div
              role="separator"
              aria-orientation="vertical"
              aria-label={t('workspace.sidebar.resizeLeft')}
              data-edge="start"
              data-dragging={draggingSide === 'left'}
              onPointerDown={(e) => startResize('left', e)}
              onPointerMove={(e) => moveResize('left', e)}
              onPointerUp={(e) => endResize('left', e)}
              onPointerCancel={(e) => endResize('left', e)}
              className="rf-resize-handle hidden lg:block"
            />
          </>
        )}

        {/* Center Main Content Frame (All primary views live here) */}
        <main className="relative flex min-w-0 flex-1 flex-col overflow-hidden bg-surface">
          <Outlet />
        </main>

        {/* Page context, only on pages that have some */}
        {showRight && (
          <>
            <div
              role="separator"
              aria-orientation="vertical"
              aria-label={t('workspace.sidebar.resizeRight')}
              data-edge="end"
              data-dragging={draggingSide === 'right'}
              onPointerDown={(e) => startResize('right', e)}
              onPointerMove={(e) => moveResize('right', e)}
              onPointerUp={(e) => endResize('right', e)}
              onPointerCancel={(e) => endResize('right', e)}
              className="rf-resize-handle hidden lg:block"
            />
            <aside
              style={{ width: `${rightWidth}px` }}
              className="hidden shrink-0 flex-col overflow-hidden bg-canvas lg:flex"
            >
              <div
                ref={setRightPortalNode}
                className="flex min-h-0 flex-1 flex-col overflow-hidden"
              />
            </aside>
          </>
        )}
      </div>

      {/* Mobile Left Drawer */}
      {mobileLeftOpen && (
        <div className="fixed inset-0 z-50 flex lg:hidden">
          <div className="rf-scrim fixed inset-0" onClick={() => setMobileLeftOpen(false)} />
          <aside
            role="dialog"
            aria-modal="true"
            aria-label={t('nav.label')}
            className="rf-drawer-left relative z-10 flex h-full w-72 max-w-[82vw] flex-col bg-surface shadow-xl"
          >
            <div className="flex h-13 items-center justify-between pr-1 pl-5">
              <span className="text-base font-bold tracking-tight text-ink">{siteName}</span>
              <button
                type="button"
                autoFocus
                onClick={() => setMobileLeftOpen(false)}
                aria-label={t('common.close')}
                className="rf-icon-btn"
              >
                <X className="h-5 w-5" />
              </button>
            </div>
            <div className="rf-pane-scroll flex min-h-0 flex-1 flex-col overflow-y-auto">
              {renderLeftNav(() => setMobileLeftOpen(false))}
            </div>
          </aside>
        </div>
      )}

      {/* Mobile Right Drawer */}
      {mobileRightOpen && hasCustomRightSidebar && (
        <div className="fixed inset-0 z-50 flex justify-end lg:hidden">
          <div className="rf-scrim fixed inset-0" onClick={() => setMobileRightOpen(false)} />
          <aside
            role="dialog"
            aria-modal="true"
            aria-label={t('workspace.sidebar.context')}
            className="rf-drawer-right relative z-10 flex h-full w-80 max-w-[88vw] flex-col bg-surface shadow-xl"
          >
            <div className="flex h-13 items-center justify-end pr-1">
              <button
                type="button"
                autoFocus
                onClick={() => setMobileRightOpen(false)}
                aria-label={t('common.close')}
                className="rf-icon-btn"
              >
                <X className="h-5 w-5" />
              </button>
            </div>
            <div
              ref={setMobileRightPortalNode}
              className="flex min-h-0 flex-1 flex-col overflow-hidden"
            />
          </aside>
        </div>
      )}
    </div>
  )
}
