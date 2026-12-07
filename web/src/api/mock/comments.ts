import type {
  CommentMessage,
  CommentThread,
  CommentThreadView,
  ContentOwner,
  ReviseEntityKind,
} from '../types'
import { contentCan, type MockPersona, ownerOf } from './library.ts'

/**
 * Mock comment threads. Only the pure rules live here; the handler owns the
 * stores, so unit tests can walk the whole thread lifecycle offline.
 */
let commentCounter = 9000

function nextId(prefix: string): string {
  commentCounter += 1
  return `${prefix}-${commentCounter}`
}

export interface CommentStores {
  threads: CommentThread[]
  messages: CommentMessage[]
}

export function emptyCommentStores(): CommentStores {
  return { threads: [], messages: [] }
}

export type CommentGate =
  | { ok: true }
  | { ok: false; status: number; code: string; message: string }

/**
 * Who may read and write comments on one record, answered from the same
 * capability table the rest of the interface reads. Private records keep
 * their comments to the owner: no entry point, no thread.
 */
export function commentGate(
  persona: MockPersona,
  entity: { visibility?: string; owner?: ContentOwner } | undefined,
): CommentGate {
  if (!entity) return { ok: false, status: 404, code: 'not_found', message: 'record not found' }
  const can = contentCan(persona, entity as never)
  if (!can.comment) {
    const hidden = entity.visibility === 'private' && entity.owner?.id !== persona.user_id
    return hidden
      ? { ok: false, status: 404, code: 'not_found', message: 'record not found' }
      : { ok: false, status: 403, code: 'forbidden', message: 'this record has no comments' }
  }
  return { ok: true }
}

export function canResolve(
  persona: MockPersona,
  stores: CommentStores,
  thread: CommentThread,
  entity: { visibility?: string; owner?: ContentOwner },
): boolean {
  const can = contentCan(persona, entity as never)
  if (can.review) return true
  if (entity.owner?.id === persona.user_id) return true
  return stores.messages.some(
    (message) => message.thread_id === thread.id && message.author.id === persona.user_id,
  )
}

export function createThread(
  stores: CommentStores,
  persona: MockPersona,
  kind: ReviseEntityKind,
  targetId: string,
  anchor: CommentThread['anchor'],
  body: string,
  now: string,
): { thread: CommentThread; message: CommentMessage } {
  const thread: CommentThread = {
    id: nextId('thread'),
    target_kind: kind as CommentThread['target_kind'],
    target_id: targetId,
    anchor: structuredClone(anchor),
    resolved: false,
    resolved_by: null,
    resolved_at: null,
    created_at: now,
    updated_at: now,
  }
  const message: CommentMessage = {
    id: nextId('msg'),
    thread_id: thread.id,
    body,
    author: ownerOf(persona),
    created_at: now,
    updated_at: now,
  }
  stores.threads.push(thread)
  stores.messages.push(message)
  return { thread, message }
}

export function appendMessage(
  stores: CommentStores,
  persona: MockPersona,
  threadId: string,
  body: string,
  now: string,
): CommentMessage | null {
  const thread = stores.threads.find((entry) => entry.id === threadId)
  if (!thread) return null
  const message: CommentMessage = {
    id: nextId('msg'),
    thread_id: threadId,
    body,
    author: ownerOf(persona),
    created_at: now,
    updated_at: now,
  }
  stores.messages.push(message)
  thread.updated_at = now
  return message
}

export function resolveThread(thread: CommentThread, persona: MockPersona, resolved: boolean, now: string): void {
  thread.resolved = resolved
  thread.resolved_by = resolved ? ownerOf(persona) : null
  thread.resolved_at = resolved ? now : null
  thread.updated_at = now
}

export function presentThread(
  stores: CommentStores,
  persona: MockPersona,
  thread: CommentThread,
): CommentThreadView {
  const messages = stores.messages
    .filter((message) => message.thread_id === thread.id)
    .sort((a, b) => a.created_at.localeCompare(b.created_at))
  const mine = messages[0]?.author.id === persona.user_id
  return {
    ...structuredClone(thread),
    messages: structuredClone(messages),
    mine,
    messageMine: messages
      .filter((message) => message.author.id === persona.user_id)
      .map((message) => message.id),
  }
}

export function isCommentAuthor(persona: MockPersona, message: CommentMessage): boolean {
  return message.author.id === persona.user_id
}
