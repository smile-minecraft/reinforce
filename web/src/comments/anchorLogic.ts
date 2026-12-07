import type { CommentAnchor, TextQuoteSelector } from '../api/types'

/**
 * TextQuoteSelector anchoring for reading-page comments, following the Web
 * Annotation model: the selected words plus the text that surrounded them
 * when the comment was left. Prefix and suffix widen towards the edges of
 * the block, so an insertion before the quoted passage moves nothing.
 */
const CONTEXT_CHARS = 32

export interface AnchorText {
  /** Block the quote was read from, for the hint and for detached checks. */
  block_ref: string | null
  /** Visible text of that block on the page. */
  text: string
}

export interface LocatedQuote {
  /** False when the quote can no longer be found: the thread is detached. */
  found: boolean
  /** The block that holds the quote today. */
  blockRef: string | null
  /** Offsets of the quote inside that block's text. */
  start: number
  end: number
}

function normalizeWhitespace(text: string): string {
  return text.replace(/\s+/g, ' ')
}

function squeeze(text: string): { text: string; map: number[] } {
  const out: string[] = []
  const map: number[] = []
  let lastWasSpace = true
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i]
    if (ch === ' ' || ch === '\t' || ch === '\n' || ch === '\r' || ch === '\f') {
      if (!lastWasSpace) {
        out.push(' ')
        map.push(i)
      }
      lastWasSpace = true
    } else {
      out.push(ch)
      map.push(i)
      lastWasSpace = false
    }
  }
  while (out.length > 0 && out[out.length - 1] === ' ') {
    out.pop()
    map.pop()
  }
  return { text: out.join(''), map }
}

/** The words a selection covers, read for quoting rather than for display. */
export function quoteFromSelection(selectedText: string): { exact: string } {
  return { exact: normalizeWhitespace(selectedText.trim()) }
}

/**
 * Captures the selector for a fresh selection. The context is read from the
 * block the selection sits in, so the quote survives edits elsewhere.
 */
export function selectorFromSelection(
  selectedText: string,
  blockText: string,
  blockRef: string | null,
): CommentAnchor {
  const exact = normalizeWhitespace(selectedText.trim())
  const block = normalizeWhitespace(blockText)
  const at = exact ? block.indexOf(exact) : -1
  if (at < 0) {
    return { exact, prefix: '', suffix: '', block_hint: block.slice(0, CONTEXT_CHARS), block_ref: blockRef }
  }
  return {
    exact,
    prefix: block.slice(Math.max(0, at - CONTEXT_CHARS), at),
    suffix: block.slice(at + exact.length, at + exact.length + CONTEXT_CHARS),
    block_hint: block.slice(0, CONTEXT_CHARS),
    block_ref: blockRef,
  }
}

function contextScore(block: string, selector: TextQuoteSelector): number {
  const exact = normalizeWhitespace(selector.exact)
  if (!exact || !block.includes(exact)) return -1
  let score = 0
  const prefix = normalizeWhitespace(selector.prefix)
  if (prefix && block.includes(prefix + exact)) score += 2
  else if (prefix && block.includes(prefix.slice(-12))) score += 1
  const suffix = normalizeWhitespace(selector.suffix)
  if (suffix && block.includes(exact + suffix)) score += 2
  else if (suffix && block.includes(suffix.slice(0, 12))) score += 1
  const hint = selector.block_hint ? normalizeWhitespace(selector.block_hint) : ''
  if (hint && block.startsWith(hint)) score += 1
  return score
}

/**
 * Finds a quote among a page's blocks. The stored block leads when it still
 * holds the words; otherwise the best context match wins. A quote that is
 * gone everywhere comes back not found, and the thread reads as detached.
 */
export function locateQuote(selector: TextQuoteSelector, blocks: AnchorText[]): LocatedQuote {
  const exact = normalizeWhitespace(selector.exact)
  if (!exact) return { found: false, blockRef: null, start: -1, end: -1 }
  const prepared = blocks.map((block) => ({ ref: block.block_ref, text: normalizeWhitespace(block.text) }))
  const preferred = selector.block_hint
  const ordered = [...prepared].sort((a, b) => {
    const aHint = preferred && a.text.startsWith(normalizeWhitespace(preferred)) ? 0 : 1
    const bHint = preferred && b.text.startsWith(normalizeWhitespace(preferred)) ? 0 : 1
    return aHint - bHint
  })
  let best: { ref: string | null; text: string; score: number } | null = null
  for (const block of ordered) {
    const score = contextScore(block.text, selector)
    if (score >= 0 && (!best || score > best.score)) best = { ...block, score }
  }
  if (!best) return { found: false, blockRef: null, start: -1, end: -1 }
  const start = best.text.indexOf(exact)
  return { found: true, blockRef: best.ref, start, end: start + exact.length }
}

/**
 * Locates a quote inside one rendered block, mapping the match back to the
 * offsets of the block's real text (markdown markup and extra whitespace
 * included), so a DOM range can be rebuilt from it.
 */
export function locateInBlock(
  selector: TextQuoteSelector,
  blockText: string,
): { start: number; end: number } | null {
  const exact = normalizeWhitespace(selector.exact)
  if (!exact) return null
  const { text, map } = squeeze(blockText)
  const at = text.indexOf(exact)
  if (at < 0) return null
  const start = map[at]
  const mappedEnd = map[at + exact.length - 1]
  if (start === undefined || mappedEnd === undefined) return null
  return { start, end: mappedEnd + 1 }
}

/** True when the quoted words are gone from every block: the thread detached. */
export function isDetached(selector: TextQuoteSelector, blockTexts: string[]): boolean {
  const exact = normalizeWhitespace(selector.exact)
  if (!exact) return true
  return !blockTexts.some((text) => normalizeWhitespace(text).includes(exact))
}
