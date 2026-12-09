import { ImageOff, RotateCcw, X, ZoomIn, ZoomOut } from 'lucide-react'
import {
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from 'react'
import { createPortal } from 'react-dom'
import { useTranslation } from 'react-i18next'
import {
  MAX_SCALE,
  MIN_SCALE,
  ZOOM_BUTTON_STEP,
  ZOOM_STEP,
  clampPan,
  clampScale,
  fitPlate,
  panLimits,
  pictureRect,
  pinchScale,
  placedPoint,
  stepScale,
  type Point,
  type Size,
} from '../blocks/imageViewerLogic'

export interface ViewerPin {
  no: number
  x: number
  y: number
  label_x: number
  label_y: number
  term_primary: string
}

function distance(a: Point, b: Point): number {
  return Math.hypot(a.x - b.x, a.y - b.y)
}

/**
 * Full-screen picture viewer. The pins are drawn from `placedPoint`, the same
 * geometry that sizes the picture, so they stay on their spot at every zoom.
 */
export function ImageLightbox({
  src,
  alt = '',
  overlaySrc = null,
  pins = [],
  showPins = false,
  showLabels = false,
  showOverlay = false,
  selectedNo = null,
  onSelectPin,
  controls = null,
  onClose,
  returnFocusTo = null,
}: {
  src: string
  alt?: string
  overlaySrc?: string | null
  pins?: ViewerPin[]
  showPins?: boolean
  showLabels?: boolean
  showOverlay?: boolean
  selectedNo?: number | null
  onSelectPin?: (no: number) => void
  /** Extra switches shared with the inline picture, e.g. hiding the pins. */
  controls?: ReactNode
  onClose: () => void
  /** The button that opened the viewer, focused again once it closes. */
  returnFocusTo?: HTMLElement | null
}) {
  const { t } = useTranslation()
  const dialogRef = useRef<HTMLDivElement | null>(null)
  const stageRef = useRef<HTMLDivElement | null>(null)
  const closeRef = useRef<HTMLButtonElement | null>(null)
  const pointersRef = useRef<Map<number, Point>>(new Map())
  const pinchStartRef = useRef<{ dist: number; scale: number } | null>(null)
  const dragStartRef = useRef<{
    pointerId: number
    startX: number
    startY: number
    originPan: Point
  } | null>(null)

  const [scale, setScale] = useState(MIN_SCALE)
  const [pan, setPan] = useState<Point>({ x: 0, y: 0 })
  const [stage, setStage] = useState<Size>({ width: 0, height: 0 })
  const [natural, setNatural] = useState<Size | null>(null)
  const [loadFailed, setLoadFailed] = useState(false)

  const plate = useMemo(() => (natural ? fitPlate(natural, stage) : null), [natural, stage])
  // A shorter window can leave the picture over the edge; clamping while
  // drawing keeps it inside without a second render pass.
  const viewPan = plate ? clampPan(pan, panLimits(plate, stage, scale)) : pan
  const rect = plate ? pictureRect(plate, stage, scale, viewPan) : null

  useEffect(() => {
    const previousOverflow = document.body.style.overflow
    document.body.style.overflow = 'hidden'
    closeRef.current?.focus()
    return () => {
      document.body.style.overflow = previousOverflow
      returnFocusTo?.focus()
    }
  }, [returnFocusTo])

  useLayoutEffect(() => {
    const stageEl = stageRef.current
    if (!stageEl) return
    const measure = () => setStage({ width: stageEl.clientWidth, height: stageEl.clientHeight })
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(stageEl)
    return () => observer.disconnect()
  }, [])

  function applyView(nextScale: number, nextPan: Point) {
    if (!plate) return
    const next = clampScale(nextScale)
    setScale(next)
    setPan(clampPan(nextPan, panLimits(plate, stage, next)))
  }

  function zoomBy(delta: number) {
    applyView(stepScale(scale, delta), viewPan)
  }

  function resetView() {
    setScale(MIN_SCALE)
    setPan({ x: 0, y: 0 })
  }

  function handlePointerDown(event: ReactPointerEvent<HTMLDivElement>) {
    // A tap on a pin or a label belongs to that button, not to the pan.
    if ((event.target as HTMLElement).closest('button')) return
    event.currentTarget.setPointerCapture(event.pointerId)
    pointersRef.current.set(event.pointerId, { x: event.clientX, y: event.clientY })

    if (pointersRef.current.size === 2) {
      const [first, second] = Array.from(pointersRef.current.values())
      pinchStartRef.current = { dist: Math.max(1, distance(first, second)), scale }
      dragStartRef.current = null
    } else if (pointersRef.current.size === 1) {
      dragStartRef.current = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startY: event.clientY,
        originPan: viewPan,
      }
    }
  }

  function handlePointerMove(event: ReactPointerEvent<HTMLDivElement>) {
    if (!pointersRef.current.has(event.pointerId)) return
    pointersRef.current.set(event.pointerId, { x: event.clientX, y: event.clientY })

    if (pointersRef.current.size === 2 && pinchStartRef.current) {
      const [first, second] = Array.from(pointersRef.current.values())
      applyView(
        pinchScale(pinchStartRef.current.scale, pinchStartRef.current.dist, distance(first, second)),
        viewPan,
      )
      return
    }

    const drag = dragStartRef.current
    if (drag && drag.pointerId === event.pointerId) {
      applyView(scale, {
        x: drag.originPan.x + (event.clientX - drag.startX),
        y: drag.originPan.y + (event.clientY - drag.startY),
      })
    }
  }

  function releasePointer(pointerId: number) {
    pointersRef.current.delete(pointerId)
    if (pointersRef.current.size < 2) pinchStartRef.current = null
    if (dragStartRef.current?.pointerId === pointerId) dragStartRef.current = null
  }

  const handleWheel = useEffectEvent((event: WheelEvent) => {
    event.preventDefault()
    applyView(stepScale(scale, event.deltaY < 0 ? ZOOM_STEP : -ZOOM_STEP), viewPan)
  })

  // React registers wheel listeners as passive, which ignores preventDefault
  // and lets the browser zoom the whole page instead.
  useEffect(() => {
    const stageEl = stageRef.current
    if (!stageEl) return
    const listener = (event: WheelEvent) => handleWheel(event)
    stageEl.addEventListener('wheel', listener, { passive: false })
    return () => stageEl.removeEventListener('wheel', listener)
  }, [])

  const closeLightbox = useEffectEvent(() => onClose())

  useEffect(() => {
    const listener = (event: KeyboardEvent) => {
      if (event.key === 'Escape') closeLightbox()
    }
    document.addEventListener('keydown', listener)
    return () => document.removeEventListener('keydown', listener)
  }, [])

  // Keeps Tab inside the dialog while it covers the page.
  function handleKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    if (event.key !== 'Tab') return
    const dialog = dialogRef.current
    if (!dialog) return
    const focusable = Array.from(
      dialog.querySelectorAll<HTMLElement>(
        'button:not([disabled]), a[href], input:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    )
    if (focusable.length === 0) return
    const first = focusable[0]
    const last = focusable[focusable.length - 1]
    const active = document.activeElement
    if (event.shiftKey && (active === first || !dialog.contains(active))) {
      event.preventDefault()
      last.focus()
    } else if (!event.shiftKey && active === last) {
      event.preventDefault()
      first.focus()
    }
  }

  const pinButton = (pin: ViewerPin, point: Point) => {
    const active = selectedNo === pin.no
    return (
      <button
        key={`pin-${pin.no}`}
        type="button"
        onClick={() => onSelectPin?.(pin.no)}
        aria-label={t('blocks.pinSelected', { no: pin.no })}
        aria-pressed={active}
        style={{ left: point.x, top: point.y }}
        className="pointer-events-auto absolute z-20 flex h-11 w-11 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full"
      >
        <span
          className={`flex h-7 w-7 items-center justify-center rounded-full border-2 font-mono text-xs font-bold shadow ${
            active
              ? 'border-white bg-accent text-on-accent ring-2 ring-accent/40'
              : 'border-white bg-ink text-canvas'
          }`}
        >
          {pin.no}
        </span>
      </button>
    )
  }

  return createPortal(
    <div
      ref={dialogRef}
      role="dialog"
      aria-modal="true"
      aria-label={t('imageViewer.title')}
      onKeyDown={handleKeyDown}
      className="fixed inset-0 z-50 flex flex-col bg-canvas/95 backdrop-blur-sm"
    >
      <div className="flex flex-wrap items-center justify-between gap-1.5 border-b border-border bg-surface px-2 py-1.5">
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => zoomBy(-ZOOM_BUTTON_STEP)}
            disabled={scale <= MIN_SCALE}
            aria-label={t('imageViewer.zoomOut')}
            className="flex min-h-11 min-w-11 items-center justify-center rounded-control border border-border bg-surface text-ink hover:bg-subtle disabled:opacity-40"
          >
            <ZoomOut className="h-4 w-4" />
          </button>
          <span className="min-w-14 text-center font-mono text-xs text-ink-muted">
            {t('imageViewer.zoomLevel', { percent: Math.round(scale * 100) })}
          </span>
          <button
            type="button"
            onClick={() => zoomBy(ZOOM_BUTTON_STEP)}
            disabled={scale >= MAX_SCALE}
            aria-label={t('imageViewer.zoomIn')}
            className="flex min-h-11 min-w-11 items-center justify-center rounded-control border border-border bg-surface text-ink hover:bg-subtle disabled:opacity-40"
          >
            <ZoomIn className="h-4 w-4" />
          </button>
          <button
            type="button"
            onClick={resetView}
            disabled={scale === MIN_SCALE && viewPan.x === 0 && viewPan.y === 0}
            className="inline-flex min-h-11 items-center gap-1.5 rounded-control border border-border bg-surface px-3 text-xs font-medium text-ink hover:bg-subtle disabled:opacity-40"
          >
            <RotateCcw className="h-3.5 w-3.5" />
            <span>{t('imageViewer.zoomReset')}</span>
          </button>
        </div>

        <div className="flex flex-wrap items-center justify-end gap-1.5">
          {controls}
          <button
            ref={closeRef}
            type="button"
            onClick={onClose}
            aria-label={t('common.close')}
            className="flex min-h-11 min-w-11 items-center justify-center rounded-control border border-border bg-surface text-ink hover:bg-subtle"
          >
            <X className="h-5 w-5" />
          </button>
        </div>
      </div>

      <div
        ref={stageRef}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={(event) => releasePointer(event.pointerId)}
        onPointerCancel={(event) => releasePointer(event.pointerId)}
        className="relative flex min-h-0 flex-1 touch-none items-center justify-center overflow-hidden select-none"
      >
        {loadFailed && (
          <div
            role="alert"
            className="flex flex-col items-center gap-2 p-6 text-center text-sm text-ink-muted"
          >
            <ImageOff className="h-6 w-6" />
            <span>{t('blocks.imageLoadFailed')}</span>
          </div>
        )}

        {/* The picture is transformed; the pins are laid out from the same
            rectangle, so they stay on their spot at 1x, 2x and 4x. */}
        <div
          style={{
            width: plate?.width ?? 0,
            height: plate?.height ?? 0,
            visibility: plate ? 'visible' : 'hidden',
            transform: `translate3d(${viewPan.x}px, ${viewPan.y}px, 0) scale(${scale})`,
            transformOrigin: 'center center',
          }}
          className="relative"
        >
          <img
            src={src}
            alt={alt}
            draggable={false}
            onLoad={(event) => {
              const { naturalWidth, naturalHeight } = event.currentTarget
              setNatural({ width: naturalWidth, height: naturalHeight })
              setLoadFailed(false)
            }}
            onError={() => setLoadFailed(true)}
            className="block h-full w-full"
          />
          {showOverlay && overlaySrc && (
            <img
              src={overlaySrc}
              alt=""
              draggable={false}
              className="pointer-events-none absolute inset-0 h-full w-full object-fill opacity-70"
            />
          )}
        </div>

        {rect && (
          <>
            {showLabels && (
              <svg
                className="pointer-events-none absolute inset-0 h-full w-full"
                aria-hidden="true"
              >
                {pins.map((pin) => {
                  const from = placedPoint({ x: pin.x, y: pin.y }, rect)
                  const to = placedPoint({ x: pin.label_x, y: pin.label_y }, rect)
                  return (
                    <line
                      key={`line-${pin.no}`}
                      x1={from.x}
                      y1={from.y}
                      x2={to.x}
                      y2={to.y}
                      stroke={selectedNo === pin.no ? 'var(--rf-accent)' : 'var(--rf-ink)'}
                      strokeOpacity={selectedNo === pin.no ? 0.9 : 0.45}
                      strokeWidth={1.5}
                      strokeDasharray="6 4"
                    />
                  )
                })}
              </svg>
            )}

            <div className="pointer-events-none absolute inset-0">
              {showLabels &&
                pins.map((pin) => {
                  const point = placedPoint({ x: pin.label_x, y: pin.label_y }, rect)
                  const active = selectedNo === pin.no
                  return (
                    <button
                      key={`label-${pin.no}`}
                      type="button"
                      onClick={() => onSelectPin?.(pin.no)}
                      style={{ left: point.x, top: point.y }}
                      className={`pointer-events-auto absolute -translate-x-1/2 -translate-y-1/2 rounded-control border px-2 py-0.5 text-xs font-medium whitespace-nowrap shadow-sm ${
                        active
                          ? 'z-20 border-accent bg-accent text-on-accent'
                          : 'z-10 border-border bg-surface/95 text-ink'
                      }`}
                    >
                      <span className="mr-1 font-mono opacity-80">{pin.no}</span>
                      {pin.term_primary}
                    </button>
                  )
                })}

              {showPins &&
                pins.map((pin) =>
                  pinButton(pin, placedPoint({ x: pin.x, y: pin.y }, rect)),
                )}
            </div>
          </>
        )}
      </div>

      <p className="border-t border-border bg-surface px-3 py-1.5 text-center text-xs text-ink-muted">
        {t('imageViewer.hint')}
      </p>
    </div>,
    document.body,
  )
}
