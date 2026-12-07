import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react'
import { createPortal } from 'react-dom'
import { useTranslation } from 'react-i18next'
import { useLocation, useNavigate } from 'react-router'
import {
  WorkspaceContext,
  useWorkspace,
  type WorkspaceContextValue,
} from './workspaceContextValue'
import {
  closeWorkspaceTab,
  mergeTabTitleFields,
  migrateLegacyTabs,
  openOrFocusTab,
  persistedTab,
  resolveTabTitle,
  routeToTabDescriptor,
  updateWorkspaceTabTitle,
  type WorkspaceTab,
  type WorkspaceTabKind,
  type WorkspaceTabTitleInput,
} from './workspaceLogic'
import { canLeaveCurrentPage } from './unsavedGuard'

const STORAGE_LAYOUT_KEY = 'reinforce:workspace:layout:v1'
const STORAGE_TABS_KEY = 'reinforce:workspace:tabs:v1'
const STORAGE_USER_NAME_KEY = 'reinforce:workspace:displayName:v1'

interface LayoutPrefs {
  leftOpen: boolean
  rightOpen: boolean
  leftWidth: number
  rightWidth: number
}

interface TabState {
  tabs: WorkspaceTab[]
  activeTabId: string
}

const DEFAULT_LAYOUT: LayoutPrefs = {
  leftOpen: true,
  rightOpen: true,
  leftWidth: 224,
  rightWidth: 272,
}

function clamp(v: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, v))
}

function loadLayoutPrefs(): LayoutPrefs {
  if (typeof window === 'undefined') return DEFAULT_LAYOUT
  try {
    const raw = window.localStorage.getItem(STORAGE_LAYOUT_KEY)
    if (!raw) return DEFAULT_LAYOUT
    const parsed = JSON.parse(raw) as Partial<LayoutPrefs>
    return {
      leftOpen: typeof parsed.leftOpen === 'boolean' ? parsed.leftOpen : DEFAULT_LAYOUT.leftOpen,
      rightOpen: typeof parsed.rightOpen === 'boolean' ? parsed.rightOpen : DEFAULT_LAYOUT.rightOpen,
      leftWidth: clamp(Number(parsed.leftWidth) || DEFAULT_LAYOUT.leftWidth, 180, 340),
      rightWidth: clamp(Number(parsed.rightWidth) || DEFAULT_LAYOUT.rightWidth, 220, 380),
    }
  } catch {
    return DEFAULT_LAYOUT
  }
}

function loadDisplayName(): string {
  if (typeof window === 'undefined') return 'Learner'
  try {
    return window.localStorage.getItem(STORAGE_USER_NAME_KEY)?.trim() || 'Learner'
  } catch {
    return 'Learner'
  }
}

function loadSavedTabs(fallback: WorkspaceTab): WorkspaceTab[] {
  if (typeof window === 'undefined') return [fallback]
  try {
    const raw = window.sessionStorage.getItem(STORAGE_TABS_KEY)
    if (!raw) return [fallback]
    const parsed = JSON.parse(raw)
    const migrated = migrateLegacyTabs(parsed)
    return migrated.length > 0 ? migrated : [fallback]
  } catch {
    return [fallback]
  }
}

