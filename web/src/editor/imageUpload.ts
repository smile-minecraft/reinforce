/**
 * One image upload, start to finish: mint a one-time ticket, check the file
 * against the limits the server reported, then redeem the ticket with the
 * bytes. A failure carries a classified reason so the surface never shows raw
 * server wording.
 */
import { api, isUploadCancelled } from '../api/client.ts'
import type { Resource } from '../api/types.ts'
import {
  checkUploadFile,
  classifyUploadError,
  imageMimeForFile,
  type UploadFailure,
} from './uploadModel.ts'

export class ImageUploadError extends Error {
  readonly failure: UploadFailure

  constructor(failure: UploadFailure) {
    super(failure.code)
    this.name = 'ImageUploadError'
    this.failure = failure
  }
}

export async function uploadImageFile({
  file,
  onProgress,
  signal,
}: {
  file: File
  onProgress?: (fraction: number) => void
  signal?: AbortSignal
}): Promise<Resource> {
  const declaredMime = imageMimeForFile(file)
  if (!declaredMime) throw new ImageUploadError({ code: 'mime' })

  let ticket
  try {
    ticket = await api.createUploadTicket({
      title: file.name || 'image',
      kind: 'image',
      mime: declaredMime,
    })
  } catch (error) {
    if (isUploadCancelled(error)) throw error
    throw new ImageUploadError(classifyUploadError(error))
  }

  const rejection = checkUploadFile(file, ticket)
  if (rejection) throw new ImageUploadError(rejection)

  try {
    return await api.uploadFileToTicket({
      uploadUrl: ticket.upload_url,
      file,
      onProgress,
      signal,
    })
  } catch (error) {
    if (isUploadCancelled(error)) throw error
    throw new ImageUploadError(classifyUploadError(error))
  }
}
