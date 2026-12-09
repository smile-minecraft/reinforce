import { AlertCircle, Check, GripHorizontal, Layers, Loader2, Tag } from 'lucide-react'
import { useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { extractValidationReport, resourceBlobUrl } from '../api/client'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import { useAdjustProposalPins } from '../api/hooks/useProposals'
import type { Pin, PinAdjustTarget, ValidationReport } from '../api/types'
import {
  applyPinDrag,
  beginPinDrag,
  draggedPoint,
  hasDragThreshold,
  normalizedPoint,
  rollbackPinDrag,
  type PinDragSession,
  type PinDragTarget,
} from './pinAdjust.ts'

export interface PinChange {
  pinNo: number
  target: PinDragTarget
  snapshot: Pin[]
}

/**
 * The presentation and pointer behaviour of the pin stage, with no proposal
 * or API coupling. Inline card editing binds it to a draft; triage binds it to
 * the proposal pins API through PinCalibrationBlock below.
 */
export function PinStage({
  resourceId,
  overlayResourceId,
  pins,
  readOnly = false,
  onChange,
  onCommit,
  hint,
  footer,
}: {
  resourceId: string
  overlayResourceId: string | null
  pins: Pin[]
  readOnly?: boolean
  onChange?: (pins: Pin[]) => void
  onCommit?: (pins: Pin[], change: PinChange) => void
  hint?: string
  footer?: ReactNode
}) {
  const { t } = useTranslation()
  const imgRef = useRef<HTMLImageElement | null>(null)
  const dragRef = useRef<PinDragSession | null>(null)
  const [draggingPinNo, setDraggingPinNo] = useState<number | null>(null)
  const [selectedNo, setSelectedNo] = useState<number | null>(pins.length > 0 ? pins[0].no : null)
  const [showOverlay, setShowOverlay] = useState(false)
  const [showLabels, setShowLabels] = useState(true)

  const selectedPin = pins.find((pin) => pin.no === selectedNo) ?? pins[0] ?? null

  function stageRect() {
    const img = imgRef.current
    if (!img) return null
    const rect = img.getBoundingClientRect()
    return { left: rect.left, top: rect.top, width: rect.width, height: rect.height }
  }

  function handleHandlePointerDown(
    e: ReactPointerEvent<HTMLButtonElement>,
    pinNo: number,
    target: PinDragTarget,
  ) {
    e.stopPropagation()
    setSelectedNo(pinNo)
    if (readOnly) return
    const rect = stageRect()
    const point = rect ? normalizedPoint(rect, e.clientX, e.clientY) : null
    if (!point) return
    const drag = beginPinDrag(pins, pinNo, target, e.pointerId, e.clientX, e.clientY, point)
    if (!drag) return
    e.currentTarget.setPointerCapture(e.pointerId)
    dragRef.current = drag
    setDraggingPinNo(pinNo)
  }

  function handleHandlePointerMove(e: ReactPointerEvent<HTMLButtonElement>) {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== e.pointerId) return
    e.stopPropagation()
    if (!drag.moved) {
      if (!hasDragThreshold(drag, e.clientX, e.clientY)) return
      drag.moved = true
    }
    const rect = stageRect()
    const point = rect ? draggedPoint(drag, rect, e.clientX, e.clientY) : null
    if (point) onChange?.(applyPinDrag(pins, drag, point))
  }

  function handleHandlePointerUp(e: ReactPointerEvent<HTMLButtonElement>) {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== e.pointerId) return
    e.stopPropagation()
    dragRef.current = null
    setDraggingPinNo(null)
    if (!drag.moved) return
    const rect = stageRect()
    const point = rect ? draggedPoint(drag, rect, e.clientX, e.clientY) : null
    const updated = point ? applyPinDrag(pins, drag, point) : pins
    if (updated !== pins) {
      onChange?.(updated)
      onCommit?.(updated, { pinNo: drag.pinNo, target: drag.target, snapshot: drag.snapshot })
    }
  }

  function handleHandlePointerCancel(e: ReactPointerEvent<HTMLButtonElement>) {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== e.pointerId) return
    e.stopPropagation()
    dragRef.current = null
    setDraggingPinNo(null)
    if (drag.moved) onChange?.(rollbackPinDrag(pins, drag))
  }

  return (
    <div
      data-no-swipe="true"
      className="my-3 overflow-hidden rounded-block border border-border bg-surface"
    >
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-subtle/60 px-3 py-2">
        <div className="flex flex-wrap items-center gap-2">
          {overlayResourceId && (
            <button
              type="button"
              onClick={() => setShowOverlay((value) => !value)}
              aria-pressed={showOverlay}
              className={`inline-flex min-h-11 items-center gap-1.5 rounded-control border px-3 text-xs font-medium transition-colors ${
                showOverlay
                  ? 'border-accent bg-accent-soft text-accent'
                  : 'border-border bg-surface text-ink hover:bg-subtle'
              }`}
            >
              <Layers className="h-3.5 w-3.5" />
              <span>{showOverlay ? t('blocks.pinsOverlayOn') : t('blocks.pinsOverlayOff')}</span>
            </button>
          )}
          <button
            type="button"
            onClick={() => setShowLabels((value) => !value)}
            aria-pressed={showLabels}
            className={`inline-flex min-h-11 items-center gap-1.5 rounded-control border px-3 text-xs font-medium transition-colors ${
              showLabels
                ? 'border-accent bg-accent-soft text-accent'
                : 'border-border bg-surface text-ink hover:bg-subtle'
            }`}
          >
            <Tag className="h-3.5 w-3.5" />
            <span>{showLabels ? t('blocks.pinsLabelsOn') : t('blocks.pinsLabelsOff')}</span>
          </button>
          {hint && <span className="text-xs text-ink-muted">{hint}</span>}
        </div>
        {footer}
      </div>

      <div className="relative select-none overflow-hidden bg-subtle/30">
        <img
          ref={imgRef}
          src={resourceBlobUrl(resourceId)}
          alt=""
          className="block h-auto w-full"
          draggable={false}
        />
        {overlayResourceId && showOverlay && (
          <img
            src={resourceBlobUrl(overlayResourceId)}
            alt=""
            className="pointer-events-none absolute inset-0 h-full w-full object-fill opacity-70"
            draggable={false}
          />
        )}

        {showLabels && (
          <svg
            viewBox="0 0 100 100"
            preserveAspectRatio="none"
            className="pointer-events-none absolute inset-0 h-full w-full"
          >
            {pins.map((pin) => {
              const active = selectedPin?.no === pin.no || draggingPinNo === pin.no
              return (
                <line
                  key={`line-${pin.no}`}
                  x1={pin.x * 100}
                  y1={pin.y * 100}
                  x2={pin.label_x * 100}
                  y2={pin.label_y * 100}
                  stroke={active ? 'var(--rf-accent)' : 'currentColor'}
                  strokeOpacity={active ? 0.95 : 0.5}
                  strokeWidth={active ? '0.6' : '0.4'}
                  strokeDasharray="1.2 0.8"
                />
              )
            })}
          </svg>
        )}

        {showLabels &&
          pins.map((pin) => {
            const active = selectedPin?.no === pin.no
            const dragging = draggingPinNo === pin.no
            return (
              <button
                key={`label-${pin.no}`}
                type="button"
                onPointerDown={(e) => handleHandlePointerDown(e, pin.no, 'label')}
                onPointerMove={handleHandlePointerMove}
                onPointerUp={handleHandlePointerUp}
                onPointerCancel={handleHandlePointerCancel}
                style={{
                  left: `${pin.label_x * 100}%`,
                  top: `${pin.label_y * 100}%`,
                  touchAction: readOnly ? 'auto' : 'none',
                }}
                className={`absolute flex min-h-11 -translate-x-1/2 -translate-y-1/2 items-center gap-1 rounded-control border px-2 py-0.5 text-xs font-medium shadow-sm ${
                  readOnly ? 'cursor-pointer' : 'cursor-grab active:cursor-grabbing'
                } ${
                  dragging
                    ? 'z-30 scale-105 border-accent bg-accent text-on-accent ring-2 ring-accent/40'
                    : active
                      ? 'z-20 border-accent bg-accent text-on-accent'
                      : 'z-10 border-border bg-surface/95 text-ink hover:border-accent'
                }`}
              >
                {!readOnly && <GripHorizontal className="h-3 w-3 opacity-70" />}
                <span className="font-mono opacity-80">{pin.no}</span>
                <span className="max-w-32 truncate">{pin.term_primary}</span>
              </button>
            )
          })}

        {/* 44px touch target for every pin tip. */}
        {pins.map((pin) => {
          const active = selectedPin?.no === pin.no
          const dragging = draggingPinNo === pin.no
          return (
            <button
              key={`pin-${pin.no}`}
              type="button"
              onPointerDown={(e) => handleHandlePointerDown(e, pin.no, 'tip')}
              onPointerMove={handleHandlePointerMove}
              onPointerUp={handleHandlePointerUp}
              onPointerCancel={handleHandlePointerCancel}
              style={{
                left: `${pin.x * 100}%`,
                top: `${pin.y * 100}%`,
                touchAction: readOnly ? 'auto' : 'none',
              }}
              aria-label={t('blocks.pinSelected', { no: pin.no })}
              aria-pressed={active}
              className={`group absolute flex h-11 w-11 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full ${
                dragging ? 'z-30' : 'z-20'
              } ${readOnly ? 'cursor-pointer' : 'cursor-grab active:cursor-grabbing'}`}
            >
              <span
                className={`flex h-7 w-7 items-center justify-center rounded-full border-2 font-mono text-xs font-bold shadow transition-transform ${
                  dragging
                    ? 'scale-125 border-white bg-accent text-on-accent ring-4 ring-accent/40'
                    : active
                      ? 'scale-110 border-white bg-accent text-on-accent ring-2 ring-accent/40'
                      : 'border-white bg-ink text-canvas group-hover:scale-105'
                }`}
              >
                {pin.no}
              </span>
            </button>
          )
        })}
      </div>

      {selectedPin && (
        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border bg-surface px-4 py-3 text-xs">
          <div className="flex flex-wrap items-baseline gap-2">
            <span className="inline-flex h-5 w-5 items-center justify-center rounded-full bg-accent font-mono text-xs font-bold text-on-accent">
              {selectedPin.no}
            </span>
            <span className="font-semibold text-ink">{selectedPin.term_primary}</span>
            {selectedPin.term_secondary && (
              <span className="text-ink-muted">{selectedPin.term_secondary}</span>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2 font-mono text-xs text-ink-muted">
            <span className="rounded-control bg-subtle px-2 py-0.5">
              {t('triage.pins.tipCoords', {
                x: selectedPin.x.toFixed(3),
                y: selectedPin.y.toFixed(3),
              })}
            </span>
            <span className="rounded-control bg-subtle px-2 py-0.5">
              {t('triage.pins.labelCoords', {
                x: selectedPin.label_x.toFixed(3),
                y: selectedPin.label_y.toFixed(3),
              })}
            </span>
          </div>
        </div>
      )}
    </div>
  )
}

/** Triage wrapper: persists each drag through the proposal pins endpoint. */
export function PinCalibrationBlock({
  proposalId,
  target,
  resourceId,
  overlayResourceId,
  pins,
  readOnly = false,
  onValidationError,
}: {
  proposalId: string
  target: PinAdjustTarget
  resourceId: string
  overlayResourceId: string | null
  pins: Pin[]
  readOnly?: boolean
  onValidationError?: (report: ValidationReport) => void
}) {
  const { t } = useTranslation()
  const adjustPins = useAdjustProposalPins()
  const pendingSaves = useRef(0)
  const saveFailed = useRef(false)
  const [overridePins, setOverridePins] = useState<Pin[] | null>(null)
  const [saveState, setSaveState] = useState<'idle' | 'saving' | 'saved' | 'error'>('idle')
  const [errorMessage, setErrorMessage] = useState<string | null>(null)

  const activePins = overridePins ?? pins

  function dropLocalCopyWhenIdle() {
    if (pendingSaves.current === 0) setOverridePins(null)
  }

  async function commitPinUpdate(updatedPin: Pin, snapshot: Pin[]) {
    if (pendingSaves.current === 0) saveFailed.current = false
    pendingSaves.current += 1
    setSaveState('saving')
    setErrorMessage(null)
    try {
      await adjustPins.mutateAsync({
        id: proposalId,
        body: {
          resource_id: resourceId,
          target,
          pins: [
            {
              no: updatedPin.no,
              x: updatedPin.x,
              y: updatedPin.y,
              label_x: updatedPin.label_x,
              label_y: updatedPin.label_y,
            },
          ],
        },
      })
    } catch (err) {
      const previous = snapshot.find((pin) => pin.no === updatedPin.no)
      setOverridePins((current) =>
        (current ?? snapshot).map((pin) => (pin.no === updatedPin.no && previous ? previous : pin)),
      )
      saveFailed.current = true
      setSaveState('error')
      const report = extractValidationReport(err)
      if (report && onValidationError) onValidationError(report)
      setErrorMessage(localizedErrorMessage(err, asApiErrorTranslator(t)))
    } finally {
      pendingSaves.current -= 1
      if (pendingSaves.current === 0 && !saveFailed.current) setSaveState('saved')
      dropLocalCopyWhenIdle()
    }
  }

  function handleCommit(updated: Pin[], change: PinChange) {
    const updatedPin = updated.find((pin) => pin.no === change.pinNo)
    if (updatedPin) void commitPinUpdate(updatedPin, change.snapshot)
  }

  const footer = (
    <div className="flex items-center gap-2 text-xs">
      {saveState === 'saving' && (
        <span className="inline-flex items-center gap-1 font-medium text-accent">
          <Loader2 className="h-3.5 w-3.5 animate-spin" />
          {t('triage.pins.saving')}
        </span>
      )}
      {saveState === 'saved' && (
        <span className="inline-flex items-center gap-1 font-medium text-ok">
          <Check className="h-3.5 w-3.5" />
          {t('triage.pins.saved')}
        </span>
      )}
      {saveState === 'idle' && (
        <span className="text-ink-muted">
          {readOnly ? t('triage.pins.readOnly') : t('triage.pins.calibrateHint')}
        </span>
      )}
    </div>
  )

  return (
    <div>
      {saveState === 'error' && errorMessage && (
        <div
          role="alert"
          className="mb-2 flex items-center gap-2 rounded-block border border-bad/30 bg-bad-soft px-3 py-2 text-xs text-bad"
        >
          <AlertCircle className="h-4 w-4 shrink-0" />
          <span>
            {t('triage.pins.saveError')} ({errorMessage})
          </span>
        </div>
      )}
      <PinStage
        resourceId={resourceId}
        overlayResourceId={overlayResourceId}
        pins={activePins}
        readOnly={readOnly}
        onChange={setOverridePins}
        onCommit={handleCommit}
        footer={footer}
      />
    </div>
  )
}
