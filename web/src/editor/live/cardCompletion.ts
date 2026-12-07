import type { Completion, CompletionContext, CompletionResult } from '@codemirror/autocomplete'
import type { EditorView } from '@codemirror/view'

export interface CardCandidate {
  id: string
  title: string
  subject: string
}

const TRIGGER_RE = /!?\[\[[^\]\n]*$/
const MAX_OPTIONS = 30

/**
 * Cards that match what follows `[[`: titles that start with the query come
 * first, then titles that contain it; an empty query lists recent cards.
 */
export function rankCardMatches(cards: CardCandidate[], query: string): CardCandidate[] {
  const needle = query.trim().toLocaleLowerCase()
  if (!needle) return cards.slice(0, MAX_OPTIONS)
  const starts: CardCandidate[] = []
  const contains: CardCandidate[] = []
  for (const card of cards) {
    const title = card.title.toLocaleLowerCase()
    if (title.startsWith(needle)) starts.push(card)
    else if (title.includes(needle)) contains.push(card)
  }
  return [...starts, ...contains].slice(0, MAX_OPTIONS)
}

/** The `![[target]]` an embed of this card should use: its title when unique. */
export function embedTargetFor(card: CardCandidate, cards: CardCandidate[]): string {
  const sameTitle = cards.filter((other) => other.title === card.title)
  return sameTitle.length === 1 && !card.title.includes(']') ? card.title : card.id
}

/** Finds the card an `![[target]]` names: by id first, then by exact title. */
export function resolveEmbedTarget(cards: CardCandidate[], target: string): CardCandidate | null {
  const trimmed = target.trim()
  const byId = cards.find((card) => card.id === trimmed)
  if (byId) return byId
  const byTitle = cards.filter((card) => card.title === trimmed)
  return byTitle.length === 1 ? byTitle[0] : null
}

function insertEmbed(view: EditorView, from: number, to: number, target: string) {
  const after = view.state.sliceDoc(to, to + 2) === ']]' ? to + 2 : to
  const text = `![[${target}]]`
  view.dispatch({
    changes: { from, to: after, insert: text },
    selection: { anchor: from + text.length },
    userEvent: 'input.complete',
  })
}

/**
 * `[[` opens a search over the cards this account can see; picking one writes
 * an `![[title]]` embed. With `onCreate`, an unknown title can become a new
 * private card on the spot.
 */
export function cardCompletionSource(options: {
  cards: () => CardCandidate[]
  createLabel: (title: string) => string
  onCreate?: (title: string) => Promise<CardCandidate | null>
}) {
  return (context: CompletionContext): CompletionResult | null => {
    const match = context.matchBefore(TRIGGER_RE)
    if (!match) return null
    const query = match.text.replace(/^!?\[\[/, '')
    const cards = options.cards()
    const ranked = rankCardMatches(cards, query)
    const completions: Completion[] = ranked.map((card) => ({
      label: card.title,
      detail: card.subject,
      type: 'text',
      apply: (view, _completion, _from, to) =>
        insertEmbed(view, match.from, to, embedTargetFor(card, cards)),
    }))
    const title = query.trim()
    if (options.onCreate && title && !cards.some((card) => card.title === title)) {
      const create = options.onCreate
      completions.push({
        label: options.createLabel(title),
        type: 'keyword',
        boost: -99,
        apply: (view, _completion, _from, to) => {
          void create(title).then((card) => {
            if (card) insertEmbed(view, match.from, to, card.title)
          })
        },
      })
    }
    return { from: match.from, options: completions, filter: false }
  }
}
