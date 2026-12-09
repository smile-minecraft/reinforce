import { useTranslation } from 'react-i18next'
import type { Confidence } from '../api/types'
import { PillRow, PillToggle } from '../components/Pill'

const CONFIDENCE_OPTIONS: Confidence[] = ['certain', 'split', 'guessed']

const ERROR_TAG_KEYS = [
  'concept_gap',
  'misread',
  'confused_term',
  'careless',
  'time_pressure',
] as const

export function ConfidenceAndTags({
  confidence,
  onConfidenceChange,
  errorTags,
  onToggleErrorTag,
  confidenceDisabled = false,
  showErrorTags = true,
}: {
  confidence: Confidence
  onConfidenceChange: (value: Confidence) => void
  errorTags: string[]
  onToggleErrorTag: (tag: string) => void
  confidenceDisabled?: boolean
  showErrorTags?: boolean
}) {
  const { t } = useTranslation()

  return (
    <div className="space-y-3 rounded-block border border-border bg-surface p-4">
      <div>
        <div className="mb-2 text-xs font-medium text-ink-muted">
          {t('study.runner.confidence')}
        </div>
        <div className="grid grid-cols-3 gap-2">
          {CONFIDENCE_OPTIONS.map((level) => {
            const selected = confidence === level
            return (
              <button
                key={level}
                type="button"
                disabled={confidenceDisabled}
                aria-pressed={selected}
                onClick={() => onConfidenceChange(level)}
                className={`min-h-11 rounded-control border px-3 text-xs font-medium transition-colors sm:text-sm ${
                  selected
                    ? 'border-accent bg-accent-soft text-accent'
                    : 'border-border bg-canvas text-ink-muted hover:text-ink'
                } disabled:opacity-50`}
              >
                {t(`study.runner.confidenceLevels.${level}`)}
              </button>
            )
          })}
        </div>
      </div>

      {showErrorTags && (
        <div>
          <div className="mb-2 text-xs font-medium text-ink-muted">
            {t('study.runner.errorTags')}
          </div>
          <PillRow>
            {ERROR_TAG_KEYS.map((tag) => (
              <PillToggle
                key={tag}
                tone="warn"
                pressed={errorTags.includes(tag)}
                onClick={() => onToggleErrorTag(tag)}
              >
                {t(`study.runner.errorTagLabels.${tag}`)}
              </PillToggle>
            ))}
          </PillRow>
        </div>
      )}
    </div>
  )
}
