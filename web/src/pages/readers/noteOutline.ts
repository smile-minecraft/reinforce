import type { OutlineNode } from '../../api/types'

export interface OutlineCardEntry {
  key: string
  cardId: string
  sectionId: string
  sectionHeading: string
}

export interface ChapterGroup {
  id: string
  heading: string
  introMarkdown: string | null
  depth: number
  cards: OutlineCardEntry[]
}

/**
 * Flattens a note outline into reading chapters. Cards that sit outside any
 * section are collected into a synthetic chapter so nothing disappears.
 */
export function flattenOutlineIntoChapters(
  nodes: OutlineNode[],
  fallbackHeading: string,
): { chapters: ChapterGroup[]; allCardIds: string[] } {
  const chapters: ChapterGroup[] = []
  const allCardIds: string[] = []
  let orphanCards: OutlineCardEntry[] = []

  function flushOrphans() {
    if (orphanCards.length > 0) {
      chapters.push({
        id: `sec-root-${chapters.length}`,
        heading: fallbackHeading,
        introMarkdown: null,
        depth: 0,
        cards: orphanCards,
      })
      orphanCards = []
    }
  }

  function walk(list: OutlineNode[], prefix: string, depth: number) {
    list.forEach((node, idx) => {
      if (node.type === 'section') {
        flushOrphans()
        const sectionId = `${prefix}-${idx}`
        const directCards: OutlineCardEntry[] = []
        const nestedSections: OutlineNode[] = []

        node.children.forEach((child, cIdx) => {
          if (child.type === 'card_ref') {
            allCardIds.push(child.card_id)
            directCards.push({
              key: `${sectionId}-card-${cIdx}-${child.card_id}`,
              cardId: child.card_id,
              sectionId,
              sectionHeading: node.heading,
            })
          } else {
            nestedSections.push(child)
          }
        })

        chapters.push({
          id: sectionId,
          heading: node.heading,
          introMarkdown: node.intro_markdown,
          depth,
          cards: directCards,
        })

        if (nestedSections.length > 0) {
          walk(nestedSections, sectionId, depth + 1)
        }
      } else {
        allCardIds.push(node.card_id)
        orphanCards.push({
          key: `${prefix}-card-${idx}-${node.card_id}`,
          cardId: node.card_id,
          sectionId: `${prefix}-root`,
          sectionHeading: fallbackHeading,
        })
      }
    })
  }

  walk(nodes, 'sec', 0)
  flushOrphans()

  return { chapters, allCardIds }
}
