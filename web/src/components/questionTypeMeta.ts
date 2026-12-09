import {
  CircleDot,
  Image as ImageIcon,
  Languages,
  ListChecks,
  LocateFixed,
  MapPin,
  PenLine,
  SquareDashed,
  type LucideIcon,
} from 'lucide-react'
import type { QuestionType } from '../api/types.ts'

/**
 * The four families question-type pills are coloured by. Each family owns a
 * dedicated qtype colour pair (see index.css); the semantic tones
 * (ok/warn/bad/info) keep their own meanings and are never borrowed here.
 */
export type QuestionTypeFamily = 'choice' | 'text' | 'image' | 'pin'

export interface QuestionTypeMeta {
  family: QuestionTypeFamily
  /** Lucide icon name, kept beside the component so plain .ts tests can pin it. */
  iconName: string
  Icon: LucideIcon
  /** Literal Tailwind classes so the CSS scanner emits them. */
  textClass: string
  bgClass: string
}

/**
 * Exhaustive map: adding a QuestionType without an entry here is a type error.
 */
export const questionTypeMeta: Record<QuestionType, QuestionTypeMeta> = {
  single_choice: {
    family: 'choice',
    iconName: 'CircleDot',
    Icon: CircleDot,
    textClass: 'text-qtype-choice',
    bgClass: 'bg-qtype-choice-soft',
  },
  multiple_choice: {
    family: 'choice',
    iconName: 'ListChecks',
    Icon: ListChecks,
    textClass: 'text-qtype-choice',
    bgClass: 'bg-qtype-choice-soft',
  },
  short_answer: {
    family: 'text',
    iconName: 'PenLine',
    Icon: PenLine,
    textClass: 'text-qtype-text',
    bgClass: 'bg-qtype-text-soft',
  },
  vocab: {
    family: 'text',
    iconName: 'Languages',
    Icon: Languages,
    textClass: 'text-qtype-text',
    bgClass: 'bg-qtype-text-soft',
  },
  image_qa: {
    family: 'image',
    iconName: 'Image',
    Icon: ImageIcon,
    textClass: 'text-qtype-image',
    bgClass: 'bg-qtype-image-soft',
  },
  image_occlusion: {
    family: 'image',
    iconName: 'SquareDashed',
    Icon: SquareDashed,
    textClass: 'text-qtype-image',
    bgClass: 'bg-qtype-image-soft',
  },
  pin_identify: {
    family: 'pin',
    iconName: 'MapPin',
    Icon: MapPin,
    textClass: 'text-qtype-pin',
    bgClass: 'bg-qtype-pin-soft',
  },
  pin_locate: {
    family: 'pin',
    iconName: 'LocateFixed',
    Icon: LocateFixed,
    textClass: 'text-qtype-pin',
    bgClass: 'bg-qtype-pin-soft',
  },
}

export function getQuestionTypeMeta(questionType: QuestionType): QuestionTypeMeta {
  return questionTypeMeta[questionType]
}
