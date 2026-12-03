import {
  useLayoutEffect,
  useRef,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
  type RefObject,
} from 'react'

/** Textarea that keeps the reading typography and grows with its content. */
export function AutoGrowTextarea({
  value,
  onChange,
  onKeyDown,
  label,
  placeholder,
  className = '',
  textareaRef,
}: {
  value: string
  onChange: (value: string) => void
  onKeyDown?: (event: ReactKeyboardEvent<HTMLTextAreaElement>) => void
  label: string
  placeholder?: string
  className?: string
  textareaRef?: RefObject<HTMLTextAreaElement | null>
}) {
  const localRef = useRef<HTMLTextAreaElement | null>(null)
  const ref = textareaRef ?? localRef

  useLayoutEffect(() => {
    const element = ref.current
    if (!element) return
    element.style.height = 'auto'
    element.style.height = `${element.scrollHeight}px`
  }, [value, ref])

  return (
    <textarea
      ref={ref}
      rows={1}
      aria-label={label}
      placeholder={placeholder}
      value={value}
      onChange={(event) => onChange(event.target.value)}
      onKeyDown={onKeyDown}
      className={`rf-inline-input w-full resize-none overflow-hidden border-0 bg-transparent p-0 text-ink outline-none ${className}`}
      style={{ font: 'inherit', lineHeight: 'inherit', letterSpacing: 'inherit' }}
    />
  )
}

/** All inline editing controls keep a 44px touch target on phone. */
export function EditIconButton({
  label,
  title,
  onClick,
  children,
  disabled = false,
  pressed,
  danger = false,
}: {
  label: string
  title?: string
  onClick: () => void
  children: ReactNode
  disabled?: boolean
  pressed?: boolean
  danger?: boolean
}) {
  return (
    <button
      type="button"
      aria-label={label}
      aria-pressed={pressed}
      title={title ?? label}
      disabled={disabled}
      onClick={onClick}
      className={`rf-inline-icon-btn inline-flex min-h-11 min-w-11 items-center justify-center rounded-lg border text-sm font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40 ${
        pressed
          ? 'border-accent bg-accent-soft text-accent'
          : danger
            ? 'border-border bg-surface text-bad hover:bg-bad-soft'
            : 'border-border bg-surface text-ink hover:bg-subtle'
      }`}
    >
      {children}
    </button>
  )
}

export function EditTextField({
  label,
  value,
  onChange,
  placeholder,
  type = 'text',
  className = '',
}: {
  label: string
  value: string
  onChange: (value: string) => void
  placeholder?: string
  type?: 'text' | 'url'
  className?: string
}) {
  return (
    <label className="block min-w-0 space-y-1 text-xs text-ink-muted">
      <span>{label}</span>
      <input
        type={type}
        aria-label={label}
        value={value}
        placeholder={placeholder}
        onChange={(event) => onChange(event.target.value)}
        className={`rf-inline-input min-h-11 w-full rounded-lg border border-border bg-canvas px-2.5 py-1.5 text-sm text-ink ${className}`}
      />
    </label>
  )
}

export function FloatingToolbar({ children }: { children: ReactNode }) {
  return (
    <div className="rf-inline-toolbar sticky top-0 z-20 mb-2 flex flex-wrap items-center gap-1.5 rounded-lg border border-accent/40 bg-surface/95 px-2 py-1.5 shadow-sm backdrop-blur">
      {children}
    </div>
  )
}

export function BlockShell({
  children,
  active,
  onActivate,
  label,
  className = '',
}: {
  children: ReactNode
  active: boolean
  onActivate?: () => void
  label?: string
  className?: string
}) {
  return (
    <div
      role={onActivate ? 'button' : undefined}
      tabIndex={onActivate ? 0 : undefined}
      onClick={onActivate}
      onKeyDown={
        onActivate
          ? (event) => {
              if (event.key === 'Enter' || event.key === ' ') {
                event.preventDefault()
                onActivate()
              }
            }
          : undefined
      }
      data-no-swipe={onActivate ? 'true' : undefined}
      aria-label={label}
      className={`rf-inline-block rounded-lg border transition-colors ${
        active ? 'border-accent bg-surface' : 'border-transparent hover:border-border'
      } ${onActivate ? 'cursor-text px-2 py-1' : 'px-2 py-1'} ${className}`}
    >
      {children}
    </div>
  )
}
