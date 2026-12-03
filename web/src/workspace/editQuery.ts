import { useCallback, useState } from 'react'
import { useSearchParams } from 'react-router'

const EDIT_PARAM = 'edit'

/**
 * Reading pages open their inline editor when a legacy `/edit/:kind/:id`
 * link lands with `?edit=1`. Leaving editing drops the flag, so a reload
 * always returns to reading.
 */
export function useEditingMode(): [boolean, (next: boolean) => void] {
  const [params, setParams] = useSearchParams()
  const [editing, setEditing] = useState(() => params.get(EDIT_PARAM) === '1')

  const change = useCallback(
    (next: boolean) => {
      setEditing(next)
      if (next || params.get(EDIT_PARAM) !== '1') return
      const remaining = new URLSearchParams(params)
      remaining.delete(EDIT_PARAM)
      setParams(remaining, { replace: true })
    },
    [params, setParams],
  )

  return [editing, change]
}
