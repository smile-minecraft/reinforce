/**
 * The demo water phase diagram, defined once.
 *
 * Every position the demo data uses on this picture comes from the named
 * points below: the base SVG, the answer-key overlay, the pins, the
 * occlusion masks, the source anchors and the explanation text. Points are in
 * SVG view units (x grows to the right with temperature, y grows downward, so
 * pressure grows upward); pins and masks use the same points divided by the
 * view size.
 */

export interface PhasePoint {
  x: number
  y: number
}

/** A quadratic Bézier from `start` through the pull of `control` to `end`. */
export interface PhaseCurve {
  start: PhasePoint
  control: PhasePoint
  end: PhasePoint
}

export interface NormalizedRect {
  x: number
  y: number
  w: number
  h: number
}

export const PHASE_VIEW = { width: 800, height: 500 } as const

/** The plot area inside the axes. */
export const PHASE_AXES = { left: 90, right: 740, top: 50, bottom: 430 } as const

/** Solid, liquid and vapor coexist here; all three boundaries meet at it. */
export const TRIPLE_POINT: PhasePoint = { x: 300, y: 300 }

/** The vaporization curve ends here; past it liquid and vapor are one fluid. */
export const CRITICAL_POINT: PhasePoint = { x: 600, y: 130 }

/** Solid ⇄ vapor: from the low-temperature, low-pressure corner up to the triple point. */
export const SUBLIMATION_CURVE: PhaseCurve = {
  start: { x: 100, y: 415 },
  control: { x: 230, y: 400 },
  end: TRIPLE_POINT,
}

/**
 * Solid ⇄ liquid: from the triple point straight up, leaning slightly left,
 * because water's melting curve has a negative slope (ice is less dense than
 * liquid water, so pressure lowers the melting point).
 */
export const MELTING_CURVE: PhaseCurve = {
  start: TRIPLE_POINT,
  control: { x: 289, y: 180 },
  end: { x: 274, y: PHASE_AXES.top + 6 },
}

/** Liquid ⇄ vapor: from the triple point up to the right, ending at the critical point. */
export const VAPORIZATION_CURVE: PhaseCurve = {
  start: TRIPLE_POINT,
  control: { x: 480, y: 275 },
  end: CRITICAL_POINT,
}

export type PhaseRegion = 'solid' | 'liquid' | 'vapor'

/** Region labels: solid upper left, liquid upper middle, vapor lower right. */
export const PHASE_REGION_LABELS: Record<PhaseRegion, PhasePoint & { text: string }> = {
  solid: { x: 170, y: 190, text: 'solid' },
  liquid: { x: 420, y: 180, text: 'liquid' },
  vapor: { x: 560, y: 360, text: 'vapor' },
}

const REGION_LABEL_FONT_SIZE = 20

/** Where the supercritical-fluid note sits, inside the box past the critical point. */
export const SUPERCRITICAL_LABEL: PhasePoint = {
  x: (CRITICAL_POINT.x + PHASE_AXES.right) / 2,
  y: (CRITICAL_POINT.y + PHASE_AXES.top) / 2,
}

/** The answer-key overlay names each point next to it, pulled away from the curves. */
export const POINT_CALLOUTS = {
  triple: { point: TRIPLE_POINT, text: 'triple point', textAt: { x: 385, y: 395 } },
  critical: { point: CRITICAL_POINT, text: 'critical point', textAt: { x: 690, y: 185 } },
} as const

/** Pin label tags sit this far from their pin, in view units, clear of the region labels. */
export const PIN_LABEL_OFFSETS = {
  triple: { x: -130, y: -45 },
  critical: { x: -120, y: -70 },
} as const

/**
 * The pending draft's pins are placed off target on purpose so a reviewer can
 * practise drag calibration: each pin and its label tag sit this far (as a
 * fraction of the picture) left of and below the true point.
 */
export const DRAFT_PIN_DRIFT = { x: -0.03, y: 0.03 } as const

/** Source anchors frame this much of the picture around a point. */
const ANCHOR_FRAME = { w: 0.34, h: 0.32 } as const

const round4 = (value: number) => Math.round(value * 10000) / 10000