export function WorkspaceProvider({ children }: { children: ReactNode }) {
  const { t } = useTranslation()
  const location = useLocation()
  const navigate = useNavigate()

  const homeFallback = useMemo<WorkspaceTab>(
    () => ({ id: 'home', kind: 'home', path: '/', title: '', titleKey: 'workspace.tabs.home' }),
    [],
  )

  const [tabState, setTabState] = useState<TabState>(() => {
    const initial = routeToTabDescriptor(location.pathname)
    const saved = loadSavedTabs(homeFallback)
    const result = openOrFocusTab(saved, initial)
    return { tabs: result.tabs, activeTabId: result.activeId }
  })

  const [layout, setLayout] = useState<LayoutPrefs>(loadLayoutPrefs)
  const [displayName, setDisplayNameState] = useState<string>(loadDisplayName)

  const [rightPortalNode, setRightPortalNode] = useState<HTMLDivElement | null>(null)
  const [mobileRightPortalNode, setMobileRightPortalNode] = useState<HTMLDivElement | null>(null)
  const [rightSidebarCount, setRightSidebarCount] = useState(0)

  const pendingTabTitleRef = useRef<Map<string, WorkspaceTabTitleInput>>(new Map())

  useEffect(() => {
    try {
      window.localStorage.setItem(STORAGE_LAYOUT_KEY, JSON.stringify(layout))
    } catch {
      // Ignore quota errors
    }
  }, [layout])

  useEffect(() => {
    try {
      window.sessionStorage.setItem(
        STORAGE_TABS_KEY,
        JSON.stringify(tabState.tabs.map(persistedTab)),
      )
    } catch {
      // Ignore quota errors
    }
  }, [tabState.tabs])

  // Sync URL navigation -> atomic { tabs, activeTabId } update
  useEffect(() => {
    const descriptor = routeToTabDescriptor(location.pathname)
    const navState = location.state as { tabTitle?: string } | null
    const pending = pendingTabTitleRef.current.get(descriptor.id)
    if (pending) {
      pendingTabTitleRef.current.delete(descriptor.id)
    }

    setTabState((prev) => {
      const existing = prev.tabs.find(
        (item) => item.id === descriptor.id || item.path === descriptor.path,
      )
      const extra: WorkspaceTabTitleInput = pending
        ? { ...pending }
        : existing
          ? {
              ...(existing.entityTitle ? { entityTitle: existing.entityTitle } : {}),
              ...(existing.titleKey ? { titleKey: existing.titleKey } : {}),
              ...(existing.entityId ? { entityId: existing.entityId } : {}),
              ...(existing.navOptions ? { navOptions: existing.navOptions } : {}),
            }
          : navState?.tabTitle
            ? { entityTitle: navState.tabTitle }
            : {}
      const result = openOrFocusTab(prev.tabs, { ...descriptor, ...extra })
      return { tabs: result.tabs, activeTabId: result.activeId }
    })
  }, [location.pathname, location.state])

  // A drawer belongs to the page it was opened on: any navigation closes it,
  // including back and forward.
  const [mobileLeftOpen, setMobileLeftOpen] = useState(false)
  const [mobileRightOpen, setMobileRightOpen] = useState(false)
  const [drawerPath, setDrawerPath] = useState(location.pathname)
  if (drawerPath !== location.pathname) {
    setDrawerPath(location.pathname)
    setMobileLeftOpen(false)
    setMobileRightOpen(false)
  }

  const openTab = useCallback(
    (tab: {
      id: string
      kind: WorkspaceTabKind
      path: string
      title?: string
      titleKey?: string
      entityTitle?: string
      entityId?: string
      fallbackTitle?: string
      navOptions?: Record<string, unknown>
      navState?: unknown
    }) => {
      if (!canLeaveCurrentPage()) return
      const titleInput: WorkspaceTabTitleInput = {
        ...(tab.entityTitle !== undefined ? { entityTitle: tab.entityTitle } : {}),
        ...(tab.titleKey !== undefined ? { titleKey: tab.titleKey } : {}),
        ...(tab.entityId !== undefined ? { entityId: tab.entityId } : {}),
        ...(tab.fallbackTitle !== undefined ? { fallbackTitle: tab.fallbackTitle } : {}),
        ...(tab.navOptions !== undefined ? { navOptions: tab.navOptions } : {}),
        ...(tab.title !== undefined && tab.title.trim() && !tab.titleKey && !tab.entityTitle
          ? { entityTitle: tab.title.trim() }
          : tab.title !== undefined && tab.title.trim()
            ? { fallbackTitle: tab.title.trim() }
            : {}),
      }
      pendingTabTitleRef.current.set(tab.id, titleInput)
      setTabState((prev) => {
        const route = routeToTabDescriptor(tab.path)
        const merged: WorkspaceTab = mergeTabTitleFields(
          { ...route, id: tab.id, kind: tab.kind, path: tab.path, title: '' },
          titleInput,
        )
        const result = openOrFocusTab(prev.tabs, { ...merged, id: tab.id, kind: tab.kind, path: tab.path })
        return { tabs: result.tabs, activeTabId: result.activeId }
      })
      setMobileLeftOpen(false)
      void navigate(tab.path, {
        state:
          tab.navState && typeof tab.navState === 'object'
            ? { ...(tab.navState as Record<string, unknown>) }
            : undefined,
      })
    },
    [navigate],
  )

  const activateTab = useCallback(
    (tabId: string) => {
      const target = tabState.tabs.find((item) => item.id === tabId)
      if (!target) return
      if (!canLeaveCurrentPage()) return
      setTabState((prev) => ({ ...prev, activeTabId: target.id }))
      if (location.pathname !== target.path) {
        void navigate(target.path)
      }
    },
    [tabState.tabs, location.pathname, navigate],
  )

  const closeTab = useCallback(
    (tabId: string) => {
      if (!canLeaveCurrentPage()) return
      const result = closeWorkspaceTab(tabState.tabs, tabState.activeTabId, tabId, homeFallback)
      setTabState({ tabs: result.tabs, activeTabId: result.activeId })
      if (location.pathname !== result.activePath) {
        void navigate(result.activePath)
      }
    },
    [tabState.tabs, tabState.activeTabId, homeFallback, location.pathname, navigate],
  )

  const setTabTitle = useCallback((tabId: string, title: string) => {
    setTabState((prev) => {
      const nextTabs = updateWorkspaceTabTitle(prev.tabs, tabId, title)
      return nextTabs === prev.tabs ? prev : { ...prev, tabs: nextTabs }
    })
  }, [])

  const setLeftOpen = useCallback((open: boolean | ((v: boolean) => boolean)) => {
    setLayout((prev) => ({
      ...prev,
      leftOpen: typeof open === 'function' ? open(prev.leftOpen) : open,
    }))
  }, [])

  const setRightOpen = useCallback((open: boolean | ((v: boolean) => boolean)) => {
    setLayout((prev) => ({
      ...prev,
      rightOpen: typeof open === 'function' ? open(prev.rightOpen) : open,
    }))
  }, [])

  const setLeftWidth = useCallback((width: number) => {
    setLayout((prev) => ({ ...prev, leftWidth: clamp(Math.round(width), 180, 340) }))
  }, [])

  const setRightWidth = useCallback((width: number) => {
    setLayout((prev) => ({ ...prev, rightWidth: clamp(Math.round(width), 220, 380) }))
  }, [])

  const setDisplayName = useCallback((name: string) => {
    const trimmed = name.trim() || 'Learner'
    setDisplayNameState(trimmed)
    try {
      window.localStorage.setItem(STORAGE_USER_NAME_KEY, trimmed)
    } catch {
      // Ignore quota errors
    }
  }, [])

  const registerRightSidebar = useCallback(() => {
    setRightSidebarCount((c) => c + 1)
    return () => setRightSidebarCount((c) => Math.max(0, c - 1))
  }, [])

  // Derive localized tab titles at render time (no setState inside useEffect)
  const displayTabs = useMemo<WorkspaceTab[]>(
    () =>
      tabState.tabs.map((tab) => ({
        ...tab,
        title: resolveTabTitle(tab, (key, opts) => (opts ? t(key, opts) : t(key))),
      })),
    [tabState.tabs, t],
  )

  const value = useMemo<WorkspaceContextValue>(
    () => ({
      tabs: displayTabs,
      activeTabId: tabState.activeTabId,
      openTab,
      activateTab,
      closeTab,
      setTabTitle,
      leftOpen: layout.leftOpen,
      rightOpen: layout.rightOpen,
      leftWidth: layout.leftWidth,
      rightWidth: layout.rightWidth,
      setLeftOpen,
      setRightOpen,
      setLeftWidth,
      setRightWidth,
      mobileLeftOpen,
      mobileRightOpen,
      setMobileLeftOpen,
      setMobileRightOpen,
      displayName,
      setDisplayName,
      rightPortalNode,
      setRightPortalNode,
      mobileRightPortalNode,
      setMobileRightPortalNode,
      hasCustomRightSidebar: rightSidebarCount > 0,
      registerRightSidebar,
    }),
    [
      displayTabs,
      tabState.activeTabId,
      openTab,
      activateTab,
      closeTab,
      setTabTitle,
      layout,
      setLeftOpen,
      setRightOpen,
      setLeftWidth,
      setRightWidth,
      mobileLeftOpen,
      mobileRightOpen,
      displayName,
      setDisplayName,
      rightPortalNode,
      mobileRightPortalNode,
      rightSidebarCount,
      registerRightSidebar,
    ],
  )

  return <WorkspaceContext.Provider value={value}>{children}</WorkspaceContext.Provider>
}

export function RightSidebarSlot({ children }: { children: ReactNode }) {
  const { rightPortalNode, mobileRightPortalNode, mobileRightOpen, registerRightSidebar } =
    useWorkspace()

  useEffect(() => registerRightSidebar(), [registerRightSidebar])

  return (
    <>
      {rightPortalNode ? createPortal(children, rightPortalNode) : null}
      {mobileRightOpen && mobileRightPortalNode
        ? createPortal(children, mobileRightPortalNode)
        : null}
    </>
  )
}
