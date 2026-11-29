import type { ContentBlock, NormalizedPoint, Pin, PinClick, QuestionCard } from '../api/types.ts'

export interface StemMedia {
  resourceId: string
  overlayResourceId: string | null
  pins: Pin[]
}

/**
 * Pin numbers the question asks about. The server strips the answer from a
 * running session, so it sends `pin_targets` instead.
 */
export function answerPinNos(question: QuestionCard): number[] {
  if (question.question_type !== 'pin_locate' && question.question_type !== 'pin_identify') {
    return []
  }
  if (question.grading_mode === 'voided') return []
  if (question.pin_targets?.length) return question.pin_targets
  if (question.answer?.length) {
    return unique(
      question.answer
        .filter((value) => /^\s*\d+\s*$/.test(value))
        .map((value) => Number(value.trim())),
    )
  }
  if (question.question_type === 'pin_identify') return []
  return unique(
    question.stem_blocks.flatMap((block) =>
      block.type === 'interactive_pins' ? block.pins.map((pin) => pin.no) : [],
    ),
  )
}

function unique(numbers: number[]): number[] {
  return Array.from(new Set(numbers))
}

/** Furthest the picture may move on one axis and still cover the stage. */
export function panLimit(imageSize: number, stageSize: number, scale: number): number {
  return Math.max(0, (imageSize * scale - stageSize) / 2)
}

/** Splits the stem into the image to answer on and everything else. */
export function stemMedia(question: QuestionCard): {
  media: StemMedia | null
  rest: ContentBlock[]
} {
  const targets = answerPinNos(question)
  const pinBlocks = question.stem_blocks.filter((block) => block.type === 'interactive_pins')
  const picked =
    pinBlocks.find((block) => block.pins.some((pin) => targets.includes(pin.no))) ??
    pinBlocks[0] ??
    (question.question_type === 'image_qa'
      ? question.stem_blocks.find((block) => block.type === 'image_occlusion')
      : undefined)
  if (!picked) return { media: null, rest: question.stem_blocks }
  return {
    media: {
      resourceId: picked.resource_id,
      overlayResourceId: picked.type === 'interactive_pins' ? picked.overlay_resource_id : null,
      pins: picked.type === 'interactive_pins' ? picked.pins : [],
    },
    rest: question.stem_blocks.filter((block) => block !== picked),
  }
}

/** The pin the next tap places: the picked one, else the first empty, else the last. */
export function nextPinNo(
  clicks: PinClick[],
  targets: number[],
  selected: number | null,
): number | null {
  if (selected !== null && targets.includes(selected)) return selected
  return (
    targets.find((no) => !clicks.some((click) => click.no === no)) ??
    targets[targets.length - 1] ??
    null
  )
}

export function placePin(
  clicks: PinClick[],
  targets: number[],
  selected: number | null,
  point: NormalizedPoint,
): PinClick[] {
  const no = nextPinNo(clicks, targets, selected)
  if (no === null) return clicks
  return [...clicks.filter((click) => click.no !== no), { no, point }]
}
