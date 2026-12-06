import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { describe, it } from 'node:test'
import type { Pin } from '../types.ts'
import {
  MOCK_ANCHORS,
  MOCK_KNOWLEDGE_CARDS,
  MOCK_PROPOSALS,
  MOCK_QUESTIONS,
  MOCK_RESOURCES,
} from './data.ts'
import {
  CRITICAL_POINT,
  DRAFT_PIN_DRIFT,
  MELTING_CURVE,
  PHASE_AXES,
  PHASE_REGION_LABELS,
  PHASE_VIEW,
  SUBLIMATION_CURVE,
  TRIPLE_POINT,
  VAPORIZATION_CURVE,
  buildPhaseDiagramSvg,
  buildPhaseLabelsSvg,
  curvePoint,
  curveTangent,
  phaseLabelMask,
  type PhaseCurve,
  type PhasePoint,
} from './phaseDiagram.ts'

const PHASE_RESOURCE_ID = '01a21714-c98c-7bfe-8cf8-a60b84573f56'
const LABELS_RESOURCE_ID = '01a21714-c98c-78d5-8550-3d0928b9c9d1'

/** Reads the drawn curves back out of the generated SVG, so tests check the picture itself. */
function drawnCurves(svg: string): Record<string, { start: PhasePoint; end: PhasePoint }> {
  const curves: Record<string, { start: PhasePoint; end: PhasePoint }> = {}
  for (const match of svg.matchAll(/data-curve="(\w+)" d="([^"]+)"/g)) {
    const numbers = match[2].match(/-?\d+(\.\d+)?/g)!.map(Number)
    curves[match[1]] = {
      start: { x: numbers[0], y: numbers[1] },
      end: { x: numbers.at(-2)!, y: numbers.at(-1)! },
    }
  }
  return curves
}

/** The curve's y at a given x (or x at a given y), by dense sampling. */
function sampleAt(curve: PhaseCurve, axis: 'x' | 'y', value: number): number | null {
  let best: { distance: number; point: PhasePoint } | null = null
  for (let i = 0; i <= 2000; i += 1) {
    const point = curvePoint(curve, i / 2000)
    const distance = Math.abs(point[axis] - value)
    if (!best || distance < best.distance) best = { distance, point }
  }
  if (!best || best.distance > 1) return null
  return axis === 'x' ? best.point.y : best.point.x
}

interface FoundPins {
  where: string
  pins: Pin[]
}

/** Every interactive_pins block drawn on the phase diagram, anywhere in the demo data. */
function phasePinBlocks(): FoundPins[] {
  const found: FoundPins[] = []
  const walk = (value: unknown, where: string) => {
    if (Array.isArray(value)) {
      value.forEach((item, idx) => walk(item, `${where}[${idx}]`))
      return
    }
    if (!value || typeof value !== 'object') return
    const record = value as Record<string, unknown>
    if (record.type === 'interactive_pins' && record.resource_id === PHASE_RESOURCE_ID) {
      found.push({ where, pins: record.pins as Pin[] })
    }
    for (const [key, child] of Object.entries(record)) walk(child, `${where}.${key}`)
  }
  walk(MOCK_KNOWLEDGE_CARDS, 'cards')
  walk(MOCK_QUESTIONS, 'questions')
  walk(MOCK_PROPOSALS, 'proposals')
  return found
}

