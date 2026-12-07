import type { ReactNode } from 'react'
import type { ContentBlock } from '../../api/types'
import { BlockRenderer } from '../../blocks/BlockRenderer'
import type { ContentPinField } from '../../editor/KnowledgeFieldsEditor.tsx'

/** Renders one read-mode block; the field names keep pin targets unambiguous. */
export type ReadingBlockRenderer = (
  block: ContentBlock,
  index: number,
  field: ContentPinField,
) => ReactNode

/**
 * Read-mode block list. A draft replaces interactive pin blocks so their
 * coordinates stay adjustable, while every other block renders unchanged.
 */
export function ReadingBlocks({
  blocks,
  field,
  renderBlock,
}: {
  blocks: ContentBlock[]
  field: ContentPinField
  renderBlock?: ReadingBlockRenderer
}) {
  return (
    <>
      {blocks.map((block, index) => (
        <div key={`block-${index}`} data-comment-block={`${field}:${index}`}>
          {renderBlock ? renderBlock(block, index, field) : <BlockRenderer block={block} />}
        </div>
      ))}
    </>
  )
}
