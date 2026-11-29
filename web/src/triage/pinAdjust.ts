import type { AdjustPinsRequest, BatchOperation, ContentBlock } from '../api/types.ts'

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
