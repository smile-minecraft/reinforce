import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { ContentBlock, KnowledgeCard, Pin } from '../api/types'
import {
  applyVisibleEntityPatch,
  formatTopicsInput,
  parseTopicsInput,
} from '../workspace/workbenchModel.ts'
import { BlockWysiwygEditor } from './BlockWysiwygEditor.tsx'
import { updateContentBlockText } from './markdownEditorState.ts'

export type ContentPinField = 'blocks' | 'stem_blocks' | 'explanation_blocks' | 'shared_stem_blocks'

function patchFields<T extends object>(value: T, fields: Partial<T>): T {
  return applyVisibleEntityPatch(
    value as unknown as Record<string, unknown>,
    fields as Record<string, unknown>,
  ) as unknown as T
}

/** Keeps raw separator typing intact while propagating parsed list items immediately. */
export function DelimitedInput<T>({
  value,
  serialize,
  parse,
  onCommit,
  disabled,
  className,
}: {
  value: T
  serialize: (value: T) => string
  parse: (raw: string) => T
  onCommit: (next: T) => void
  disabled?: boolean
  className: string
}) {
  const serialized = serialize(value)
  const [text, setText] = useState(serialized)
  const [synced, setSynced] = useState(serialized)

  if (serialized !== synced) {
    setSynced(serialized)
    setText(serialized)
  }

  return (
    <input
      type="text"
      value={text}
      disabled={disabled}
      onChange={(e) => {
        const raw = e.target.value
        const parsed = parse(raw)
        setText(raw)
        setSynced(serialize(parsed))
        onCommit(parsed)
      }}
      onBlur={() => setText(serialized)}
      className={className}
    />
  )
}

export function PinTermFields({
  pin,
  pinIndex,
  disabled,
  onPinChange,
}: {
  pin: Pin
  pinIndex: number
  disabled: boolean
  onPinChange: (pinIndex: number, patch: Partial<Pin>) => void
}) {
  const { t } = useTranslation()
  const inputClass = 'mt-1 min-h-10 w-full rounded-block border border-border bg-canvas px-2.5 text-xs text-ink'

  return (
    <div className="grid grid-cols-1 gap-2 border-b border-border/60 pb-2.5 last:border-none last:pb-0 sm:grid-cols-2">
      <label className="block text-xs font-medium text-ink">
        {t('triage.fieldPinTerm', { no: pin.no })}
        <input
          type="text"
          value={pin.term_primary}
          disabled={disabled}
          onChange={(e) => onPinChange(pinIndex, { term_primary: e.target.value })}
          className={inputClass}
        />
      </label>
      <label className="block text-xs font-medium text-ink">
        {t('triage.fieldPinSecondary')}
        <input
          type="text"
          value={pin.term_secondary ?? ''}
          disabled={disabled}
          onChange={(e) => onPinChange(pinIndex, { term_secondary: e.target.value || null })}
          className={inputClass}
        />
      </label>
      <label className="block text-xs font-medium text-ink sm:col-span-2">
        {t('triage.fieldPinDetail')}
        <input
          type="text"
          value={pin.detail ?? ''}
          disabled={disabled}
          onChange={(e) => onPinChange(pinIndex, { detail: e.target.value || null })}
          className={inputClass}
        />
      </label>
    </div>
  )
}

export function KnowledgeFieldsEditor({
  card,
  onChange,
  readOnly = false,
  renderPins,
}: {
  card: KnowledgeCard
  onChange: (next: KnowledgeCard) => void
  readOnly?: boolean
  renderPins?: (
    block: Extract<ContentBlock, { type: 'interactive_pins' }>,
    target: { field: ContentPinField; blockIndex: number },
  ) => ReactNode
}) {
  const { t } = useTranslation()
  const inputClass = 'mt-1 min-h-11 w-full rounded-block border border-border bg-canvas px-3 text-sm text-ink'

  function updatePin(blockIndex: number, pinIndex: number, patch: Partial<Pin>) {
    const blocks = card.blocks.map((block, index) => {
      if (index !== blockIndex || block.type !== 'interactive_pins') return block
      return {
        ...block,
        pins: block.pins.map((pin, i) => (i === pinIndex ? { ...pin, ...patch } : pin)),
      }
    })
    onChange(patchFields(card, { blocks }))
  }

  return (
    <div className="space-y-3">
      <label className="block text-xs font-medium text-ink">
        {t('triage.fieldTitle')}
        <input
          type="text"
          value={card.title}
          disabled={readOnly}
          onChange={(e) => onChange(patchFields(card, { title: e.target.value }))}
          className={inputClass}
        />
      </label>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <label className="block text-xs font-medium text-ink">
          {t('triage.fieldSubject')}
          <input
            type="text"
            value={card.subject}
            disabled={readOnly}
            onChange={(e) => onChange(patchFields(card, { subject: e.target.value }))}
            className={inputClass}
          />
        </label>
        <label className="block text-xs font-medium text-ink">
          {t('triage.fieldTopics')}
          <DelimitedInput
            value={card.topics}
            serialize={formatTopicsInput}
            parse={parseTopicsInput}
            disabled={readOnly}
            onCommit={(topics) => onChange(patchFields(card, { topics }))}
            className={inputClass}
          />
        </label>
      </div>

      {card.blocks.map((block, index) => {
        if (block.type === 'markdown') {
          return (
            <BlockWysiwygEditor
              key={`md-${index}`}
              value={block.text}
              readOnly={readOnly}
              label={t('triage.fieldMarkdown', { index: index + 1 })}
              onChange={(text) =>
                onChange(
                  updateContentBlockText(
                    card as unknown as Record<string, unknown>,
                    'blocks',
                    index,
                    text,
                  ) as unknown as KnowledgeCard,
                )
              }
            />
          )
        }
        if (block.type === 'interactive_pins') {
          return (
            <div key={`pins-${index}`} className="space-y-2 rounded-block border border-border bg-subtle/40 p-3">
              {renderPins?.(block, { field: 'blocks', blockIndex: index })}
              <div className="space-y-2">
                {block.pins.map((pin, pinIndex) => (
                  <PinTermFields
                    key={`${pin.no}-${pinIndex}`}
                    pin={pin}
                    pinIndex={pinIndex}
                    disabled={readOnly}
                    onPinChange={(at, patch) => updatePin(index, at, patch)}
                  />
                ))}
              </div>
            </div>
          )
        }
        return (
          <div key={`other-${index}`} className="rounded-block border border-border bg-subtle/40 p-3 text-xs text-ink-muted">
            {block.type}
          </div>
        )
      })}
    </div>
  )
}
