import { useTranslation } from 'react-i18next'
import type { QuestionType } from '../api/types'
import { getQuestionTypeMeta } from './questionTypeMeta'

/**
 * The question-type tag: coloured by question-type family (choice / text /
 * image / pin) with a per-type icon, so type is never told by colour alone.
 */
export function QuestionTypePill({
  questionType,
  className,
}: {
  questionType: QuestionType
  className?: string
}) {
  const { t } = useTranslation()
  const meta = getQuestionTypeMeta(questionType)
  const Icon = meta.Icon
  return (
    <span
      className={`rf-pill rf-qtype-pill ${meta.textClass} ${meta.bgClass}${className ? ` ${className}` : ''}`}
      data-family={meta.family}
      data-question-type={questionType}
    >
      <Icon className="h-3.5 w-3.5 shrink-0" aria-hidden />
      {t(`study.runner.questionTypes.${questionType}`)}
    </span>
  )
}
