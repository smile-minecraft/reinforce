import { Agentation } from 'agentation'
import { createRoot } from 'react-dom/client'

/** Local annotation server the coding agents read from. */
const AGENTATION_ENDPOINT = 'http://localhost:4747'

/**
 * Mounts the annotation toolbar in its own root so it never touches the app's
 * providers or layout. Only the dev entry imports this module.
 */
export function mountAgentation() {
  const host = document.createElement('div')
  host.id = 'agentation-root'
  document.body.appendChild(host)
  createRoot(host).render(<Agentation endpoint={AGENTATION_ENDPOINT} />)
}
