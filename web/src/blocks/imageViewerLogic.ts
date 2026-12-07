import { panLimit } from '../study/pinLogic.ts'

/**
 * Geometry and visibility rules for the enlarged picture viewer. The viewer
 * draws the pins itself, so these numbers and the CSS transform on the picture
 * have to describe the same rectangle; anything that reads a pin position must
 * go through `placedPoint`.
 */

export const MIN_SCALE = 1
export const MAX_SCALE = 4
/** One wheel or pinch notch. */
export const ZOOM_STEP = 0.35
/** One press of the zoom buttons. */
export const ZOOM_BUTTON_STEP = 0.5
/** An SVG without an intrinsic size reports zero; use a landscape default. */
const FALLBACK_ASPECT = 1.6

export interface Point {
  x: number
  y: number
}

export interface Size {
  width: number
  height: number
}

/** The picture's box inside the stage, in stage pixels. */
export interface PictureRect {
  left: number
  top: number
  width: number
  height: number
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value))
}

/** Keeps the zoom between 1x and 4x, at whole percent steps. */
export function clampScale(value: number): number {
  if (!Number.isFinite(value)) return MIN_SCALE
  return clamp(Number(value.toFixed(2)), MIN_SCALE, MAX_SCALE)
}

/** One zoom step from the current scale, never past the limits. */
export function stepScale(current: number, delta: number): number {
  return clampScale(current + delta)
}

/** The scale two fingers ask for: their distance now against the start. */
export function pinchScale(startScale: number, startDistance: number, distance: number): number {
  // A collapsed or cancelled touch reports no distance; keep the current zoom.
  if (distance <= 0) return clampScale(startScale)
  return clampScale(startScale * (distance / Math.max(1, startDistance)))
}

/** The picture fitted whole inside the stage, keeping its own ratio. */
export function fitPlate(natural: Size, stage: Size): Size {
  const aspect =
    natural.width > 0 && natural.height > 0 ? natural.width / natural.height : FALLBACK_ASPECT
  const width = Math.min(stage.width, stage.height * aspect)
  return { width, height: width / aspect }
}

/** How far the picture may move on each axis and still cover the stage. */
export function panLimits(plate: Size, stage: Size, scale: number): Point {
  return {
    x: panLimit(plate.width, stage.width, scale),
    y: panLimit(plate.height, stage.height, scale),
  }
}

/** Pulls a drag back inside the stage; an unchanged pan keeps its identity. */
export function clampPan(pan: Point, limits: Point): Point {
  const x = clamp(pan.x, -limits.x, limits.x) || 0
  const y = clamp(pan.y, -limits.y, limits.y) || 0
  return x === pan.x && y === pan.y ? pan : { x, y }
}

/** Where the zoomed and panned picture sits inside the stage. */
export function pictureRect(plate: Size, stage: Size, scale: number, pan: Point): PictureRect {
  const width = plate.width * scale
  const height = plate.height * scale
  return {
    left: (stage.width - width) / 2 + pan.x,
    top: (stage.height - height) / 2 + pan.y,
    width,
    height,
  }
}

/** A pin or label coordinate (0–1 of the picture) as a point in the stage. */
export function placedPoint(point: Point, rect: PictureRect): Point {
  return { x: rect.left + point.x * rect.width, y: rect.top + point.y * rect.height }
}

export interface PinOverlayOptions {
  /** Practice and exam mode hide every term, label and answer overlay. */
  hideTermsByMode?: boolean
  /** A locate question hides its pins until the answer is graded. */
  hidePinsByMode?: boolean
  /** The learner pressed the pins switch. */
  pinsHiddenByUser?: boolean
  /** The learner pressed the labels switch. */
  labelsShownByUser?: boolean
  hasOverlay?: boolean
  overlayShownByUser?: boolean
}

export interface PinOverlay {
  showPins: boolean
  showLabels: boolean
  showOverlay: boolean
  /** Whether the label and overlay switches may appear at all. */
  showTermControls: boolean
  /**
   * The "tap a pin" prompt and the selected pin's detail bar. Both explain a
   * pin, so they leave with the pins the learner hid and come back with them.
   */
  showPinInspection: boolean
  /** Whether the hide-pins switch may appear at all. */
  showPinSwitch: boolean
}

/**
 * What of a pin picture may be drawn. The learner's switches can only take
 * detail away: a mode that hides terms or pins wins over them, so the enlarged
 * viewer and the inline switches can never reveal an answer.
 */
export function pinOverlay(options: PinOverlayOptions = {}): PinOverlay {
  const {
    hideTermsByMode = false,
    hidePinsByMode = false,
    pinsHiddenByUser = false,
    labelsShownByUser = true,
    hasOverlay = false,
    overlayShownByUser = false,
  } = options
  const showPins = !hidePinsByMode && !pinsHiddenByUser
  const showTermControls = !hideTermsByMode
  return {
    showPins,
    showLabels: showTermControls && showPins && labelsShownByUser,
    showOverlay: showTermControls && hasOverlay && overlayShownByUser,
    showTermControls,
    showPinInspection: showTermControls && showPins,
    showPinSwitch: !hidePinsByMode,
  }
}
