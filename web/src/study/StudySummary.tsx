import { CheckCircle2, ChevronDown, ChevronUp, Info, XCircle } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import type {
  AnswerSubmission,
  Confidence,
  GradingOutcome,
  QuestionCard,
  Score,
} from '../api/types'
import { BlockRenderer } from '../blocks/BlockRenderer'
import { plainText } from '../blocks/plainText'
import { OptionLinkedCards } from './OptionLinkedCards'
import { Pill } from '../components/Pill'

export interface SessionReviewEntry {
  index: number
  question: QuestionCard
  submission: AnswerSubmission
  confidence: Confidence
  errorTags: string[]
  grading: GradingOutcome | null
}

function formatSubmission(
  submission: Extract<AnswerSubmission, { kind: 'keys' | 'text' }>,
  separator: string,
): string {
  return submission.kind === 'keys' ? submission.values.join(separator) : submission.value
}

function ReviewEntryItem({
  entry,
  onOpenAnchor,
}: {
  entry: SessionReviewEntry
  onOpenAnchor: (anchorId: string) => void
}) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const question = entry.question

  const outcome = entry.grading
  const isVoided = outcome?.voided || question.grading_mode === 'voided'

  const verdict = isVoided
    ? t('study.runner.grading.voided')
    : outcome?.is_correct
      ? t('study.runner.grading.correct')
      : t('study.runner.grading.incorrect')
  const accepted = new Set([
    ...(question.answer ?? []),
    ...(question.grading_mode === 'any_accepted' ? (question.accepted_answers ?? []).flat() : []),
  ])

  return (
    <li>
      <button type="button" aria-expanded={open} onClick={() => setOpen((v) => !v)} className="rf-row">
        <span className="flex min-w-0 items-start gap-3">
          {isVoided ? (
            <Info className="mt-1 h-4 w-4 shrink-0 text-ink-muted" />
          ) : outcome?.is_correct ? (
            <CheckCircle2 className="mt-1 h-4 w-4 shrink-0 text-ok" />
          ) : (
            <XCircle className="mt-1 h-4 w-4 shrink-0 text-bad" />
          )}
          <span className="min-w-0">
            <span className="sr-only">{verdict}</span>
            <span className="line-clamp-2 text-ink">
              {plainText(question.stem_blocks) || t(`study.runner.questionTypes.${question.question_type}`)}
            </span>
            <span className="mt-0.5 block text-sm text-ink-muted">
              {t('study.runner.summary.yourAnswerLine', {
                answer:
                  entry.submission.kind === 'pin_clicks'
                    ? t('study.runner.summary.pinsPlaced', {
                        count: entry.submission.clicks.length,
                      })
                    : entry.submission.kind === 'timed_out'
                      ? t('study.runner.grading.timedOut')
                      : formatSubmission(entry.submission, t('common.listSeparator')),
                confidence: t(`study.runner.confidenceLevels.${entry.confidence}`),
              })}
            </span>
          </span>
        </span>
        {open ? (
          <ChevronUp className="h-4 w-4 shrink-0 text-ink-muted" />
        ) : (
          <ChevronDown className="h-4 w-4 shrink-0 text-ink-muted" />
        )}
      </button>

      {open && (
        <div className="space-y-5 pt-2 pb-8 sm:pl-7">
          <div className="space-y-3">
            {question.stem_blocks.map((block, i) => (
              <BlockRenderer key={i} block={block} />
            ))}
          </div>

          {question.options.length > 0 && (
            <ul className="space-y-3">
              {question.options.map((opt) => (
                <li key={opt.key} className="flex gap-3">
                  <span
                    className={`flex h-7 w-7 shrink-0 items-center justify-center rounded-full border text-sm font-semibold ${
                      accepted.has(opt.key)
                        ? 'border-ok bg-ok text-surface'
                        : 'border-control text-ink-muted'
                    }`}
                  >
                    {opt.key}
                  </span>
                  <div className="min-w-0 pt-0.5">
                    <p className="text-ink">
                      {opt.content}
                      {accepted.has(opt.key) && (
                        <Pill tone="ok" className="ml-2 align-middle">
                          {t('study.runner.grading.correctOption')}
                        </Pill>
                      )}
                    </p>
                    {opt.explanation && (
                      <p className="mt-0.5 text-sm text-ink-muted">{opt.explanation}</p>
                    )}
                    <OptionLinkedCards cardIds={opt.linked_card_ids} onOpenAnchor={onOpenAnchor} />
                  </div>
                </li>
              ))}
            </ul>
          )}

          <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-sm">
            {question.answer && question.answer.length > 0 && (
              <>
                <dt className="text-ink-muted">{t('study.runner.grading.officialAnswer')}</dt>
                <dd className="font-medium text-ink">
                  {question.answer.join(t('common.listSeparator'))}
                </dd>
              </>
            )}
            {question.grading_mode === 'any_accepted' &&
              question.accepted_answers &&
              question.accepted_answers.length > 0 && (
                <>
                  <dt className="text-ink-muted">{t('study.runner.grading.anyAccepted')}</dt>
                  <dd className="text-ink">
                    {question.accepted_answers.map((g) => g.join('+')).join(' / ')}
                  </dd>
                </>
              )}
            {question.answer_basis && (
              <>
                <dt className="text-ink-muted">{t('study.runner.grading.answerBasis')}</dt>
                <dd className="text-ink">{question.answer_basis}</dd>
              </>
            )}
            {entry.errorTags.length > 0 && (
              <>
                <dt className="text-ink-muted">{t('study.runner.errorTags')}</dt>
                <dd className="text-ink">
                  {entry.errorTags
                    .map((tag) => t(`study.runner.errorTagLabels.${tag}`))
                    .join(t('common.listSeparator'))}
                </dd>
              </>
            )}
          </dl>

          {question.explanation_blocks && question.explanation_blocks.length > 0 && (
            <div className="space-y-3">
              <h3 className="text-sm font-semibold text-ink">
                {t('study.runner.grading.explanation')}
              </h3>
              {question.explanation_blocks.map((block, i) => (
                <BlockRenderer key={i} block={block} />
              ))}
            </div>
          )}
        </div>
      )}
    </li>
  )
}

