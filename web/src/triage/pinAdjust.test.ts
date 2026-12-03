import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import type { Pin } from '../api/types.ts'
import {
  applyPinDrag,
  beginPinDrag,
  draggedPoint,
  hasDragThreshold,
  nextPinNo,
  normalizedPoint,
  rollbackPinDrag,
  roundCoord,
} from './pinAdjust.ts'

function pin(no: number, x: number, y: number): Pin {
  return {
    no,
    x,
    y,
    label_x: x + 0.1,
    label_y: y - 0.1,
    term_primary: `term ${no}`,
    term_secondary: null,
    detail: null,
    hint: null,
    linked_card_id: null,
  }
}

const image = { left: 100, top: 50, width: 400, height: 200 }

describe('pin coordinate helpers', () => {
  it('rounds and clamps normalized coordinates', () => {
    assert.equal(roundCoord(0.123456), 0.1235)
    assert.equal(roundCoord(-0.4), 0)
    assert.equal(roundCoord(1.9), 1)
    assert.deepStrictEqual(normalizedPoint(image, 300, 150), { x: 0.5, y: 0.5 })
    assert.equal(normalizedPoint({ ...image, width: 0 }, 300, 150), null)
  })

  it('ignores movement below the 4px threshold', () => {
    const pins = [pin(1, 0.4, 0.4)]
    const point = normalizedPoint(image, 260, 130)!
    const drag = beginPinDrag(pins, 1, 'tip', 7, 260, 130, point)!
    assert.equal(hasDragThreshold(drag, 263, 130), false)
    assert.equal(hasDragThreshold(drag, 264, 130), true)
  })

  it('keeps the grab offset while dragging a tip', () => {
    const pins = [pin(1, 0.4, 0.4), pin(2, 0.7, 0.2)]
    const point = normalizedPoint(image, 260, 130)!
    const drag = beginPinDrag(pins, 1, 'tip', 7, 260, 130, point)!
    const moved = draggedPoint(drag, image, 300, 130)!
    assert.deepStrictEqual(moved, { x: 0.5, y: 0.4 })
    const next = applyPinDrag(pins, drag, moved)
    assert.equal(next[0]?.x, 0.5)
    assert.equal(next[0]?.y, 0.4)
    assert.deepStrictEqual(next[1], pins[1])
    assert.deepStrictEqual(pins[0], pin(1, 0.4, 0.4))
  })

  it('moves a label handle independently of its tip', () => {
    const pins = [pin(1, 0.4, 0.4)]
    const point = normalizedPoint(image, 316, 70)!
    const drag = beginPinDrag(pins, 1, 'label', 7, 316, 70, point)!
    const moved = draggedPoint(drag, image, 356, 70)!
    const next = applyPinDrag(pins, drag, moved)
    assert.equal(next[0]?.x, 0.4)
    assert.equal(next[0]?.y, 0.4)
    assert.equal(next[0]?.label_x, 0.6)
    assert.equal(next[0]?.label_y, 0.3)
  })

  it('rolls back only the dragged pin', () => {
    const pins = [pin(1, 0.4, 0.4), pin(2, 0.7, 0.2)]
    const point = normalizedPoint(image, 260, 130)!
    const drag = beginPinDrag(pins, 1, 'tip', 7, 260, 130, point)!
    const moved = applyPinDrag(pins, drag, { x: 0.9, y: 0.9 })
    const rolled = rollbackPinDrag(moved, drag)
    assert.deepStrictEqual(rolled[0], pins[0])
    assert.deepStrictEqual(rolled[1], pins[1])
  })

  it('allocates the next pin number after deletions', () => {
    assert.equal(nextPinNo([pin(1, 0.1, 0.1), pin(3, 0.2, 0.2)]), 4)
    assert.equal(nextPinNo([]), 1)
  })
})