describe('demo water phase diagram', () => {
  const svg = buildPhaseDiagramSvg()
  const drawn = drawnCurves(svg)

  it('draws three boundaries that share the triple point as an endpoint', () => {
    assert.deepEqual(Object.keys(drawn).sort(), ['melting', 'sublimation', 'vaporization'])
    assert.deepEqual(drawn.sublimation.end, TRIPLE_POINT)
    assert.deepEqual(drawn.melting.start, TRIPLE_POINT)
    assert.deepEqual(drawn.vaporization.start, TRIPLE_POINT)
  })

  it('ends the vaporization curve at the critical point and nowhere else', () => {
    assert.deepEqual(drawn.vaporization.end, CRITICAL_POINT)
    assert.deepEqual(VAPORIZATION_CURVE.end, CRITICAL_POINT)
    // No solid boundary runs on from the critical point; only the dashed supercritical edges do.
    for (const [name, curve] of Object.entries(drawn)) {
      if (name !== 'vaporization') assert.notDeepEqual(curve.start, CRITICAL_POINT)
    }
    assert.match(svg, new RegExp(`d="M${CRITICAL_POINT.x} ${CRITICAL_POINT.y} L[^"]+" [^>]*stroke-dasharray`))
  })

  it('gives the melting curve a negative slope along its whole length', () => {
    for (let i = 0; i <= 20; i += 1) {
      const tangent = curveTangent(MELTING_CURVE, i / 20)
      // Pressure grows upward (−y), temperature to the right (+x).
      const dPdT = -tangent.y / tangent.x
      assert.ok(tangent.y < 0, 'the melting curve rises from the triple point')
      assert.ok(dPdT < 0, `dP/dT must be negative, got ${dPdT} at t=${i / 20}`)
    }
  })

  it('rises along the sublimation and vaporization curves, sublimation steeper at the triple point', () => {
    for (const curve of [SUBLIMATION_CURVE, VAPORIZATION_CURVE]) {
      for (let i = 0; i <= 20; i += 1) {
        const tangent = curveTangent(curve, i / 20)
        assert.ok(tangent.x > 0 && tangent.y < 0)
      }
    }
    const sublimation = curveTangent(SUBLIMATION_CURVE, 1)
    const vaporization = curveTangent(VAPORIZATION_CURVE, 0)
    assert.ok(-sublimation.y / sublimation.x > -vaporization.y / vaporization.x)
  })

  it('puts solid upper left, liquid upper middle and vapor lower right, each in its own region', () => {
    const { solid, liquid, vapor } = PHASE_REGION_LABELS
    const midX = (PHASE_AXES.left + PHASE_AXES.right) / 2
    const midY = (PHASE_AXES.top + PHASE_AXES.bottom) / 2

    assert.ok(solid.x < midX && solid.y < midY, 'solid sits upper left')
    assert.ok(liquid.y < midY && Math.abs(liquid.x - midX) < (PHASE_AXES.right - PHASE_AXES.left) / 6)
    assert.ok(vapor.x > midX && vapor.y > midY, 'vapor sits lower right')
    assert.ok(solid.x < liquid.x && liquid.x < vapor.x)

    // Solid: left of the melting curve and above the sublimation curve.
    assert.ok(solid.x < sampleAt(MELTING_CURVE, 'y', solid.y)!)
    assert.ok(solid.y < sampleAt(SUBLIMATION_CURVE, 'x', solid.x)!)
    // Liquid: right of the melting curve, above the vaporization curve, short of the critical temperature.
    assert.ok(liquid.x > sampleAt(MELTING_CURVE, 'y', liquid.y)!)
    assert.ok(liquid.y < sampleAt(VAPORIZATION_CURVE, 'x', liquid.x)!)
    assert.ok(liquid.x < CRITICAL_POINT.x)
    // Vapor: below the vaporization curve.
    assert.ok(vapor.y > sampleAt(VAPORIZATION_CURVE, 'x', vapor.x)!)

    for (const label of [solid, liquid, vapor]) {
      assert.ok(svg.includes(`x="${label.x}" y="${label.y}"`), `${label.text} is drawn at its point`)
    }
  })

  it('places every published pin on the drawn point within 1%, and the draft pins off by the stated drift', () => {
    const blocks = phasePinBlocks()
    assert.ok(blocks.length >= 4, 'card, two questions and the draft all draw pins')
    const triple = drawn.vaporization.start
    const critical = drawn.vaporization.end
    let checked = 0
    for (const { where, pins } of blocks) {
      const drift = where.startsWith('proposals') ? DRAFT_PIN_DRIFT : { x: 0, y: 0 }
      for (const pin of pins) {
        const target = pin.no === 1 ? triple : critical
        const x = (pin.x - drift.x) * PHASE_VIEW.width
        const y = (pin.y - drift.y) * PHASE_VIEW.height
        assert.ok(Math.abs(x - target.x) / PHASE_VIEW.width < 0.01, `${where} pin ${pin.no} x`)
        assert.ok(Math.abs(y - target.y) / PHASE_VIEW.height < 0.01, `${where} pin ${pin.no} y`)
        checked += 1
      }
    }
    assert.ok(checked >= 6)
  })

  it('keeps the draft drift small but visible', () => {
    assert.ok(Math.abs(DRAFT_PIN_DRIFT.x) > 0.01 && Math.abs(DRAFT_PIN_DRIFT.x) <= 0.05)
    assert.ok(Math.abs(DRAFT_PIN_DRIFT.y) > 0.01 && Math.abs(DRAFT_PIN_DRIFT.y) <= 0.05)
  })

  it('covers each region label with its occlusion mask', () => {
    for (const region of ['solid', 'liquid', 'vapor'] as const) {
      const label = PHASE_REGION_LABELS[region]
      const mask = phaseLabelMask(region)
      const cx = label.x / PHASE_VIEW.width
      const cy = label.y / PHASE_VIEW.height
      assert.ok(cx > mask.x && cx < mask.x + mask.w && cy > mask.y && cy < mask.y + mask.h)
    }
  })

  it('frames each source anchor around its point', () => {
    const [tripleAnchor, criticalAnchor] = MOCK_ANCHORS
    const inside = (rect: NonNullable<(typeof MOCK_ANCHORS)[number]['rect']>, point: PhasePoint) => {
      const x = point.x / PHASE_VIEW.width
      const y = point.y / PHASE_VIEW.height
      return x > rect.x && x < rect.x + rect.w && y > rect.y && y < rect.y + rect.h
    }
    assert.ok(inside(tripleAnchor.rect!, TRIPLE_POINT))
    assert.ok(inside(criticalAnchor.rect!, CRITICAL_POINT))
  })

  it('states the triple point position in the pin question explanation from the same point', () => {
    const text = JSON.stringify(MOCK_QUESTIONS)
    const x = (TRIPLE_POINT.x / PHASE_VIEW.width).toFixed(2)
    const y = (TRIPLE_POINT.y / PHASE_VIEW.height).toFixed(2)
    assert.ok(text.includes(`x=${x}, y=${y}`))
  })

  it('records the size and hash of the generated pictures on their resources', () => {
    const pictures: Record<string, string> = {
      [PHASE_RESOURCE_ID]: svg,
      [LABELS_RESOURCE_ID]: buildPhaseLabelsSvg(),
    }
    for (const [id, picture] of Object.entries(pictures)) {
      const resource = MOCK_RESOURCES.find((item) => item.id === id)!
      assert.equal(resource.width, PHASE_VIEW.width)
      assert.equal(resource.height, PHASE_VIEW.height)
      assert.equal(resource.byte_size, Buffer.byteLength(picture))
      assert.equal(resource.sha256, createHash('sha256').update(picture).digest('hex'))
    }
  })
})
