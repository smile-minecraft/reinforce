/** Pure transforms behind the in-place entity editors. */
import type {
  ContentBlock,
  KnowledgeCard,
  Note,
  OcclusionMask,
  OutlineNode,
  Pin,
  ReviseEntityRequest,
  ReviseableEntity,
} from '../api/types.ts'
import { buildRevisePatch, needsExpectedUpdatedAt } from '../workspace/workbenchModel.ts'

type BlockEntity = { blocks: ContentBlock[] }

export function replaceBlocks<T extends BlockEntity>(entity: T, blocks: ContentBlock[]): T {
  return { ...entity, blocks }
}

export function replaceBlockAt<T extends BlockEntity>(
  entity: T,
  index: number,
  block: ContentBlock,
): T {
  if (index < 0 || index >= entity.blocks.length) return entity
  return replaceBlocks(entity, entity.blocks.map((item, i) => (i === index ? block : item)))
}

/** Only the selected Markdown leaf changes; every other text stays byte-identical. */
export function setMarkdownText<T extends BlockEntity>(
  entity: T,
  index: number,
  text: string,
): T {
  const block = entity.blocks[index]
  if (!block || block.type !== 'markdown' || block.text === text) return entity
  return replaceBlockAt(entity, index, { ...block, text })
}

export function setMathSource<T extends BlockEntity>(
  entity: T,
  index: number,
  latex: string,
  display: boolean,
): T {
  const block = entity.blocks[index]
  if (!block || block.type !== 'math') return entity
  return replaceBlockAt(entity, index, { ...block, latex, display })
}

export function setDiagramSource<T extends BlockEntity>(
  entity: T,
  index: number,
  source: string,
): T {
  const block = entity.blocks[index]
  if (!block || block.type !== 'diagram') return entity
  // A stale cached SVG would mask the edit, so let the renderer rebuild it.
  return replaceBlockAt(entity, index, { ...block, source, svg_cache: null })
}

export function setImageMetadata<T extends BlockEntity>(
  entity: T,
  index: number,
  caption: string | null,
  alt: string,
): T {
  const block = entity.blocks[index]
  if (!block || block.type !== 'image') return entity
  return replaceBlockAt(entity, index, { ...block, caption, alt })
}

export function setPinAt<T extends BlockEntity>(
  entity: T,
  blockIndex: number,
  pinNo: number,
  patch: Partial<Pin>,
): T {
  const block = entity.blocks[blockIndex]
  if (!block || block.type !== 'interactive_pins') return entity
  const pins = block.pins.map((pin) => (pin.no === pinNo ? { ...pin, ...patch } : pin))
  return replaceBlockAt(entity, blockIndex, { ...block, pins })
}

export function setPins<T extends BlockEntity>(entity: T, blockIndex: number, pins: Pin[]): T {
  const block = entity.blocks[blockIndex]
  if (!block || block.type !== 'interactive_pins') return entity
  return replaceBlockAt(entity, blockIndex, { ...block, pins })
}

export function addPin<T extends BlockEntity>(entity: T, blockIndex: number, pin: Pin): T {
  const block = entity.blocks[blockIndex]
  if (!block || block.type !== 'interactive_pins') return entity
  if (block.pins.some((item) => item.no === pin.no)) return entity
  const pins = [...block.pins, pin].sort((a, b) => a.no - b.no)
  return replaceBlockAt(entity, blockIndex, { ...block, pins })
}

export function removePin<T extends BlockEntity>(
  entity: T,
  blockIndex: number,
  pinNo: number,
): T {
  const block = entity.blocks[blockIndex]
  if (!block || block.type !== 'interactive_pins') return entity
  return replaceBlockAt(entity, blockIndex, {
    ...block,
    pins: block.pins.filter((pin) => pin.no !== pinNo),
  })
}

export function setMaskAt<T extends BlockEntity>(
  entity: T,
  blockIndex: number,
  maskIndex: number,
  mask: OcclusionMask,
): T {
  const block = entity.blocks[blockIndex]
  if (!block || block.type !== 'image_occlusion') return entity
  if (maskIndex < 0 || maskIndex >= block.masks.length) return entity
  return replaceBlockAt(entity, blockIndex, {
    ...block,
    masks: block.masks.map((item, i) => (i === maskIndex ? mask : item)),
  })
}

export function setMasks<T extends BlockEntity>(
  entity: T,
  blockIndex: number,
  masks: OcclusionMask[],
): T {
  const block = entity.blocks[blockIndex]
  if (!block || block.type !== 'image_occlusion') return entity
  return replaceBlockAt(entity, blockIndex, { ...block, masks })
}

export function addMask<T extends BlockEntity>(
  entity: T,
  blockIndex: number,
  mask: OcclusionMask,
): T {
  const block = entity.blocks[blockIndex]
  if (!block || block.type !== 'image_occlusion') return entity
  return replaceBlockAt(entity, blockIndex, { ...block, masks: [...block.masks, mask] })
}

export function removeMask<T extends BlockEntity>(
  entity: T,
  blockIndex: number,
  maskIndex: number,
): T {
  const block = entity.blocks[blockIndex]
  if (!block || block.type !== 'image_occlusion') return entity
  if (maskIndex < 0 || maskIndex >= block.masks.length) return entity
  return replaceBlockAt(entity, blockIndex, {
    ...block,
    masks: block.masks.filter((_, i) => i !== maskIndex),
  })
}

function nextPinNo(pins: Pin[]): number {
  return pins.reduce((max, pin) => Math.max(max, pin.no), 0) + 1
}

