import type { ContentBlock } from '../api/types'
import { DiagramBlock } from './DiagramBlock'
import { ImageBlock } from './ImageBlock'
import { ImageOcclusionBlock } from './ImageOcclusionBlock'
import { InteractivePinsBlock } from './InteractivePinsBlock'
import { MarkdownBlock } from './MarkdownBlock'
import { MathBlock } from './MathBlock'

export function BlockRenderer({
  block,
  hidePinTerms = false,
  hidePins = false,
}: {
  block: ContentBlock
  hidePinTerms?: boolean
  hidePins?: boolean
}) {
  switch (block.type) {
    case 'markdown':
      return <MarkdownBlock text={block.text} />
    case 'math':
      return <MathBlock latex={block.latex} display={block.display} />
    case 'diagram':
      return (
        <DiagramBlock
          source={block.source}
          syntax={block.syntax}
          svgCache={block.svg_cache}
          nodeBindings={block.node_bindings}
        />
      )
    case 'image_occlusion':
      return <ImageOcclusionBlock resourceId={block.resource_id} masks={block.masks} />
    case 'image':
      return (
        <ImageBlock
          resourceId={block.resource_id}
          alt={block.alt ?? ''}
          caption={block.caption ?? null}
        />
      )
    case 'interactive_pins':
      return (
        <InteractivePinsBlock
          resourceId={block.resource_id}
          overlayResourceId={block.overlay_resource_id}
          pins={block.pins}
          hideLabelsAndTerms={hidePinTerms}
          hidePins={hidePins}
        />
      )
    default: {
      const exhaustive: never = block
      return exhaustive
    }
  }
}
