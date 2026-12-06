import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './i18n'
import './index.css'
import { App } from './App'

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)

// Vite replaces the flag with `false` in production builds, so the import and
// the whole toolbar are dropped from the bundle.
if (import.meta.env.DEV) {
  void import('./devtools/agentation').then(({ mountAgentation }) => mountAgentation())
}
