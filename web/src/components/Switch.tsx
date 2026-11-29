/** Applies immediately; use a checkbox when the change waits for a save. */
export function Switch({
  checked,
  disabled = false,
  labelledBy,
  describedBy,
  onChange,
}: {
  checked: boolean
  disabled?: boolean
  labelledBy: string
  describedBy?: string
  onChange: (next: boolean) => void
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-labelledby={labelledBy}
      aria-describedby={describedBy}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className="group flex h-10 w-14 shrink-0 items-center justify-center rounded-full disabled:opacity-60"
    >
      <span
        className={`flex h-6 w-11 items-center rounded-full border px-0.5 transition-colors duration-150 ${
          checked ? 'border-accent bg-accent' : 'border-control bg-subtle'
        }`}
      >
        <span
          className={`h-4.5 w-4.5 rounded-full transition-transform duration-200 ease-out ${
            checked ? 'translate-x-5 bg-on-accent' : 'translate-x-0 bg-ink-muted'
          }`}
        />
      </span>
    </button>
  )
}
