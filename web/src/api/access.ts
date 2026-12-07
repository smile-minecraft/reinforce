import type { ContentAccess, ContentCan } from './types'

const NOTHING: ContentCan = {
  edit: false,
  delete: false,
  publish: false,
  comment: false,
  review: false,
  restore: false,
}

/**
 * What the signed-in account may do with a record, exactly as the server said.
 * A response without `can` grants nothing: the interface never guesses rights
 * from a role name.
 */
export function canOf(entity: ContentAccess | null | undefined): ContentCan {
  return entity?.can ? { ...NOTHING, ...entity.can } : NOTHING
}

export function isPrivate(entity: ContentAccess | null | undefined): boolean {
  return entity?.visibility === 'private'
}
