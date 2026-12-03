import type { AdjustPinsRequest, BatchOperation, ContentBlock, Pin } from '../api/types.ts'

function blockLists(op: BatchOperation): Array<[string, ContentBlock[]]> {
  switch (op.op) {
    case 'knowledge_card':
      return [['blocks', op.data.blocks]]
    case 'question_card':
      return [
        ['stem_blocks', op.data.stem_blocks],
        ['explanation_blocks', op.data.explanation_blocks ?? []],
      ]
    case 'question_group':
      return [['shared_stem_blocks', op.data.shared_stem_blocks]]
    default:
      return []
  }
}

/** Applies a pin adjustment in place and returns how many pins moved. */
export function applyPinAdjustments(
  operations: BatchOperation[],
  request: AdjustPinsRequest,
): number {
  let adjusted = 0
  operations.forEach((op, operationIndex) => {
    const target = request.target
    if (target && target.operation_index !== operationIndex) return
    for (const [field, blocks] of blockLists(op)) {
      if (target && target.field !== field) continue
      blocks.forEach((block, blockIndex) => {
        if (target && target.block_index !== blockIndex) return
        if (block.type !== 'interactive_pins') return
        if (request.resource_id && block.resource_id !== request.resource_id) return
        for (const adj of request.pins) {
          block.pins.forEach((pin, index) => {
            if (adj.no !== undefined ? pin.no !== adj.no : adj.index !== index) return
            Object.assign(pin, {
              x: adj.x,
              y: adj.y,
              label_x: adj.label_x,
              label_y: adj.label_y,
            })
            adjusted += 1
          })
        }
      })
    }
  })
  return adjusted
}

export type PinDragTarget = 'tip' | 'label'

export interface PinDragSession {
  pinNo: number
  target: PinDragTarget
  pointerId: number
  moved: boolean
  startX: number
  startY: number
  /** Distance from the pointer to the handle centre, kept while dragging. */
  grabX: number
  grabY: number
  snapshot: Pin[]
}

export interface ImageRect {
  left: number
  top: number
  width: number
  height: number
}

export interface NormalizedPoint {
  x: number
  y: number
}

export function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value))
}

/** Four decimal places keeps coordinates readable without losing useful precision. */
export function roundCoord(value: number): number {
  return Math.round(clamp01(value) * 10000) / 10000
}

export function normalizedPoint(
  rect: ImageRect,
  clientX: number,
  clientY: number,
): NormalizedPoint | null {
  if (rect.width <= 0 || rect.height <= 0) return null
  return {
    x: roundCoord((clientX - rect.left) / rect.width),
    y: roundCoord((clientY - rect.top) / rect.height),
  }
}

export function beginPinDrag(
  pins: Pin[],
  pinNo: number,
  target: PinDragTarget,
  pointerId: number,
  clientX: number,
  clientY: number,
  point: NormalizedPoint,
): PinDragSession | null {
  const pin = pins.find((item) => item.no === pinNo)
  if (!pin) return null
  return {
    pinNo,
    target,
    pointerId,
    moved: false,
    startX: clientX,
    startY: clientY,
    grabX: (target === 'tip' ? pin.x : pin.label_x) - point.x,
    grabY: (target === 'tip' ? pin.y : pin.label_y) - point.y,
    snapshot: pins.map((item) => ({ ...item })),
  }
}

export function hasDragThreshold(
  drag: PinDragSession,
  clientX: number,
  clientY: number,
  threshold = 4,
): boolean {
  return Math.hypot(clientX - drag.startX, clientY - drag.startY) >= threshold
}

export function draggedPoint(
  drag: PinDragSession,
  rect: ImageRect,
  clientX: number,
  clientY: number,
): NormalizedPoint | null {
  const point = normalizedPoint(rect, clientX, clientY)
  if (!point) return null
  return { x: roundCoord(point.x + drag.grabX), y: roundCoord(point.y + drag.grabY) }
}

export function applyPinDrag(pins: Pin[], drag: PinDragSession, point: NormalizedPoint): Pin[] {
  return pins.map((pin) => {
    if (pin.no !== drag.pinNo) return pin
    return drag.target === 'tip'
      ? { ...pin, x: point.x, y: point.y }
      : { ...pin, label_x: point.x, label_y: point.y }
  })
}

/** Restores the dragged pin from the drag snapshot without touching other edits. */
export function rollbackPinDrag(pins: Pin[], drag: PinDragSession): Pin[] {
  const previous = drag.snapshot.find((pin) => pin.no === drag.pinNo)
  if (!previous) return pins
  return pins.map((pin) => (pin.no === drag.pinNo ? previous : pin))
}

export function nextPinNo(pins: Pin[]): number {
  return pins.reduce((max, pin) => Math.max(max, pin.no), 0) + 1
}
