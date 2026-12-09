import { Check, Plus, Trash2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type { ContentBlock, Pin } from '../api/types.ts'
import { PinStage } from '../triage/PinCalibrationBlock.tsx'
import { createPin } from './inlineEntityModel.ts'
import { EditIconButton, EditTextField, FloatingToolbar } from './InlineControls.tsx'

export function InlinePinsEditor({
  block,
  onChange,
  onDone,
}: {
  block: Extract<ContentBlock, { type: 'interactive_pins' }>
  onChange: (next: Extract<ContentBlock, { type: 'interactive_pins' }>) => void
  onDone: () => void
}) {
  const { t } = useTranslation()

  function updatePin(pinNo: number, patch: Partial<Pin>) {
    onChange({
      ...block,
      pins: block.pins.map((pin) => (pin.no === pinNo ? { ...pin, ...patch } : pin)),
    })
  }

  return (
    <div className="my-3">
      <FloatingToolbar>
        <span className="text-xs font-medium text-accent">{t('editor.inline.badge')}</span>
        <EditIconButton label={t('editor.inline.pinAdd')} onClick={() => onChange({ ...block, pins: [...block.pins, createPin(block.pins)].sort((a, b) => a.no - b.no) })}>
          <Plus className="h-4 w-4" />
        </EditIconButton>
        <EditIconButton label={t('editor.inline.done')} onClick={onDone}>
          <Check className="h-4 w-4" />
        </EditIconButton>
      </FloatingToolbar>
      <PinStage
        resourceId={block.resource_id}
        overlayResourceId={block.overlay_resource_id}
        pins={block.pins}
        onChange={(pins) => onChange({ ...block, pins })}
        footer={<span className="text-xs text-ink-muted">{t('editor.inline.pinTerm')}</span>}
      />
      <div className="mt-2 space-y-2">
        {block.pins.map((pin) => (
          <div
            key={pin.no}
            className="grid gap-2 rounded-block border border-border bg-surface p-3 sm:grid-cols-3"
          >
            <div className="flex items-center justify-between gap-2 sm:col-span-3">
              <span className="inline-flex h-11 min-w-11 items-center justify-center rounded-full bg-accent font-mono text-sm font-bold text-on-accent">
                {pin.no}
              </span>
              <EditIconButton
                label={t('editor.inline.pinDelete')}
                onClick={() =>
                  onChange({ ...block, pins: block.pins.filter((item) => item.no !== pin.no) })
                }
                danger
              >
                <Trash2 className="h-4 w-4" />
              </EditIconButton>
            </div>
            <EditTextField
              label={t('editor.inline.pinTerm')}
              value={pin.term_primary}
              onChange={(value) => updatePin(pin.no, { term_primary: value })}
            />
            <EditTextField
              label={t('editor.inline.pinSecondary')}
              value={pin.term_secondary ?? ''}
              onChange={(value) => updatePin(pin.no, { term_secondary: value || null })}
            />
            <EditTextField
              label={t('editor.inline.pinDetail')}
              value={pin.detail ?? ''}
              onChange={(value) => updatePin(pin.no, { detail: value || null })}
            />
          </div>
        ))}
        {block.pins.length === 0 && (
          <div className="rounded-block border border-dashed border-border px-3 py-6 text-center text-sm text-ink-muted">
            {t('editor.inline.empty')}
          </div>
        )}
      </div>
    </div>
  )
}
