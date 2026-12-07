import type {
  ContentBlock,
  ContentOwner,
  KnowledgeCard,
  Note,
  OutlineNode,
  QuestionCard,
  QuestionGroup,
  ReviseEntityKind,
  Visibility,
} from '../api/types.ts'

/** A record that can be pushed to the public library on its own. */
export type PublishRoot =
  | { kind: 'note'; data: Note }
  | { kind: 'knowledge_card'; data: KnowledgeCard }
  | { kind: 'question_card'; data: QuestionCard }
  | { kind: 'question_group'; data: QuestionGroup }
  | { kind: 'exam_set'; data: { id: string; title: string; source_resource_id: string | null } }

interface Owned {
  id: string
  visibility?: Visibility
  owner?: ContentOwner
}

/** What a request carries besides its root, in the order a reviewer meets it. */
export interface PublishBundle {
  cardIds: string[]
  resourceIds: string[]
}

export function outlineCardIds(nodes: OutlineNode[], into: string[] = []): string[] {
  for (const node of nodes) {
    if (node.type === 'card_ref') {
      if (!into.includes(node.card_id)) into.push(node.card_id)
    } else {
      outlineCardIds(node.children, into)
    }
  }
  return into
}

export function blockResourceIds(blocks: ContentBlock[] | undefined, into: string[] = []): string[] {
  for (const block of blocks ?? []) {
    const ids =
      block.type === 'image' || block.type === 'image_occlusion'
        ? [block.resource_id]
        : block.type === 'interactive_pins'
          ? [block.resource_id, block.overlay_resource_id]
          : []
    for (const id of ids) if (id && !into.includes(id)) into.push(id)
  }
  return into
}

/** Every card and resource a record points at, before any ownership filter. */
export function referencedBy(root: PublishRoot, cardLookup: (id: string) => KnowledgeCard | null): PublishBundle {
  const cardIds: string[] = []
  const resourceIds: string[] = []
  switch (root.kind) {
    case 'note':
      outlineCardIds(root.data.outline ?? [], cardIds)
      break
    case 'knowledge_card':
      blockResourceIds(root.data.blocks, resourceIds)
      break
    case 'question_card':
      for (const option of root.data.options ?? []) {
        for (const id of option.linked_card_ids) if (!cardIds.includes(id)) cardIds.push(id)
      }
      blockResourceIds(root.data.stem_blocks, resourceIds)
      blockResourceIds(root.data.explanation_blocks, resourceIds)
      break
    case 'question_group':
      blockResourceIds(root.data.shared_stem_blocks, resourceIds)
      break
    case 'exam_set':
      if (root.data.source_resource_id) resourceIds.push(root.data.source_resource_id)
      break
  }
  // Cards the root embeds bring their own images along.
  for (const cardId of cardIds) {
    const card = cardLookup(cardId)
    if (card) blockResourceIds(card.blocks, resourceIds)
  }
  return { cardIds, resourceIds }
}

/**
 * Public content may not point at private content, so a request takes along
 * the private cards and resources of the same owner that the root uses.
 * Records that are already public, or that belong to someone else, stay out.
 */
export function publishBundle(
  root: PublishRoot,
  ownerId: string,
  cardLookup: (id: string) => KnowledgeCard | null,
  resourceLookup: (id: string) => Owned | null,
): PublishBundle {
  const refs = referencedBy(root, cardLookup)
  const takes = (record: Owned | null): boolean =>
    Boolean(record && record.visibility === 'private' && record.owner?.id === ownerId)
  return {
    cardIds: refs.cardIds.filter((id) => takes(cardLookup(id))),
    resourceIds: refs.resourceIds.filter((id) => takes(resourceLookup(id))),
  }
}

/** The kinds a content page can push; anchors and edges follow their records. */
export function isPublishableKind(kind: string): kind is ReviseEntityKind {
  return ['note', 'knowledge_card', 'question_card', 'question_group', 'exam_set'].includes(kind)
}
