import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { ApiError, extractValidationReport } from '../api/client'
import { entityKeys, useReviseEntity } from '../api/hooks/useEntities'
import type { ReviseEntityKind, ReviseableEntity, ValidationReport } from '../api/types.ts'
import { buildInlineReviseRequest, isEntityDirty } from './inlineEntityModel.ts'

/** Owns an editable draft, the revise request and conflict recovery. */
export function useInlineRevision<T extends ReviseableEntity>(original: T, kind: ReviseEntityKind) {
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

  async function save() {
    setError(null)
    setConflict(false)
    setSaved(null)
    setReport(null)
    try {
      const response = await revise.mutateAsync({
        kind,
        id: original.id,
        body: buildInlineReviseRequest(base, draft, publishNow, kind),
      })
      setBase(structuredClone(response.entity as T))
      setSaved(response.published ? t('editor.savedPublished') : t('editor.savedStaged'))
    } catch (cause) {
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
  }

  function reload() {
    setBase(original)
    setDraft(structuredClone(original))
    setConflict(false)
    setError(null)
    setSaved(null)
    void queryClient.refetchQueries({ queryKey: entityKeys.detail(kind, original.id) })
  }

  return {
    draft,
    setDraft,
    dirty,
    publishNow,
    setPublishNow,
    saving: revise.isPending,
    save,
    reload,
    error,
    conflict,
    saved,
    report,
  }
}
