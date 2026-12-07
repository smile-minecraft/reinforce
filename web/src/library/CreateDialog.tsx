import { Plus, Trash2, X } from 'lucide-react'
import { useEffect, useId, useRef, useState, type ReactNode, type SyntheticEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { ApiError, extractValidationReport } from '../api/client'
import {
  useCreateEntity,
  useCreateLibraryFolder,
  useUpdateLibraryFolder,
} from '../api/hooks/useLibrary'
import type {
  ContentBlock,
  LibraryEntityKind,
  LibraryFolder,
  LibraryTree,
  QuestionOption,
  ReviseableEntity,
} from '../api/types'
import { Notice } from '../components/Notice'
import { useWorkspace } from '../workspace/workspaceContextValue'
import { entityPath, entityTabKind } from './entityRoutes'

export type CreateKind = 'folder' | 'renameFolder' | 'subject' | LibraryEntityKind

export interface CreateIntent {
  kind: CreateKind
  /** The folder the request came from; new content is filed under it. */
  folderId?: string | null
  subject?: string
}

interface OptionDraft {
  key: string
  content: string
}

const OPTION_KEYS = ['A', 'B', 'C', 'D', 'E', 'F']

function nextKey(options: OptionDraft[]): string {
  return OPTION_KEYS.find((key) => !options.some((option) => option.key === key)) ?? 'F'
}

/**
 * One dialog for everything "Mine" can hold. Content is always created
 * private; notes and cards open straight into the editor.
 */
export function CreateDialog({
  intent,
  mine,
  onClose,
}: {
  intent: CreateIntent
  mine: LibraryTree
  onClose: () => void
}) {
  const { t } = useTranslation()
  const { openTab } = useWorkspace()
  const formId = useId()
  const firstFieldRef = useRef<HTMLInputElement | null>(null)
  const createFolder = useCreateLibraryFolder()
  const updateFolder = useUpdateLibraryFolder()
  const createEntity = useCreateEntity()

  const folder = mine.folders.find((item) => item.id === intent.folderId) ?? null
  const [name, setName] = useState(intent.kind === 'renameFolder' ? (folder?.name ?? '') : '')
  const [subject, setSubject] = useState(intent.subject ?? folder?.subjects[0] ?? '')
  const [folderId, setFolderId] = useState<string>(intent.folderId ?? '')
  const [examSetId, setExamSetId] = useState('')
  const [stem, setStem] = useState('')
  const [explanation, setExplanation] = useState('')
  const [options, setOptions] = useState<OptionDraft[]>([
    { key: 'A', content: '' },
    { key: 'B', content: '' },
    { key: 'C', content: '' },
    { key: 'D', content: '' },
  ])
  const [correct, setCorrect] = useState<string | null>(null)
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [failure, setFailure] = useState<string | null>(null)

  const pending = createFolder.isPending || updateFolder.isPending || createEntity.isPending
  const subjects = Array.from(
    new Set([...mine.entries.map((entry) => entry.subject), ...mine.folders.flatMap((f) => f.subjects)]),
  ).sort((a, b) => a.localeCompare(b))
  const myExams = mine.entries.filter(
    (entry) => entry.kind === 'exam_set' && (!subject.trim() || entry.subject === subject.trim()),
  )

  useEffect(() => {
    firstFieldRef.current?.focus()
  }, [])

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === 'Escape' && !pending) onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose, pending])

  const isContent = intent.kind !== 'folder' && intent.kind !== 'renameFolder' && intent.kind !== 'subject'
  const needsName = !isContent
  const needsTitle = intent.kind === 'note' || intent.kind === 'knowledge_card' || intent.kind === 'exam_set'
  const isQuestion = intent.kind === 'question_card'

  function validate(): Record<string, string> {
    const next: Record<string, string> = {}
    if (needsName && !name.trim()) next.name = t('library.create.errors.name')
    if (needsTitle && !name.trim()) next.title = t('library.create.errors.title')
    if (isContent && !subject.trim()) next.subject = t('library.create.errors.subject')
    if (isQuestion) {
      if (!stem.trim()) next.stem = t('library.create.errors.stem')
      if (options.filter((option) => option.content.trim()).length < 2) {
        next.options = t('library.create.errors.options')
      }
      const chosen = options.find((option) => option.key === correct)
      if (!chosen || !chosen.content.trim()) next.correct = t('library.create.errors.correct')
    }
    return next
  }

  async function fileSubjectUnder(target: LibraryFolder | undefined, subjectName: string) {
    if (!target || target.subjects.includes(subjectName)) return
    await updateFolder.mutateAsync({
      id: target.id,
      body: { subjects: [...target.subjects, subjectName] },
    })
  }

  function openCreated(kind: LibraryEntityKind, entity: ReviseableEntity, title: string) {
    const editable = kind === 'note' || kind === 'knowledge_card'
    openTab({
      id: `${entityTabKind(kind)}:${entity.id}`,
      kind: entityTabKind(kind),
      path: `${entityPath(kind, entity.id)}${editable ? '?edit=1' : ''}`,
      title,
    })
  }

  async function submit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault()
    const found = validate()
    setErrors(found)
    setFailure(null)
    if (Object.keys(found).length > 0) return
    const trimmedSubject = subject.trim()
    const targetFolder = mine.folders.find((item) => item.id === folderId)
    try {
      if (intent.kind === 'folder') {
        await createFolder.mutateAsync({ name: name.trim(), parent_id: intent.folderId ?? null })
      } else if (intent.kind === 'renameFolder' && folder) {
        await updateFolder.mutateAsync({ id: folder.id, body: { name: name.trim() } })
      } else if (intent.kind === 'subject' && folder) {
        await fileSubjectUnder(folder, name.trim())
      } else if (isContent) {
        const kind = intent.kind as LibraryEntityKind
        const data: Record<string, unknown> = { subject: trimmedSubject }
        let title = name.trim()
        if (isQuestion) {
          const kept = options.filter((option) => option.content.trim())
          const stemBlocks: ContentBlock[] = [{ type: 'markdown', text: stem.trim() }]
          const optionPayload: QuestionOption[] = kept.map((option) => ({
            key: option.key,
            content: option.content.trim(),
            linked_card_ids: [],
          }))
          data.stem_blocks = stemBlocks
          data.options = optionPayload
          data.answer = [correct]
          data.question_type = 'single_choice'
          if (explanation.trim()) {
            data.explanation_blocks = [{ type: 'markdown', text: explanation.trim() }]
          }
          if (examSetId) data.exam_set_id = examSetId
          title = stem.trim().slice(0, 60)
        } else {
          data.title = title
        }
        const entity = await createEntity.mutateAsync({ kind, data })
        await fileSubjectUnder(targetFolder, trimmedSubject)
        openCreated(kind, entity, title)
      }
      onClose()
    } catch (cause) {
      const report = extractValidationReport(cause)
      setFailure(
        report
          ? report.errors.map((item) => item.message).join(' ')
          : cause instanceof ApiError
            ? cause.message
            : t('common.errorGeneric'),
      )
    }
  }

  const heading = t(`library.create.heading.${intent.kind}`)

  return (
    <div
      className="fixed inset-0 z-50 flex items-end justify-center sm:items-center sm:p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby={`${formId}-heading`}
      data-no-swipe="true"
    >
      <button
        type="button"
        aria-label={t('common.close')}
        disabled={pending}
        onClick={onClose}
        className="rf-scrim fixed inset-0"
      />
      <form
        onSubmit={(event) => void submit(event)}
        noValidate
        className="relative z-10 flex max-h-[92dvh] w-full max-w-lg flex-col rounded-t-2xl border border-border bg-surface shadow-2xl sm:rounded-2xl"
      >
        <div className="flex items-start justify-between gap-3 px-5 pt-5">
          <div className="min-w-0">
            <h2 id={`${formId}-heading`} className="text-lg font-semibold text-ink">
              {heading}
            </h2>
            {isContent && (
              <p className="mt-1 text-sm text-ink-muted">{t('library.create.private')}</p>
            )}
          </div>
          <button
            type="button"
            disabled={pending}
            onClick={onClose}
            aria-label={t('common.close')}
            className="rf-icon-btn h-11 w-11 shrink-0"
          >
            <X className="h-5 w-5" />
          </button>
        </div>

        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
          {(needsName || needsTitle) && (
            <Field
              id={`${formId}-name`}
              label={needsTitle ? t('library.create.title') : t('library.create.name')}
              error={errors.name ?? errors.title}
            >
              <input
                id={`${formId}-name`}
                ref={firstFieldRef}
                value={name}
                onChange={(event) => setName(event.target.value)}
                className="rf-field"
                autoComplete="off"
                aria-invalid={Boolean(errors.name ?? errors.title)}
              />
            </Field>
          )}

          {isContent && (
            <Field
              id={`${formId}-subject`}
              label={t('library.create.subject')}
              hint={t('library.create.subjectHint')}
              error={errors.subject}
            >
              <input
                id={`${formId}-subject`}
                ref={needsTitle ? undefined : firstFieldRef}
                value={subject}
                onChange={(event) => setSubject(event.target.value)}
                list={`${formId}-subjects`}
                className="rf-field"
                autoComplete="off"
                aria-invalid={Boolean(errors.subject)}
              />
              <datalist id={`${formId}-subjects`}>
                {subjects.map((item) => (
                  <option key={item} value={item} />
                ))}
              </datalist>
            </Field>
          )}

          {isContent && mine.folders.length > 0 && (
            <Field id={`${formId}-folder`} label={t('library.create.folder')}>
              <select
                id={`${formId}-folder`}
                value={folderId}
                onChange={(event) => setFolderId(event.target.value)}
                className="rf-field"
              >
                <option value="">{t('library.create.noFolder')}</option>
                {mine.folders.map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.name}
                  </option>
                ))}
              </select>
            </Field>
          )}

          {isQuestion && (
            <>
              {myExams.length > 0 && (
                <Field id={`${formId}-exam`} label={t('library.create.examSet')}>
                  <select
                    id={`${formId}-exam`}
                    value={examSetId}
                    onChange={(event) => setExamSetId(event.target.value)}
                    className="rf-field"
                  >
                    <option value="">{t('library.create.noExam')}</option>
                    {myExams.map((exam) => (
                      <option key={exam.id} value={exam.id}>
                        {exam.title}
                      </option>
                    ))}
                  </select>
                </Field>
              )}
              <Field id={`${formId}-stem`} label={t('library.create.stem')} error={errors.stem}>
                <textarea
                  id={`${formId}-stem`}
                  rows={3}
                  value={stem}
                  onChange={(event) => setStem(event.target.value)}
                  className="rf-field min-h-24"
                  aria-invalid={Boolean(errors.stem)}
                />
              </Field>
              <fieldset className="space-y-2">
                <legend className="text-sm font-medium text-ink">
                  {t('library.create.options')}
                  <span className="ml-2 font-normal text-ink-muted">{t('library.create.single')}</span>
                </legend>
                {options.map((option) => (
                  <div key={option.key} className="flex items-center gap-2">
                    <label className="flex min-h-11 shrink-0 items-center gap-2 text-sm font-semibold text-ink">
                      <input
                        type="radio"
                        name={`${formId}-correct`}
                        checked={correct === option.key}
                        onChange={() => setCorrect(option.key)}
                        className="h-4 w-4 accent-[var(--color-accent)]"
                        aria-label={t('library.create.markCorrect', { key: option.key })}
                      />
                      {option.key}
                    </label>
                    <input
                      value={option.content}
                      onChange={(event) =>
                        setOptions((current) =>
                          current.map((item) =>
                            item.key === option.key ? { ...item, content: event.target.value } : item,
                          ),
                        )
                      }
                      aria-label={t('library.create.optionLabel', { key: option.key })}
                      className="rf-field min-w-0 flex-1"
                      autoComplete="off"
                    />
                    {options.length > 2 && (
                      <button
                        type="button"
                        onClick={() => {
                          setOptions((current) => current.filter((item) => item.key !== option.key))
                          if (correct === option.key) setCorrect(null)
                        }}
                        aria-label={t('library.create.removeOption', { key: option.key })}
                        className="rf-icon-btn h-11 w-11 shrink-0"
                      >
                        <Trash2 className="h-4 w-4" />
                      </button>
                    )}
                  </div>
                ))}
                {options.length < OPTION_KEYS.length && (
                  <button
                    type="button"
                    onClick={() =>
                      setOptions((current) => [...current, { key: nextKey(current), content: '' }])
                    }
                    className="rf-btn rf-btn-quiet rf-btn-sm"
                  >
                    <Plus className="h-4 w-4" />
                    {t('library.create.addOption')}
                  </button>
                )}
                {(errors.options || errors.correct) && (
                  <p className="text-sm text-bad">{errors.options ?? errors.correct}</p>
                )}
              </fieldset>
              <Field id={`${formId}-explanation`} label={t('library.create.explanation')}>
                <textarea
                  id={`${formId}-explanation`}
                  rows={2}
                  value={explanation}
                  onChange={(event) => setExplanation(event.target.value)}
                  className="rf-field"
                />
              </Field>
            </>
          )}

          {failure && <Notice tone="bad">{failure}</Notice>}
        </div>

        <div className="flex justify-end gap-2 border-t border-border px-5 py-3">
          <button type="button" onClick={onClose} disabled={pending} className="rf-btn rf-btn-quiet">
            {t('library.create.cancel')}
          </button>
          <button type="submit" disabled={pending} className="rf-btn rf-btn-primary">
            {intent.kind === 'renameFolder' ? t('library.create.save') : t('library.create.submit')}
          </button>
        </div>
      </form>
    </div>
  )
}

function Field({
  id,
  label,
  hint,
  error,
  children,
}: {
  id: string
  label: string
  hint?: string
  error?: string
  children: ReactNode
}) {
  return (
    <div className="space-y-1.5">
      <label htmlFor={id} className="block text-sm font-medium text-ink">
        {label}
      </label>
      {children}
      {error ? (
        <p className="text-sm text-bad">{error}</p>
      ) : hint ? (
        <p className="text-sm text-ink-muted">{hint}</p>
      ) : null}
    </div>
  )
}