export function createPin(pins: Pin[]): Pin {
  return {
    no: nextPinNo(pins),
    x: 0.5,
    y: 0.5,
    label_x: 0.6,
    label_y: 0.4,
    term_primary: '',
    term_secondary: null,
    detail: null,
    hint: null,
    linked_card_id: null,
  }
}

export function createMask(group: string): OcclusionMask {
  return { group_id: group, rect: { x: 0.4, y: 0.4, w: 0.12, h: 0.08 } }
}

/** Sections are addressed by the index path produced while walking the outline. */
export function updateSectionAt(
  nodes: OutlineNode[],
  path: number[],
  updater: (section: Extract<OutlineNode, { type: 'section' }>) => OutlineNode,
): OutlineNode[] {
  const [head, ...rest] = path
  return nodes.map((node, index) => {
    if (index !== head || node.type !== 'section') return node
    if (rest.length === 0) return updater(node)
    return { ...node, children: updateSectionAt(node.children, rest, updater) }
  })
}

export function updateNoteSection(
  note: Note,
  path: number[],
  updater: (section: Extract<OutlineNode, { type: 'section' }>) => OutlineNode,
): Note {
  return { ...note, outline: updateSectionAt(note.outline, path, updater) }
}

export function setSectionHeading(note: Note, path: number[], heading: string): Note {
  return updateNoteSection(note, path, (section) => ({ ...section, heading }))
}

export function setSectionIntro(note: Note, path: number[], intro: string): Note {
  return updateNoteSection(note, path, (section) => ({
    ...section,
    intro_markdown: intro.trim() ? intro : null,
  }))
}

export function setCardRefs(note: Note, path: number[], cardIds: string[]): Note {
  return updateNoteSection(note, path, (section) => ({
    ...section,
    children: [
      ...cardIds.map((card_id): OutlineNode => ({ type: 'card_ref', card_id })),
      ...section.children.filter((child) => child.type === 'section'),
    ],
  }))
}

export function moveCardRef(note: Note, path: number[], cardId: string, delta: -1 | 1): Note {
  return updateNoteSection(note, path, (section) => {
    const refs = section.children
      .filter((child): child is Extract<OutlineNode, { type: 'card_ref' }> => child.type === 'card_ref')
      .map((child) => child.card_id)
    const from = refs.indexOf(cardId)
    const to = from + delta
    if (from < 0 || to < 0 || to >= refs.length) return section
    const next = [...refs]
    const [moved] = next.splice(from, 1)
    next.splice(to, 0, moved)
    return {
      ...section,
      children: [
        ...next.map((id): OutlineNode => ({ type: 'card_ref', card_id: id })),
        ...section.children.filter((child) => child.type === 'section'),
      ],
    }
  })
}

export function addSection(note: Note, path: number[], heading: string): Note {
  const section: OutlineNode = {
    type: 'section',
    heading,
    intro_markdown: null,
    children: [],
  }
  if (path.length === 0) return { ...note, outline: [...note.outline, section] }
  return updateNoteSection(note, path, (parent) => ({
    ...parent,
    children: [...parent.children, section],
  }))
}

export function deleteSection(note: Note, path: number[]): Note {
  if (path.length === 0) return note
  const [head, ...rest] = path
  if (rest.length === 0) {
    return { ...note, outline: note.outline.filter((_, i) => i !== head) }
  }
  return {
    ...note,
    outline: updateSectionAt(note.outline, [head], (parent) => ({
      ...parent,
      children: deleteSection({ ...note, outline: parent.children }, rest).outline,
    })),
  }
}

export function moveSection(note: Note, path: number[], delta: -1 | 1): Note {
  const index = path[path.length - 1]
  if (index === undefined) return note
  const parentPath = path.slice(0, -1)
  const siblings = parentPath.length === 0 ? note.outline : sectionChildren(note.outline, parentPath)
  const target = index + delta
  if (index < 0 || target < 0 || target >= siblings.length) return note
  const next = [...siblings]
  const [moved] = next.splice(index, 1)
  next.splice(target, 0, moved)
  if (parentPath.length === 0) return { ...note, outline: next }
  return updateNoteSection(note, parentPath, (parent) => ({ ...parent, children: next }))
}

function sectionChildren(nodes: OutlineNode[], path: number[]): OutlineNode[] {
  const [head, ...rest] = path
  const node = nodes[head]
  if (!node || node.type !== 'section') return []
  return rest.length === 0 ? node.children : sectionChildren(node.children, rest)
}

function stableStringify(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(stableStringify).join(',')}]`
  if (value && typeof value === 'object') {
    const entries = Object.entries(value as Record<string, unknown>).sort(([a], [b]) =>
      a.localeCompare(b),
    )
    return `{${entries.map(([key, child]) => `${JSON.stringify(key)}:${stableStringify(child)}`).join(',')}}`
  }
  return JSON.stringify(value) ?? 'undefined'
}

/** Compares only the fields a revise request would actually send. */
export function isEntityDirty(original: ReviseableEntity, draft: ReviseableEntity): boolean {
  return (
    stableStringify(buildRevisePatch(original)) !== stableStringify(buildRevisePatch(draft))
  )
}

export function buildInlineReviseRequest(
  original: ReviseableEntity,
  draft: ReviseableEntity,
  publishNow: boolean,
  kind: Parameters<typeof needsExpectedUpdatedAt>[0],
): ReviseEntityRequest {
  return {
    expected_updated_at: needsExpectedUpdatedAt(kind)
      ? ((original as { updated_at?: string }).updated_at ?? null)
      : null,
    publish_now: publishNow,
    data: buildRevisePatch(draft),
  }
}

export function asCard(entity: ReviseableEntity): KnowledgeCard {
  return entity as KnowledgeCard
}

export function asNote(entity: ReviseableEntity): Note {
  return entity as Note
}
