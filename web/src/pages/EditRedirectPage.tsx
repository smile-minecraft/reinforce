import { Navigate, useParams } from 'react-router'

/** Reading page for each entity kind that used to have an `/edit` page. */
const READING_PATHS: Record<string, string> = {
  knowledge_card: 'cards',
  note: 'notes',
  question_card: 'questions',
  question_group: 'question-groups',
  exam_set: 'exam-sets',
}

/**
 * `/edit/:kind/:id` retired. Legacy links land on the entity's reading page
 * with the inline editor open, so an old bookmark still reaches the editor.
 */
export function EditRedirectPage() {
  const { kind, id } = useParams<{ kind: string; id: string }>()
  const section = kind ? READING_PATHS[kind] : undefined
  if (!section || !id) return <Navigate to="/" replace />
  return <Navigate to={`/${section}/${encodeURIComponent(id)}?edit=1`} replace />
}
