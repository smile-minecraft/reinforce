import type { UpdateEntityRequest } from '../api/types.ts'
import { buildRevisePatch } from '../workspace/workbenchModel.ts'

/** Server-owned fields a direct write never sends back. */
const ACCESS_FIELDS = new Set(['visibility', 'owner', 'can'])

/**
 * The body of a direct write: the editable fields of the draft, plus the
 * `updated_at` the draft started from so the server can refuse a stale save.
 */
export function buildDirectWriteRequest(draft: object): UpdateEntityRequest {
  const patch = buildRevisePatch(draft)
  for (const key of ACCESS_FIELDS) delete patch[key]
  const updatedAt = (draft as { updated_at?: unknown }).updated_at
  return {
    expected_updated_at: typeof updatedAt === 'string' ? updatedAt : null,
    data: patch,
  }
}
