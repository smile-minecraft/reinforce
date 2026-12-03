import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { ApiError, extractValidationReport } from '../api/client'
import { entityKeys, useReviseEntity } from '../api/hooks/useEntities'
import type { ReviseEntityKind, ReviseableEntity, ValidationReport } from '../api/types.ts'
import { buildInlineReviseRequest, isEntityDirty } from './inlineEntityModel.ts'

/**
 * Persists an inline draft somewhere other than the entity revise endpoint.
 * Proposal drafts write through the proposal operations API, so the editors
 * stay identical and only the write path changes.
 */
export interface InlineSaveAdapter<T> {
  /** Writes the draft and resolves with the record the server now holds. */
  save: (draft: T) => Promise<T>
  /** Fetches the canonical record again after a conflict or a reload. */
  reload: () => void
  /** Proposal operations have no publish step, so the bar hides that choice. */
  publishable?: boolean
}

/** Owns an editable draft, the write request and conflict recovery. */
export function useInlineRevision<T extends ReviseableEntity>(
  original: T,
  kind: ReviseEntityKind,
  adapter?: InlineSaveAdapter<T>,
) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const revise = useReviseEntity()
  const [base, setBase] = useState<T>(original)
  const [draft, setDraft] = useState<T>(() => structuredClone(original))
  const [syncedOriginal, setSyncedOriginal] = useState(original)
  const [publishNow, setPublishNow] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [conflict, setConflict] = useState(false)
  const [saved, setSaved] = useState<string | null>(null)
  const [report, setReport] = useState<ValidationReport | null>(null)
  const [adapterPending, setAdapterPending] = useState(false)

  const dirty = isEntityDirty(base, draft)

  // A refetch while the user is typing must not clobber the draft. Once the
  // draft is clean, the latest server entity becomes the new baseline.
  if (syncedOriginal !== original) {
    setSyncedOriginal(original)
    if (!dirty) {
      setBase(original)
      setDraft(structuredClone(original))
    }
  }

  function handleSaveError(cause: unknown) {
    const validation = extractValidationReport(cause)
    if (validation) {
      setReport(validation)
      return
    }
    if (cause instanceof ApiError && cause.status === 409) {
      // Keep the draft: the learner can copy edits before reloading.
      setConflict(true)
      setError(t('editor.inline.conflictTitle'))
      return
    }
    setError(cause instanceof Error ? cause.message : t('common.errorGeneric'))
  }

  async function saveWithAdapter(save: InlineSaveAdapter<T>['save']) {
    // Saving an untouched draft must not write; the API replaces the whole
    // operation payload, so a redundant write would still bump the proposal.
    if (!dirty) {
      setSaved(t('editor.inline.noChanges'))
      return
    }
    setAdapterPending(true)
    try {
      setBase(structuredClone(await save(draft)))
      setSaved(t('editor.inline.saved'))
    } catch (cause) {
      handleSaveError(cause)
    } finally {
      setAdapterPending(false)
    }
  }

  async function save() {
    setError(null)
    setConflict(false)
    setSaved(null)
    setReport(null)
    if (adapter) {
      await saveWithAdapter(adapter.save)
      return
    }
    try {
      const response = await revise.mutateAsync({
        kind,
        id: original.id,
        body: buildInlineReviseRequest(base, draft, publishNow, kind),
      })
      setBase(structuredClone(response.entity as T))
      setSaved(response.published ? t('editor.savedPublished') : t('editor.savedStaged'))
    } catch (cause) {
      handleSaveError(cause)
    }
  }

  function reload() {
    setBase(original)
    setDraft(structuredClone(original))
    setConflict(false)
    setError(null)
    setSaved(null)
    if (adapter) adapter.reload()
    else void queryClient.refetchQueries({ queryKey: entityKeys.detail(kind, original.id) })
  }

  return {
    draft,
    setDraft,
    dirty,
    publishNow,
    setPublishNow,
    canPublish: adapter ? (adapter.publishable ?? true) : true,
    saving: adapter ? adapterPending : revise.isPending,
    save,
    reload,
    error,
    conflict,
    saved,
    report,
  }
}
