import type { ContentBlock, KnowledgeCard, Note, QuestionCard, QuestionGroup } from '../api/types'
import { plainText } from '../blocks/plainText.ts'

/**
 * The commentable blocks of one record, as the reader sees them. `ref` is
 * what a quote carries, so a later edit can still point at the same block.
 */
export interface CommentableBlock {
  ref: string
  text: string
}

function blocksOf(kind: string, id: string, field: string, blocks: ContentBlock[] | undefined): CommentableBlock[] {
  return (blocks ?? []).map((block, index) => ({
    ref: `${kind}:${id}:${field}:${index}`,
    text: plainText([block]),
  }))
}

/** The block identity ReadingBlocks renders; keeps refs in step with the DOM. */
export function readingBlockRef(field: string, index: number): string {
  return `${field}:${index}`
}

export function commentableBlocks(entity: KnowledgeCard | QuestionCard | QuestionGroup): CommentableBlock[] {
  if ('blocks' in entity) return blocksOf('knowledge_card', entity.id, 'blocks', entity.blocks)
  if ('stem_blocks' in entity) {
    return [
      ...blocksOf('question_card', entity.id, 'stem_blocks', entity.stem_blocks),
      ...blocksOf('question_card', entity.id, 'explanation_blocks', entity.explanation_blocks),
    ]
  }
  return blocksOf('question_group', entity.id, 'shared_stem_blocks', entity.shared_stem_blocks)
}

/**
 * ReadingBlocks stamps `field:index`; question entities carry that field in
 * their own blocks, so the stored ref and the DOM ref stay the same string.
 */
export function questionCommentableBlocks(question: QuestionCard): CommentableBlock[] {
  return [
    ...(question.stem_blocks ?? []).map((block, index) => ({
      ref: readingBlockRef('stem_blocks', index),
      text: plainText([block]),
    })),
    ...(question.explanation_blocks ?? []).map((block, index) => ({
      ref: readingBlockRef('explanation_blocks', index),
      text: plainText([block]),
    })),
  ]
}

export function groupCommentableBlocks(group: QuestionGroup): CommentableBlock[] {
  return (group.shared_stem_blocks ?? []).map((block, index) => ({
    ref: readingBlockRef('shared_stem_blocks', index),
    text: plainText([block]),
  }))
}

/** A note quotes its chapter intros and the cards it embeds. */
export function noteCommentableBlocks(
  note: Note,
  cards: Map<string, KnowledgeCard>,
): CommentableBlock[] {
  const out: CommentableBlock[] = []
  const walk = (nodes: Note['outline'], path: string) => {
    nodes.forEach((node, index) => {
      if (node.type === 'section') {
        if (node.intro_markdown) {
          out.push({ ref: `note-intro:${path}:${index}`, text: plainText([{ type: 'markdown', text: node.intro_markdown }]) })
        }
        walk(node.children, `${path}:${index}`)
      } else {
        const card = cards.get(node.card_id)
        if (card) out.push(...blocksOf('knowledge_card', card.id, 'blocks', card.blocks))
      }
    })
  }
  walk(note.outline, 'root')
  return out
}

/** The version target of a note is the note itself; its cards stay their own. */
export function noteBlockTexts(note: Note, cards: Map<string, KnowledgeCard>): string[] {
  return noteCommentableBlocks(note, cards).map((block) => block.text)
}