export function toNormalized(point: PhasePoint): PhasePoint {
  return { x: round4(point.x / PHASE_VIEW.width), y: round4(point.y / PHASE_VIEW.height) }
}

function offset(point: PhasePoint, by: PhasePoint): PhasePoint {
  return { x: point.x + by.x, y: point.y + by.y }
}

/** A point on a curve at parameter t in [0, 1]. */
export function curvePoint(curve: PhaseCurve, t: number): PhasePoint {
  const u = 1 - t
  return {
    x: u * u * curve.start.x + 2 * u * t * curve.control.x + t * t * curve.end.x,
    y: u * u * curve.start.y + 2 * u * t * curve.control.y + t * t * curve.end.y,
  }
}

/** The curve's direction (d/dt) at parameter t, in view units. */
export function curveTangent(curve: PhaseCurve, t: number): PhasePoint {
  return {
    x: 2 * (1 - t) * (curve.control.x - curve.start.x) + 2 * t * (curve.end.x - curve.control.x),
    y: 2 * (1 - t) * (curve.control.y - curve.start.y) + 2 * t * (curve.end.y - curve.control.y),
  }
}

/** The pin position and label position of each named point, normalized. */
export const PHASE_PINS = {
  triple: {
    ...toNormalized(TRIPLE_POINT),
    label: toNormalized(offset(TRIPLE_POINT, PIN_LABEL_OFFSETS.triple)),
  },
  critical: {
    ...toNormalized(CRITICAL_POINT),
    label: toNormalized(offset(CRITICAL_POINT, PIN_LABEL_OFFSETS.critical)),
  },
} as const

export type PhasePinKey = keyof typeof PHASE_PINS

/** Pin coordinates for a block: `{ x, y, label_x, label_y }`. */
export function phasePinCoords(key: PhasePinKey, drift: PhasePoint = { x: 0, y: 0 }) {
  const pin = PHASE_PINS[key]
  return {
    x: round4(pin.x + drift.x),
    y: round4(pin.y + drift.y),
    label_x: round4(pin.label.x + drift.x),
    label_y: round4(pin.label.y + drift.y),
  }
}

/** An occlusion mask that covers one region label, normalized. */
export function phaseLabelMask(region: PhaseRegion): NormalizedRect {
  const label = PHASE_REGION_LABELS[region]
  const width = label.text.length * REGION_LABEL_FONT_SIZE * 0.62 + 24
  const height = REGION_LABEL_FONT_SIZE + 16
  return {
    x: round4((label.x - width / 2) / PHASE_VIEW.width),
    y: round4((label.y - height / 2) / PHASE_VIEW.height),
    w: round4(width / PHASE_VIEW.width),
    h: round4(height / PHASE_VIEW.height),
  }
}

/** A source anchor framing the picture around one named point, kept inside the picture. */
export function phaseAnchorRect(key: PhasePinKey): NormalizedRect {
  const pin = PHASE_PINS[key]
  const clamp = (value: number, size: number) => Math.min(Math.max(value - size / 2, 0), 1 - size)
  return {
    x: round4(clamp(pin.x, ANCHOR_FRAME.w)),
    y: round4(clamp(pin.y, ANCHOR_FRAME.h)),
    w: ANCHOR_FRAME.w,
    h: ANCHOR_FRAME.h,
  }
}

/** "x=0.38, y=0.60" for explanation text. */
export function formatPinPosition(key: PhasePinKey): string {
  const pin = PHASE_PINS[key]
  return `x=${pin.x.toFixed(2)}, y=${pin.y.toFixed(2)}`
}

function pathData(curve: PhaseCurve): string {
  const { start, control, end } = curve
  return `M${start.x} ${start.y} Q${control.x} ${control.y} ${end.x} ${end.y}`
}

const svgOpen = `<svg xmlns="http://www.w3.org/2000/svg" width="${PHASE_VIEW.width}" height="${PHASE_VIEW.height}" viewBox="0 0 ${PHASE_VIEW.width} ${PHASE_VIEW.height}">`

