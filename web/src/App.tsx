import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { lazy, Suspense, type ComponentType, type LazyExoticComponent, type ReactNode } from 'react'
import { BrowserRouter, Navigate, Route, Routes } from 'react-router'
import { AppShell } from './components/AppShell'
import { AppErrorBoundary } from './components/AppErrorBoundary'
import { ThemeProvider } from './components/ThemeProvider'
import { isChunkLoadError, shouldAutoReload } from './lib/chunkReload'
import { ReadingHomePage } from './pages/ReadingHomePage'
import { WorkspaceProvider } from './workspace/WorkspaceContext'

/**
 * Reload once when a lazy chunk cannot be fetched after a redeploy; otherwise
 * let the rejection surface so the error boundary can show a usable screen.
 */
function lazyPage<T extends ComponentType<any>>(loader: () => Promise<{ default: T }>): LazyExoticComponent<T> {
  return lazy(() =>
    loader().catch((err: unknown) => {
      let allowed = false
      try {
        allowed = isChunkLoadError(err) && shouldAutoReload(sessionStorage, Date.now())
      } catch {
        allowed = false
      }
      if (allowed) {
        window.location.reload()
        return new Promise<never>(() => {})
      }
      throw err
    }),
  )
}

const NotePage = lazyPage(() => import('./pages/NotePage').then((m) => ({ default: m.NotePage })))
const CardPage = lazyPage(() => import('./pages/CardPage').then((m) => ({ default: m.CardPage })))
const QuestionPage = lazyPage(() =>
  import('./pages/QuestionPage').then((m) => ({ default: m.QuestionPage })),
)
const QuestionGroupPage = lazyPage(() =>
  import('./pages/QuestionGroupPage').then((m) => ({ default: m.QuestionGroupPage })),
)
const ExamSetPage = lazyPage(() =>
  import('./pages/ExamSetPage').then((m) => ({ default: m.ExamSetPage })),
)
const StudyHubPage = lazyPage(() =>
  import('./pages/StudyHubPage').then((m) => ({ default: m.StudyHubPage })),
)
const StudyRunnerPage = lazyPage(() =>
  import('./pages/StudyRunnerPage').then((m) => ({ default: m.StudyRunnerPage })),
)
const AnalyticsPage = lazyPage(() =>
  import('./pages/AnalyticsPage').then((m) => ({ default: m.AnalyticsPage })),
)
const SettingsPage = lazyPage(() =>
  import('./pages/SettingsPage').then((m) => ({ default: m.SettingsPage })),
)
const AgentsPage = lazyPage(() =>
  import('./pages/AgentsPage').then((m) => ({ default: m.AgentsPage })),
)
const AccessManagementPage = lazyPage(() =>
  import('./pages/AccessManagementPage').then((m) => ({ default: m.AccessManagementPage })),
)
const SubjectGroupsPage = lazyPage(() =>
  import('./pages/SubjectGroupsPage').then((m) => ({ default: m.SubjectGroupsPage })),
)
const SiteSettingsPage = lazyPage(() =>
  import('./pages/SiteSettingsPage').then((m) => ({ default: m.SiteSettingsPage })),
)
const LoginPage = lazyPage(() => import('./pages/LoginPage').then((m) => ({ default: m.LoginPage })))
const SetupPage = lazyPage(() => import('./pages/SetupPage').then((m) => ({ default: m.SetupPage })))
const PasswordResetPage = lazyPage(() =>
  import('./pages/PasswordResetPage').then((m) => ({ default: m.PasswordResetPage })),
)
const OAuthConsentPage = lazyPage(() =>
  import('./pages/OAuthConsentPage').then((m) => ({ default: m.OAuthConsentPage })),
)
const ReviewQueuePage = lazyPage(() =>
  import('./pages/ReviewQueuePage').then((m) => ({ default: m.ReviewQueuePage })),
)
const MyRequestsPage = lazyPage(() =>
  import('./pages/MyRequestsPage').then((m) => ({ default: m.MyRequestsPage })),
)
const DraftPage = lazyPage(() =>
  import('./pages/DraftPage').then((m) => ({ default: m.DraftPage })),
)
const EditRedirectPage = lazyPage(() =>
  import('./pages/EditRedirectPage').then((m) => ({ default: m.EditRedirectPage })),
)
const ExportCenterPage = lazyPage(() =>
  import('./pages/ExportCenterPage').then((m) => ({ default: m.ExportCenterPage })),
)

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 30_000,
      retry: 1,
    },
  },
})

function PageFallback() {
  return (
    <div className="flex flex-1 items-center justify-center text-sm text-ink-muted">Loading…</div>
  )
}

function ScrollPane({ children }: { children: ReactNode }) {
  return <div className="rf-pane-scroll flex-1 overflow-y-auto">{children}</div>
}

export function App() {
  return (
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <BrowserRouter>
          <WorkspaceProvider>
            <AppErrorBoundary>
              <Suspense fallback={<PageFallback />}>
                <Routes>
                  <Route path="oauth/consent" element={<OAuthConsentPage />} />
                  <Route element={<AppShell />}>
                    <Route index element={<ReadingHomePage />} />
                    <Route path="notes/:id" element={<NotePage />} />
                    <Route path="cards/:id" element={<CardPage />} />
                    <Route path="questions/:id" element={<QuestionPage />} />
                    <Route path="question-groups/:id" element={<QuestionGroupPage />} />
                    <Route path="exam-sets/:id" element={<ExamSetPage />} />
                    <Route path="study" element={<StudyHubPage key="study" />} />
                    <Route
                      path="practical"
                      element={<StudyHubPage key="practical" defaultMode="practical_exam" />}
                    />
                    <Route path="study/session/:id" element={<StudyRunnerPage />} />
                    <Route path="analytics" element={<AnalyticsPage />} />
                    <Route path="triage/:id?" element={<ReviewQueuePage />} />
                    <Route path="requests" element={<MyRequestsPage />} />
                    <Route
                      path="drafts/:id"
                      element={<DraftPage />}
                    />
                    <Route
                      path="edit/:kind/:id"
                      element={<EditRedirectPage />}
                    />
                    <Route
                      path="export"
                      element={
                        <ScrollPane>
                          <ExportCenterPage />
                        </ScrollPane>
                      }
                    />
                    <Route path="manage/agents" element={<AgentsPage />} />
                    <Route path="manage/access" element={<AccessManagementPage />} />
                    <Route path="manage/subjects" element={<SubjectGroupsPage />} />
                    <Route path="manage/site" element={<SiteSettingsPage />} />
                    <Route path="settings" element={<SettingsPage />} />
                    <Route
                      path="setup"
                      element={
                        <ScrollPane>
                          <SetupPage />
                        </ScrollPane>
                      }
                    />
                    <Route
                      path="reset-password"
                      element={
                        <ScrollPane>
                          <PasswordResetPage />
                        </ScrollPane>
                      }
                    />
                    <Route
                      path="login"
                      element={
                        <ScrollPane>
                          <LoginPage />
                        </ScrollPane>
                      }
                    />
                    <Route path="*" element={<Navigate to="/" replace />} />
                  </Route>
                </Routes>
              </Suspense>
            </AppErrorBoundary>
          </WorkspaceProvider>
        </BrowserRouter>
      </ThemeProvider>
    </QueryClientProvider>
  )
}
