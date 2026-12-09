import { MessageSquare, RotateCcw, Send, Trash2, X } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useAuthSession } from '../api/hooks/useAuth'
import {
  useComments,
  useCreateComment,
  useDeleteComment,
  useReplyComment,
  useSetCommentResolved,
  useUpdateComment,
} from '../api/hooks/useComments'
import type { CommentThreadView, ReviseEntityKind } from '../api/types'
import { ErrorNotice, Notice } from '../components/Notice'
import { Pill, PillRow } from '../components/Pill'
import { formatDateTimeFull } from '../lib/format'
import { isDetached } from './anchorLogic'

interface Props {
  kind: ReviseEntityKind
  id: string
  canComment: boolean
  /** Plain text of the blocks the reader can see; drives the detached split. */
  blockTexts: string[]
  /** A quote captured from a fresh selection, waiting for its first words. */
  pendingAnchor: { exact: string; prefix: string; suffix: string; block_hint?: string | null; block_ref?: string | null } | null
  onPendingConsumed: () => void
  onJumpToBlock: (blockRef: string | null, exact: string) => void
  onClose?: () => void
}

/**
 * The comment sidebar: anchored threads first, detached ones folded below.
 * Authors edit and delete their own words; resolving follows the server gate.
 */
export function CommentPanel({
  kind,
  id,
  canComment,
  blockTexts,
  pendingAnchor,
  onPendingConsumed,
  onJumpToBlock,
  onClose,
}: Props) {
  const { t, i18n } = useTranslation()
  const language = i18n.language
  const { data: session } = useAuthSession()
  const me = session?.user_id ?? null
  const { data: threads = [], isLoading, error, refetch } = useComments(kind, id, canComment)
  const reply = useReplyComment()
  const setResolvedMutation = useSetCommentResolved()
  const updateMessage = useUpdateComment()
  const deleteMessage = useDeleteComment()
  const createComment = useCreateComment(kind, id)
  const [replyDrafts, setReplyDrafts] = useState<Record<string, string>>({})
  const [editDrafts, setEditDrafts] = useState<Record<string, string>>({})
  const [actionError, setActionError] = useState<string | null>(null)

  const { attached, detached } = useMemo(() => {
    const attached: CommentThreadView[] = []
    const detached: CommentThreadView[] = []
    for (const thread of threads) {
      if (isDetached(thread.anchor, blockTexts)) detached.push(thread)
      else attached.push(thread)
    }
    return { attached, detached }
  }, [threads, blockTexts])

  if (!canComment) return null

  async function run(action: () => Promise<unknown>) {
    setActionError(null)
    try {
      await action()
    } catch {
      setActionError(t('comments.errors.action'))
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border px-4 py-3">
        <div className="flex min-w-0 items-center gap-2">
          <MessageSquare className="h-4 w-4 shrink-0 text-accent" />
          <h2 className="truncate text-sm font-semibold text-ink">{t('comments.title')}</h2>
          <span className="text-xs text-ink-muted tabular-nums">
            {t('comments.count', { count: threads.length })}
          </span>
        </div>
        {onClose && (
          <button type="button" onClick={onClose} aria-label={t('common.close')} className="rf-icon-btn">
            <X className="h-5 w-5" />
          </button>
        )}
      </div>

      <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-4 py-4">
        {isLoading && <p className="text-sm text-ink-muted">{t('common.loading')}</p>}
        {error && <ErrorNotice error={error} onRetry={() => void refetch()} />}
        {actionError && <Notice tone="warn">{actionError}</Notice>}
        {!isLoading && !error && threads.length === 0 && !pendingAnchor && (
          <p className="rounded-block bg-canvas px-4 py-6 text-sm text-ink-muted">
            {t('comments.empty')}
          </p>
        )}

        {pendingAnchor && (
          <NewThreadForm
            exact={pendingAnchor.exact}
            onCancel={onPendingConsumed}
            onSubmit={(body) =>
              void run(async () => {
                await createComment.mutateAsync({ anchor: pendingAnchor, body })
                onPendingConsumed()
              })
            }
          />
        )}

        {attached.map((thread) => (
          <ThreadCard
            key={thread.id}
            thread={thread}
            me={me}
            language={language}
            detached={false}
            replyDraft={replyDrafts[thread.id] ?? ''}
            onReplyDraft={(value) => setReplyDrafts((prev) => ({ ...prev, [thread.id]: value }))}
            onReply={() =>
              void run(async () => {
                await reply.mutateAsync({ threadId: thread.id, body: replyDrafts[thread.id] ?? '' })
                setReplyDrafts((prev) => ({ ...prev, [thread.id]: '' }))
              })
            }
            replyPending={reply.isPending}
            onJump={() => onJumpToBlock(thread.anchor.block_ref ?? null, thread.anchor.exact)}
            onToggleResolved={() =>
              void run(async () => {
                await setResolvedMutation.mutateAsync({ threadId: thread.id, resolved: !thread.resolved })
              })
            }
            resolvePending={setResolvedMutation.isPending}
            editDraft={editDrafts}
            onEditDraft={(messageId, value) => setEditDrafts((prev) => ({ ...prev, [messageId]: value }))}
            onSaveEdit={(messageId) =>
              void run(async () => {
                await updateMessage.mutateAsync({ messageId, body: editDrafts[messageId] ?? '' })
              })
            }
            onDelete={(messageId) => void run(async () => void (await deleteMessage.mutateAsync(messageId)))}
          />
        ))}

        {detached.length > 0 && (
          <section aria-label={t('comments.detachedHeading')} className="space-y-3">
            <h3 className="text-xs font-semibold tracking-wide text-ink-muted uppercase">
              {t('comments.detachedHeading')}
            </h3>
            <p className="text-xs text-ink-muted">{t('comments.detachedHint')}</p>
            {detached.map((thread) => (
              <ThreadCard
                key={thread.id}
                thread={thread}
                me={me}
                language={language}
                detached
                replyDraft={replyDrafts[thread.id] ?? ''}
                onReplyDraft={(value) => setReplyDrafts((prev) => ({ ...prev, [thread.id]: value }))}
                onReply={() =>
                  void run(async () => {
                    await reply.mutateAsync({ threadId: thread.id, body: replyDrafts[thread.id] ?? '' })
                    setReplyDrafts((prev) => ({ ...prev, [thread.id]: '' }))
                  })
                }
                replyPending={reply.isPending}
                onJump={() => undefined}
                onToggleResolved={() =>
                  void run(async () => {
                    await setResolvedMutation.mutateAsync({ threadId: thread.id, resolved: !thread.resolved })
                  })
                }
                resolvePending={setResolvedMutation.isPending}
                editDraft={editDrafts}
                onEditDraft={(messageId, value) => setEditDrafts((prev) => ({ ...prev, [messageId]: value }))}
                onSaveEdit={(messageId) =>
                  void run(async () => {
                    await updateMessage.mutateAsync({ messageId, body: editDrafts[messageId] ?? '' })
                  })
                }
                onDelete={(messageId) => void run(async () => void (await deleteMessage.mutateAsync(messageId)))}
              />
            ))}
          </section>
        )}
      </div>
    </div>
  )

}

function NewThreadForm({
  exact,
  onCancel,
  onSubmit,
}: {
  exact: string
  onCancel: () => void
  onSubmit: (body: string) => void
}) {
  const { t } = useTranslation()
  const [body, setBody] = useState('')
  return (
    <form
      className="space-y-2 rounded-block border border-border bg-canvas p-3"
      onSubmit={(event) => {
        event.preventDefault()
        onSubmit(body)
      }}
    >
      <p className="text-xs font-medium text-ink-muted">{t('comments.selectedQuote')}</p>
      <blockquote className="border-l-2 border-accent pl-2 text-sm text-ink">“{exact}”</blockquote>
      <label className="sr-only" htmlFor="new-comment-body">
        {t('comments.newLabel')}
      </label>
      <textarea
        id="new-comment-body"
        autoFocus
        value={body}
        onChange={(event) => setBody(event.target.value)}
        placeholder={t('comments.newPlaceholder')}
        rows={3}
        className="rf-field w-full resize-y"
      />
      <div className="flex justify-end gap-2">
        <button type="button" onClick={onCancel} className="rf-btn rf-btn-ghost rf-btn-sm">
          {t('common.cancel')}
        </button>
        <button type="submit" disabled={!body.trim()} className="rf-btn rf-btn-primary rf-btn-sm">
          <Send className="h-4 w-4" />
          {t('comments.post')}
        </button>
      </div>
    </form>
  )
}

interface ThreadCardProps {
  thread: CommentThreadView
  me: string | null
  language: string
  detached: boolean
  replyDraft: string
  onReplyDraft: (value: string) => void
  onReply: () => void
  replyPending: boolean
  onJump: () => void
  onToggleResolved: () => void
  resolvePending: boolean
  editDraft: Record<string, string>
  onEditDraft: (messageId: string, value: string) => void
  onSaveEdit: (messageId: string) => void
  onDelete: (messageId: string) => void
}

function ThreadCard({
  thread,
  me,
  language,
  detached,
  replyDraft,
  onReplyDraft,
  onReply,
  replyPending,
  onJump,
  onToggleResolved,
  resolvePending,
  editDraft,
  onEditDraft,
  onSaveEdit,
  onDelete,
}: ThreadCardProps) {
  const { t } = useTranslation()
  const [showReplies, setShowReplies] = useState(true)
  const [editingId, setEditingId] = useState<string | null>(null)
  return (
    <article
      className={`space-y-3 rounded-block border p-3 ${detached ? 'border-dashed border-border bg-canvas' : 'border-border bg-surface'}`}
    >
      <div className="space-y-1">
        <button
          type="button"
          onClick={onJump}
          disabled={detached}
          className="block max-w-full text-left text-sm leading-snug text-ink hover:underline disabled:no-underline"
          title={detached ? t('comments.detachedHint') : t('comments.jumpToQuote')}
        >
          <span className="mr-1 text-accent" aria-hidden="true">
            ❝
          </span>
          {thread.anchor.exact}
        </button>
        <PillRow>
          {thread.resolved ? (
            <Pill tone="ok">{t('comments.resolved')}</Pill>
          ) : (
            <Pill tone="warn">{t('comments.open')}</Pill>
          )}
          {detached && <Pill tone="neutral">{t('comments.detached')}</Pill>}
        </PillRow>
      </div>

      <div className="space-y-3">
        {thread.messages.map((message) => {
          const mine = me !== null && message.author.id === me
          const editing = editingId === message.id
          return (
            <div key={message.id} className={message === thread.messages[0] ? '' : 'border-t border-border pt-3'}>
              <div className="flex items-baseline justify-between gap-2">
                <p className="min-w-0 truncate text-sm font-medium text-ink">
                  {message.author.display_name}
                  {mine && <span className="ml-1 text-xs text-ink-muted">({t('comments.you')})</span>}
                </p>
                <time className="shrink-0 text-xs text-ink-muted tabular-nums" dateTime={message.created_at}>
                  {formatDateTimeFull(message.created_at, language)}
                </time>
              </div>
              {editing ? (
                <div className="space-y-2 pt-1">
                  <label className="sr-only" htmlFor={`edit-${message.id}`}>
                    {t('comments.editLabel')}
                  </label>
                  <textarea
                    id={`edit-${message.id}`}
                    autoFocus
                    rows={3}
                    value={editDraft[message.id] ?? message.body}
                    onChange={(event) => onEditDraft(message.id, event.target.value)}
                    className="rf-field w-full resize-y"
                  />
                  <div className="flex justify-end gap-2">
                    <button
                      type="button"
                      onClick={() => setEditingId(null)}
                      className="rf-btn rf-btn-ghost rf-btn-sm"
                    >
                      {t('common.cancel')}
                    </button>
                    <button
                      type="button"
                      disabled={!(editDraft[message.id] ?? message.body).trim()}
                      onClick={() => {
                        onSaveEdit(message.id)
                        setEditingId(null)
                      }}
                      className="rf-btn rf-btn-primary rf-btn-sm"
                    >
                      {t('comments.saveEdit')}
                    </button>
                  </div>
                </div>
              ) : (
                <p className="pt-0.5 text-sm leading-relaxed whitespace-pre-wrap text-ink">{message.body}</p>
              )}
              {mine && !editing && (
                <div className="-mx-1 mt-1 flex flex-wrap">
                  <button
                    type="button"
                    onClick={() => {
                      onEditDraft(message.id, message.body)
                      setEditingId(message.id)
                    }}
                    className="rf-btn rf-btn-ghost rf-btn-sm"
                  >
                    {t('comments.edit')}
                  </button>
                  <button
                    type="button"
                    onClick={() => onDelete(message.id)}
                    className="rf-btn rf-btn-ghost rf-btn-sm text-bad"
                  >
                    <Trash2 className="h-4 w-4" />
                    {t('comments.delete')}
                  </button>
                </div>
              )}
            </div>
          )
        })}
      </div>

      <form
        className="space-y-2 border-t border-border pt-3"
        onSubmit={(event) => {
          event.preventDefault()
          if (replyDraft.trim()) onReply()
        }}
      >
        <label className="sr-only" htmlFor={`reply-${thread.id}`}>
          {t('comments.replyLabel')}
        </label>
        <div className="flex gap-2">
          <input
            id={`reply-${thread.id}`}
            value={replyDraft}
            onChange={(event) => onReplyDraft(event.target.value)}
            placeholder={t('comments.replyPlaceholder')}
            className="rf-field min-w-0 flex-1"
          />
          <button type="submit" disabled={!replyDraft.trim() || replyPending} className="rf-btn rf-btn-soft rf-btn-sm shrink-0">
            <Send className="h-4 w-4" />
            {t('comments.reply')}
          </button>
        </div>
      </form>

      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          onClick={() => setShowReplies((value) => !value)}
          aria-expanded={showReplies}
          className="rf-btn rf-btn-ghost rf-btn-sm"
        >
          {showReplies ? t('comments.hide') : t('comments.show')}
        </button>
        <button
          type="button"
          disabled={resolvePending}
          onClick={onToggleResolved}
          className="rf-btn rf-btn-ghost rf-btn-sm"
        >
          {thread.resolved ? <RotateCcw className="h-4 w-4" /> : null}
          {thread.resolved ? t('comments.reopen') : t('comments.resolve')}
        </button>
      </div>
      {thread.messages.length === 0 && (
        <p className="text-xs text-ink-muted">{t('comments.emptyThread')}</p>
      )}
    </article>
  )
}
