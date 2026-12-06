import type { ButtonHTMLAttributes, ReactNode } from 'react'

/**
 * What a tag means. The dot carries the colour; the label always carries the
 * meaning, so no state is told by colour alone.
 */
export type PillTone = 'neutral' | 'info' | 'ok' | 'warn' | 'bad' | 'accent'

/** A read-only tag: status, kind, subject, author, verification. */
export function Pill({
  tone = 'neutral',
  children,
  className,
  title,
}: {
  tone?: PillTone
  children: ReactNode
  className?: string
  title?: string
}) {
  return (
    <span className={className ? `rf-pill ${className}` : 'rf-pill'} data-tone={tone} title={title}>
      {children}
    </span>
  )
}

/** A row of tags that wraps on narrow screens. */
export function PillRow({
  children,
  className,
  label,
}: {
  children: ReactNode
  className?: string
  /** Names the group for assistive tech when the tags have no visible heading. */
  label?: string
}) {
  return (
    <div
      className={className ? `rf-pill-row ${className}` : 'rf-pill-row'}
      role={label ? 'group' : undefined}
      aria-label={label}
    >
      {children}
    </div>
  )
}

/**
 * A tag that filters. It keeps the tag's shape; the dot fills when it is on,
 * and `aria-pressed` tells assistive tech the same.
 */
export function PillToggle({
  pressed,
  tone = 'accent',
  children,
  className,
  ...rest
}: {
  pressed: boolean
  tone?: PillTone
  children: ReactNode
} & Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'aria-pressed' | 'children'>) {
  return (
    <button
      type="button"
      {...rest}
      aria-pressed={pressed}
      data-tone={tone}
      className={className ? `rf-pill rf-pill-toggle ${className}` : 'rf-pill rf-pill-toggle'}
    >
      {children}
    </button>
  )
}

/** A knowledge card's subject and topics, as list rows show them. */
export function CardTagRow({ subject, topics }: { subject: string; topics: string[] }) {
  return (
    <PillRow>
      <Pill tone="accent">{subject}</Pill>
      {topics.map((topic, idx) => (
        <Pill key={`${idx}:${topic}`}>{topic}</Pill>
      ))}
    </PillRow>
  )
}
