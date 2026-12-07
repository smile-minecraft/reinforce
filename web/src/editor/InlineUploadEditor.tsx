import { AlertTriangle, ImagePlus, Square, Upload, X } from 'lucide-react'
import { useCallback, useEffect, useRef, useState, type DragEvent } from 'react'
import { useTranslation } from 'react-i18next'
import type { ContentBlock } from '../api/types.ts'
import { EditIconButton } from './InlineControls.tsx'
import { registerUploadLeaveGuard } from './uploadLeaveGuard.ts'
import { useImageUpload } from './useImageUpload.ts'
import {
  acceptedImageTypes,
  blockForUpload,
  firstImageFile,
  uploadErrorCopy,
  uploadTargetLabelKey,
  uploadTargetTitleKey,
  type UploadTarget,
} from './uploadModel.ts'

/**
 * The upload surface behind the "+" menu: pick, drop or paste one image, watch
 * it travel, then hand the finished block back to the content editor. Nothing
 * is inserted until the server has stored the file, so cancelling or failing
 * leaves no half-made block behind.
 */
export function InlineUploadEditor({
  target,
  canUpload,
  onInsert,
  onCancel,
}: {
  target: UploadTarget
  canUpload: boolean
  onInsert: (block: ContentBlock) => void
  onCancel: () => void
}) {
  const { t } = useTranslation()
  const { phase, progress, failure, start, cancel, reset } = useImageUpload()
  const inputRef = useRef<HTMLInputElement | null>(null)
  const [dragging, setDragging] = useState(false)
  const uploading = phase === 'uploading'
  const leaveQuestion = t('editor.upload.leaveConfirm')

  // Leaving mid-upload cancels it, so the learner is asked about the upload
  // itself instead of about unsaved changes that do not exist yet.
  useEffect(() => {
    if (!uploading) return
    return registerUploadLeaveGuard(leaveQuestion, cancel)
  }, [uploading, leaveQuestion, cancel])

  const submit = useCallback(
    async (file: File) => {
      const resource = await start(file)
      if (resource) onInsert(blockForUpload(target, resource.id))
    },
    [onInsert, start, target],
  )

  useEffect(() => {
    function handlePaste(event: ClipboardEvent) {
      if (uploading || !canUpload) return
      const file = firstImageFile(event.clipboardData?.files)
      if (!file) return
      event.preventDefault()
      void submit(file)
    }
    window.addEventListener('paste', handlePaste)
    return () => window.removeEventListener('paste', handlePaste)
  }, [canUpload, submit, uploading])

  function handleDrop(event: DragEvent<HTMLDivElement>) {
    event.preventDefault()
    setDragging(false)
    if (uploading || !canUpload) return
    const file = firstImageFile(event.dataTransfer?.files) ?? event.dataTransfer?.files?.[0] ?? null
    if (file) void submit(file)
  }

  function close() {
    cancel()
    onCancel()
  }

  function retry() {
    reset()
    inputRef.current?.click()
  }

  const errorCopy = failure ? uploadErrorCopy(failure) : null

  return (
    <div
      data-no-swipe="true"
      onDragOver={(event) => {
        event.preventDefault()
        if (!uploading && canUpload) setDragging(true)
      }}
      onDragLeave={() => setDragging(false)}
      onDrop={handleDrop}
      className={`rounded-xl border-2 border-dashed p-3 transition-colors ${
        dragging ? 'border-accent bg-accent-soft/50' : 'border-accent/50 bg-surface'
      }`}
    >
      {/* A plain header keeps the close and cancel controls above the sticky
          save bar instead of fighting it for the same stacking layer. */}
      <div className="mb-2 flex flex-wrap items-center gap-1.5 border-b border-accent/30 pb-1.5">
        <ImagePlus className="h-4 w-4 text-accent" />
        <span className="text-xs font-medium text-accent">
          {t(uploadTargetTitleKey(target))}
        </span>
        <span className="rf-meta">{t(uploadTargetLabelKey(target))}</span>
        <span className="ml-auto flex items-center gap-1.5">
          {uploading && (
            <EditIconButton label={t('editor.upload.cancel')} onClick={cancel}>
              <Square className="h-4 w-4" />
            </EditIconButton>
          )}
          <EditIconButton label={t('editor.upload.close')} onClick={close}>
            <X className="h-4 w-4" />
          </EditIconButton>
        </span>
      </div>

      {!canUpload ? (
        <div
          role="note"
          className="flex items-start gap-2 rounded-lg border border-warn/40 bg-warn-soft px-3 py-2.5 text-xs text-warn"
        >
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          <span>{t('editor.upload.noPermission')}</span>
        </div>
      ) : (
        <>
          {errorCopy && (
            <div
              role="alert"
              className="mb-2 flex flex-wrap items-start gap-2 rounded-lg border border-bad/40 bg-bad-soft px-3 py-2.5 text-xs text-bad"
            >
              <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
              <span className="min-w-0 flex-1">{t(errorCopy.key, errorCopy.values ?? {})}</span>
              <button
                type="button"
                onClick={retry}
                className="min-h-11 rounded-lg border border-bad/40 bg-surface px-2.5 text-xs font-medium text-bad hover:bg-subtle"
              >
                {t('editor.upload.retry')}
              </button>
            </div>
          )}

          {uploading ? (
            <div className="space-y-2 py-1.5">
              <div
                role="progressbar"
                aria-label={t('editor.upload.progressLabel')}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={Math.round(progress * 100)}
                className="h-2 w-full overflow-hidden rounded-full bg-subtle"
              >
                <div
                  className="h-full rounded-full bg-accent transition-[width] duration-150"
                  style={{ width: `${Math.max(4, Math.round(progress * 100))}%` }}
                />
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                <span className="text-ink" aria-live="polite">
                  {t('editor.upload.progress', { percent: Math.round(progress * 100) })}
                </span>
                <span className="text-ink-muted">{t('editor.upload.busy')}</span>
              </div>
            </div>
          ) : (
            <div className="flex flex-wrap items-center gap-2 py-0.5">
              <input
                ref={inputRef}
                type="file"
                accept={acceptedImageTypes()}
                aria-label={t('editor.upload.choose')}
                className="sr-only"
                onChange={(event) => {
                  const file = event.target.files?.[0] ?? null
                  event.target.value = ''
                  if (file) void submit(file)
                }}
              />
              <button
                type="button"
                onClick={() => inputRef.current?.click()}
                className="inline-flex min-h-11 items-center gap-2 rounded-lg bg-accent px-3 text-sm font-medium text-on-accent hover:bg-accent-hover"
              >
                <Upload className="h-4 w-4" />
                {t('editor.upload.choose')}
              </button>
              <p className="min-w-0 flex-1 text-xs text-ink-muted">
                {t('editor.upload.hint')} <span className="text-ink">{t('editor.upload.types')}</span>
              </p>
            </div>
          )}
        </>
      )}
    </div>
  )
}
