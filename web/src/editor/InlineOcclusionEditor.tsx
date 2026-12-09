import { Check, Plus, Trash2 } from 'lucide-react'
import { useRef, type PointerEvent as ReactPointerEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { resourceBlobUrl } from '../api/client'
import type { ContentBlock, OcclusionMask } from '../api/types.ts'
import { clamp01, roundCoord } from '../triage/pinAdjust.ts'
import { createMask } from './inlineEntityModel.ts'
import { EditIconButton, EditTextField, FloatingToolbar } from './InlineControls.tsx'

interface MaskDrag {
  maskIndex: number
  mode: 'move' | 'resize'
  pointerId: number
  startX: number
  startY: number
  original: OcclusionMask
  moved: boolean
}

const MIN_SIZE = 0.02

export function InlineOcclusionEditor({
  block,
  onChange,
  onDone,
}: {
  block: Extract<ContentBlock, { type: 'image_occlusion' }>
  onChange: (next: Extract<ContentBlock, { type: 'image_occlusion' }>) => void
  onDone: () => void
}) {
  const { t } = useTranslation()
  const imageRef = useRef<HTMLImageElement | null>(null)
  const dragRef = useRef<MaskDrag | null>(null)

  function stageRect() {
    const image = imageRef.current
    if (!image) return null
    const rect = image.getBoundingClientRect()
    return rect.width > 0 && rect.height > 0 ? rect : null
  }

  function updateMask(index: number, mask: OcclusionMask) {
    onChange({ ...block, masks: block.masks.map((item, i) => (i === index ? mask : item)) })
  }

  function handleDown(
    event: ReactPointerEvent<HTMLButtonElement>,
    index: number,
    mode: MaskDrag['mode'],
  ) {
    const mask = block.masks[index]
    if (!mask) return
    event.stopPropagation()
    event.currentTarget.setPointerCapture(event.pointerId)
    dragRef.current = {
      maskIndex: index,
      mode,
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      original: { group_id: mask.group_id, rect: { ...mask.rect } },
      moved: false,
    }
  }

  function handleMove(event: ReactPointerEvent<HTMLButtonElement>) {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    const rect = stageRect()
    if (!rect) return
    if (!drag.moved && Math.hypot(event.clientX - drag.startX, event.clientY - drag.startY) < 4) {
      return
    }
    drag.moved = true
    const dx = (event.clientX - drag.startX) / rect.width
    const dy = (event.clientY - drag.startY) / rect.height
    const source = drag.original.rect
    const next: OcclusionMask =
      drag.mode === 'move'
        ? {
            ...drag.original,
            rect: {
              ...source,
              x: roundCoord(Math.min(1 - source.w, Math.max(0, source.x + dx))),
              y: roundCoord(Math.min(1 - source.h, Math.max(0, source.y + dy))),
            },
          }
        : {
            ...drag.original,
            rect: {
              ...source,
              w: roundCoord(Math.min(1 - source.x, Math.max(MIN_SIZE, source.w + dx))),
              h: roundCoord(Math.min(1 - source.y, Math.max(MIN_SIZE, source.h + dy))),
            },
          }
    updateMask(drag.maskIndex, next)
  }

  function handleUp(event: ReactPointerEvent<HTMLButtonElement>) {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    event.stopPropagation()
    dragRef.current = null
  }

  return (
    <div className="my-3 rounded-block border border-accent bg-surface">
      <FloatingToolbar>
        <span className="text-xs font-medium text-accent">{t('editor.inline.badge')}</span>
        <EditIconButton
          label={t('editor.inline.maskAdd')}
          onClick={() => onChange({ ...block, masks: [...block.masks, createMask('group')] })}
        >
          <Plus className="h-4 w-4" />
        </EditIconButton>
        <EditIconButton label={t('editor.inline.done')} onClick={onDone}>
          <Check className="h-4 w-4" />
        </EditIconButton>
      </FloatingToolbar>

      <div className="relative select-none overflow-hidden bg-subtle/30">
        <img
          ref={imageRef}
          src={resourceBlobUrl(block.resource_id)}
          alt=""
          className="block h-auto w-full"
          draggable={false}
        />
        {block.masks.map((mask, index) => (
          <div key={`${mask.group_id}-${index}`}>
            <button
              type="button"
              aria-label={t('blocks.maskGroup', { group: mask.group_id })}
              onPointerDown={(event) => handleDown(event, index, 'move')}
              onPointerMove={handleMove}
              onPointerUp={handleUp}
              onPointerCancel={handleUp}
              style={{
                left: `${clamp01(mask.rect.x) * 100}%`,
                top: `${clamp01(mask.rect.y) * 100}%`,
                width: `${Math.max(MIN_SIZE, mask.rect.w) * 100}%`,
                height: `${Math.max(MIN_SIZE, mask.rect.h) * 100}%`,
                touchAction: 'none',
              }}
              className="absolute flex cursor-grab items-center justify-center rounded-block border-2 border-accent bg-accent text-on-accent shadow-sm active:cursor-grabbing"
            >
              <span className="truncate px-1 text-xs font-semibold">{mask.group_id}</span>
            </button>
            <button
              type="button"
              aria-label={t('editor.inline.maskResize', { group: mask.group_id })}
              onPointerDown={(event) => handleDown(event, index, 'resize')}
              onPointerMove={handleMove}
              onPointerUp={handleUp}
              onPointerCancel={handleUp}
              style={{
                left: `calc(${(mask.rect.x + mask.rect.w) * 100}% - 22px)`,
                top: `calc(${(mask.rect.y + mask.rect.h) * 100}% - 22px)`,
                touchAction: 'none',
              }}
              className="absolute h-11 w-11 cursor-nwse-resize rounded-full border-2 border-white bg-accent text-on-accent shadow"
            >
              ↘
            </button>
          </div>
        ))}
      </div>

      <div className="space-y-2 border-t border-border p-3">
        {block.masks.map((mask, index) => (
          <div
            key={`fields-${mask.group_id}-${index}`}
            className="grid gap-2 rounded-block border border-border bg-subtle/40 p-3 sm:grid-cols-5"
          >
            <EditTextField
              label={t('editor.inline.maskGroup')}
              value={mask.group_id}
              onChange={(value) => updateMask(index, { ...mask, group_id: value })}
            />
            {(
              [
                ['maskX', 'x', 100],
                ['maskY', 'y', 100],
                ['maskW', 'w', 100],
                ['maskH', 'h', 100],
              ] as const
            ).map(([key, field, scale]) => (
              <label key={field} className="block min-w-0 space-y-1 text-xs text-ink-muted">
                <span>{t(`editor.inline.${key}`)}</span>
                <input
                  type="number"
                  min={0}
                  max={100}
                  step={1}
                  aria-label={`${t(`editor.inline.${key}`)} ${mask.group_id}`}
                  value={Math.round(mask.rect[field] * scale)}
                  onChange={(event) => {
                    const value = clamp01(Number(event.target.value) / scale)
                    const rect = { ...mask.rect, [field]: value }
                    if (field === 'w' || field === 'h') {
                      rect[field] = Math.max(MIN_SIZE, value)
                    }
                    updateMask(index, { ...mask, rect })
                  }}
                  className="rf-inline-input min-h-11 w-full rounded-block border border-border bg-canvas px-2 text-sm text-ink"
                />
              </label>
            ))}
            <EditIconButton
              label={t('editor.inline.maskDelete')}
              onClick={() =>
                onChange({ ...block, masks: block.masks.filter((_, i) => i !== index) })
              }
              danger
            >
              <Trash2 className="h-4 w-4" />
            </EditIconButton>
          </div>
        ))}
        {block.masks.length === 0 && (
          <div className="rounded-block border border-dashed border-border px-3 py-6 text-center text-sm text-ink-muted">
            {t('editor.inline.empty')}
          </div>
        )}
      </div>
    </div>
  )
}
