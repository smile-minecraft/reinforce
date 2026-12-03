import type { ReviseableEntity } from '../api/types.ts'
import { isEntityDirty } from './inlineEntityModel.ts'

/**
 * A proposal operation is written whole because the API replaces `data`.
 * Opening a draft and saving it untouched must not write at all, so an
 * unchanged draft produces no request body.
 */
export function buildOperationWrite<T extends ReviseableEntity>(
  original: T,
  draft: T,
): { data: T } | null {
  return isEntityDirty(original, draft) ? { data: draft } : null
}