/** The base picture: axes, the three boundaries, the supercritical box and region labels. */
export function buildPhaseDiagramSvg(): string {
  const { left, right, top, bottom } = PHASE_AXES
  const c = CRITICAL_POINT
  const regionLabels = (Object.keys(PHASE_REGION_LABELS) as PhaseRegion[])
    .map((region) => {
      const label = PHASE_REGION_LABELS[region]
      return `  <text x="${label.x}" y="${label.y}" text-anchor="middle" dominant-baseline="central" font-family="sans-serif" font-size="${REGION_LABEL_FONT_SIZE}" fill="#0f172a">${label.text}</text>`
    })
    .join('\n')
  return `${svgOpen}
  <rect width="${PHASE_VIEW.width}" height="${PHASE_VIEW.height}" fill="#f7fafc"/>
  <line x1="${left}" y1="${bottom}" x2="${right}" y2="${bottom}" stroke="#334155" stroke-width="3"/>
  <line x1="${left}" y1="${bottom}" x2="${left}" y2="${top}" stroke="#334155" stroke-width="3"/>
  <path d="M${c.x} ${c.y} L${c.x} ${top} M${c.x} ${c.y} L${right} ${c.y}" fill="none" stroke="#64748b" stroke-width="2" stroke-dasharray="8 6"/>
  <path data-curve="sublimation" d="${pathData(SUBLIMATION_CURVE)}" fill="none" stroke="#1e293b" stroke-width="4" stroke-linecap="round"/>
  <path data-curve="melting" d="${pathData(MELTING_CURVE)}" fill="none" stroke="#1e293b" stroke-width="4" stroke-linecap="round"/>
  <path data-curve="vaporization" d="${pathData(VAPORIZATION_CURVE)}" fill="none" stroke="#1e293b" stroke-width="4" stroke-linecap="round"/>
  <circle cx="${TRIPLE_POINT.x}" cy="${TRIPLE_POINT.y}" r="6" fill="#1e293b"/>
  <circle cx="${c.x}" cy="${c.y}" r="6" fill="#1e293b"/>
  <text x="${(left + right) / 2}" y="${bottom + 40}" text-anchor="middle" font-family="sans-serif" font-size="22" fill="#334155">Temperature</text>
  <text x="${left - 50}" y="${(top + bottom) / 2}" text-anchor="middle" font-family="sans-serif" font-size="22" fill="#334155" transform="rotate(-90 ${left - 50} ${(top + bottom) / 2})">Pressure</text>
${regionLabels}
  <text x="${SUPERCRITICAL_LABEL.x}" y="${SUPERCRITICAL_LABEL.y}" text-anchor="middle" font-family="sans-serif" font-size="15" fill="#475569"><tspan x="${SUPERCRITICAL_LABEL.x}" dy="-0.2em">supercritical</tspan><tspan x="${SUPERCRITICAL_LABEL.x}" dy="1.2em">fluid</tspan></text>
</svg>`
}

/** The answer-key overlay: a ring on each named point and its name beside it. */
export function buildPhaseLabelsSvg(): string {
  const callout = (
    { point, text, textAt }: (typeof POINT_CALLOUTS)[keyof typeof POINT_CALLOUTS],
    color: string,
  ) => {
    // The leader runs from the ring's edge to just short of the text.
    const dx = textAt.x - point.x
    const dy = textAt.y - point.y
    const length = Math.hypot(dx, dy)
    const from = { x: point.x + (dx / length) * 18, y: point.y + (dy / length) * 18 }
    const to = { x: textAt.x - (dx / length) * 24, y: textAt.y - (dy / length) * 24 }
    const r = (value: number) => Math.round(value)
    return `  <circle cx="${point.x}" cy="${point.y}" r="18" fill="none" stroke="${color}" stroke-width="5"/>
  <line x1="${r(from.x)}" y1="${r(from.y)}" x2="${r(to.x)}" y2="${r(to.y)}" stroke="${color}" stroke-width="3"/>
  <text x="${textAt.x}" y="${textAt.y}" text-anchor="middle" dominant-baseline="central" font-family="sans-serif" font-size="22" fill="${color}">${text}</text>`
  }
  return `${svgOpen}
${callout(POINT_CALLOUTS.triple, '#0f766e')}
${callout(POINT_CALLOUTS.critical, '#b45309')}
</svg>`
}