export function StudySummary({
  score,
  attemptsWritten,
  entries,
  onOpenAnchor,
}: {
  score: Score
  attemptsWritten: number
  entries: SessionReviewEntry[]
  onOpenAnchor: (anchorId: string) => void
}) {
  const { t } = useTranslation()
  const pct = Math.round(score.ratio * 100)

  const wrong = entries.filter(
    (entry) =>
      !entry.grading?.is_correct &&
      !entry.grading?.voided &&
      entry.question.grading_mode !== 'voided',
  )
  const [onlyWrong, setOnlyWrong] = useState(false)
  const shown = onlyWrong ? wrong : entries

  return (
    <div className="rf-page space-y-10">
      <header>
        <h1 className="text-2xl font-semibold tracking-tight text-ink">
          {t('study.runner.summary.title')}
        </h1>
        <div className="mt-4 flex flex-wrap items-baseline gap-x-4 gap-y-1">
          <span className="text-5xl font-semibold tracking-tight text-ink tabular-nums">
            {pct}%
          </span>
          <span className="rf-meta tabular-nums">
            <span>{t('study.runner.summary.correctOf', {
              correct: score.correct,
              scoreable: score.scoreable,
            })}</span>
            <span>{t('study.runner.summary.attemptsSaved', { count: attemptsWritten })}</span>
            {score.voided > 0 && (
              <span>{t('study.runner.summary.voidedCount', { count: score.voided })}</span>
            )}
          </span>
        </div>
        <div className="mt-6 flex flex-wrap gap-2">
          <Link to="/study" className="rf-btn rf-btn-primary">
            {t('study.runner.summary.backToStudy')}
          </Link>
          <Link to="/" className="rf-btn rf-btn-quiet">
            {t('study.runner.summary.backToReading')}
          </Link>
        </div>
      </header>

      {entries.length > 0 && (
        <section>
          <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
            <h2 className="text-base font-semibold text-ink">
              {t('study.runner.summary.reviewHeading')}
            </h2>
            {wrong.length > 0 && wrong.length < entries.length && (
              <div className="rf-segments" role="group" aria-label={t('study.runner.summary.reviewHeading')}>
                <button type="button" aria-pressed={!onlyWrong} onClick={() => setOnlyWrong(false)}>
                  {t('study.runner.summary.showAll', { count: entries.length })}
                </button>
                <button type="button" aria-pressed={onlyWrong} onClick={() => setOnlyWrong(true)}>
                  {t('study.runner.summary.showWrong', { count: wrong.length })}
                </button>
              </div>
            )}
          </div>
          <ul className="rf-list">
            {shown.map((entry) => (
              <ReviewEntryItem
                key={`${entry.index}-${entry.question.id}`}
                entry={entry}
                onOpenAnchor={onOpenAnchor}
              />
            ))}
          </ul>
        </section>
      )}
    </div>
  )
}
