import { useCallback, useEffect, useRef, useState } from 'react'
import { isUploadCancelled } from '../api/client.ts'
import type { Resource } from '../api/types.ts'
import { ImageUploadError, uploadImageFile } from './imageUpload.ts'
import type { UploadFailure } from './uploadModel.ts'

export type UploadPhase = 'idle' | 'uploading' | 'error'

export interface ImageUploadState {
  phase: UploadPhase
  /** 0–1 while uploading, so the bar and the percentage never disagree. */
  progress: number
  failure: UploadFailure | null
  start: (file: File) => Promise<Resource | null>
  cancel: () => void
  reset: () => void
}

/** Drives one upload at a time; cancelling aborts the request and keeps no state. */
export function useImageUpload(): ImageUploadState {
  const [phase, setPhase] = useState<UploadPhase>('idle')
  const [progress, setProgress] = useState(0)
  const [failure, setFailure] = useState<UploadFailure | null>(null)
  const controllerRef = useRef<AbortController | null>(null)

  useEffect(() => {
    return () => {
      controllerRef.current?.abort()
    }
  }, [])

  const reset = useCallback(() => {
    setPhase('idle')
    setProgress(0)
    setFailure(null)
  }, [])

  const cancel = useCallback(() => {
    controllerRef.current?.abort()
    controllerRef.current = null
    setPhase('idle')
    setProgress(0)
    setFailure(null)
  }, [])

  const start = useCallback(async (file: File): Promise<Resource | null> => {
    controllerRef.current?.abort()
    const controller = new AbortController()
    controllerRef.current = controller
    setPhase('uploading')
    setProgress(0)
    setFailure(null)
    try {
      const resource = await uploadImageFile({
        file,
        signal: controller.signal,
        onProgress: (fraction) => {
          if (controller.signal.aborted) return
          setProgress(Math.min(1, Math.max(0, fraction)))
        },
      })
      if (controller.signal.aborted) return null
      setPhase('idle')
      setProgress(1)
      return resource
    } catch (error) {
      if (controller.signal.aborted || isUploadCancelled(error)) {
        setPhase('idle')
        setProgress(0)
        return null
      }
      setPhase('error')
      setProgress(0)
      setFailure(error instanceof ImageUploadError ? error.failure : { code: 'unknown' })
      return null
    } finally {
      if (controllerRef.current === controller) controllerRef.current = null
    }
  }, [])

  return { phase, progress, failure, start, cancel, reset }
}
