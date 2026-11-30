import type { ContentBlock } from '../api/types.ts'

/** One line of readable text for lists, without Markdown marks. */
export function plainText(blocks: ContentBlock[]): string {
  return blocks
    .map((block) =>
      block.type === 'markdown'
        ? block.text
        : block.type === 'math'
          ? block.latex
          : block.type === 'image'
            ? (block.alt ?? '')
            : '',
    )
    .join(' ')
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/(\*\*|__|~~|`)(.+?)\1/g, '$2')
    .replace(/^\s*(?:#{1,6}|>|[-*+])\s+/gm, '')
    .replace(/\s+/g, ' ')
    .trim()
}
