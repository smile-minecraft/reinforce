import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { lazy, Suspense, type ReactNode } from 'react'
import { BrowserRouter, Navigate, Route, Routes } from 'react-router'
import { AppShell } from './components/AppShell'
import { ThemeProvider } from './components/ThemeProvider'
import { ReadingHomePage } from './pages/ReadingHomePage'
import { WorkspaceProvider } from './workspace/WorkspaceContext'

const NotePage = lazy(() => import('./pages/NotePage').then((m) => ({ default: m.NotePage })))
const CardPage = lazy(() => import('./pages/CardPage').then((m) => ({ default: m.CardPage })))
const QuestionPage = lazy(() =>
  import('./pages/QuestionPage').then((m) => ({ default: m.QuestionPage })),
)
const QuestionGroupPage = lazy(() =>
  import('./pages/QuestionGroupPage').then((m) => ({ default: m.QuestionGroupPage })),
)
const ExamSetPage = lazy(() =>
  import('./pages/ExamSetPage').then((m) => ({ default: m.ExamSetPage })),
)
const StudyHubPage = lazy(() =>
  import('./pages/StudyHubPage').then((m) => ({ default: m.StudyHubPage })),
)
const StudyRunnerPage = lazy(() =>
  import('./pages/StudyRunnerPage').then((m) => ({ default: m.StudyRunnerPage })),
)
const AnalyticsPage = lazy(() =>
  import('./pages/AnalyticsPage').then((m) => ({ default: m.AnalyticsPage })),
)
const SettingsPage = lazy(() =>
  import('./pages/SettingsPage').then((m) => ({ default: m.SettingsPage })),
)
const AgentsPage = lazy(() =>
  import('./pages/AgentsPage').then((m) => ({ default: m.AgentsPage })),
)
const AccessManagementPage = lazy(() =>
  import('./pages/AccessManagementPage').then((m) => ({ default: m.AccessManagementPage })),
)
const LoginPage = lazy(() => import('./pages/LoginPage').then((m) => ({ default: m.LoginPage })))
const SetupPage = lazy(() => import('./pages/SetupPage').then((m) => ({ default: m.SetupPage })))
const PasswordResetPage = lazy(() =>
  import('./pages/PasswordResetPage').then((m) => ({ default: m.PasswordResetPage })),
)
const OAuthConsentPage = lazy(() =>
  import('./pages/OAuthConsentPage').then((m) => ({ default: m.OAuthConsentPage })),
)
const ReviewQueuePage = lazy(() =>
  import('./pages/ReviewQueuePage').then((m) => ({ default: m.ReviewQueuePage })),
)
const MyRequestsPage = lazy(() =>
  import('./pages/MyRequestsPage').then((m) => ({ default: m.MyRequestsPage })),
)
const DraftPage = lazy(() =>
  import('./pages/DraftPage').then((m) => ({ default: m.DraftPage })),
)
const EditRedirectPage = lazy(() =>
  import('./pages/EditRedirectPage').then((m) => ({ default: m.EditRedirectPage })),
)
const ExportCenterPage = lazy(() =>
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
          </WorkspaceProvider>
        </BrowserRouter>
      </ThemeProvider>
    </QueryClientProvider>
  )
}
