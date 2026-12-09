import { useTranslation } from 'react-i18next'
import { UPLOAD_TARGETS, uploadTargetLabelKey, type UploadTarget } from './uploadModel.ts'

/**
 * The three image blocks in the "+" menu. Without upload rights they stay
 * visible but disabled, with the reason spelled out underneath, so the missing
 * capability is explained instead of silently absent.
 */
export function UploadTargetsMenu({
  canUpload,
  onPick,
}: {
  canUpload: boolean
  onPick: (target: UploadTarget) => void
}) {
  const { t } = useTranslation()
  return (
    <>
      {UPLOAD_TARGETS.map((target) => (
        <button
          key={target}
          type="button"
          role="menuitem"
          disabled={!canUpload}
          aria-disabled={!canUpload}
          title={canUpload ? undefined : t('editor.upload.noPermission')}
          onClick={() => {
            if (!canUpload) return
            onPick(target)
          }}
          className="rf-inline-icon-btn min-h-11 rounded-control border border-accent bg-accent-soft px-2.5 text-xs text-accent disabled:cursor-not-allowed disabled:border-border disabled:bg-canvas disabled:text-ink-muted disabled:opacity-60"
        >
          {t(uploadTargetLabelKey(target))}
        </button>
      ))}
      {!canUpload && (
        <p className="max-w-[18rem] basis-full px-1 pb-0.5 text-[11px] leading-snug text-ink-muted">
          {t('editor.upload.noPermission')}
        </p>
      )}
    </>
  )
}
