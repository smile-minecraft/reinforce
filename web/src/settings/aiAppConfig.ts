import { buildHttpConfig } from './settingsLogic.ts'

/** One AI app the connect flow can target. Order is presentational only. */
export interface AiApp {
  /** Stable id used in i18n keys (`agents.apps.<id>`). */
  id: string
  /** Shown on the app choice card. */
  name: string
  /** How the copied text should look for this app. */
  format: 'json' | 'url'
}

/**
 * Apps offered by the connect flow, in display order.
 *
 * Claude, Cursor and "other" MCP clients read the same JSON shape. ChatGPT
 * takes the bare MCP url (it asks the user to sign in on first use), so its
 * copied text is the url alone.
 */
export const AI_APPS: AiApp[] = [
  { id: 'claude', name: 'Claude', format: 'json' },
  { id: 'chatgpt', name: 'ChatGPT', format: 'url' },
  { id: 'cursor', name: 'Cursor', format: 'json' },
  { id: 'other', name: 'Other', format: 'json' },
]

/** Bare MCP url the server is listening on (no trailing slash handling). */
export function mcpUrl(origin: string): string {
  return `${origin.replace(/\/+$/, '')}/mcp`
}

/**
 * Text to copy for an app, key already filled in when one is needed.
 *
 * Invite mode puts the connection key in the Authorization header inside
 * the JSON (or, for the url-only app, leaves the url bare because that app
 * signs in through the browser instead). Single mode needs no key at all.
 */
export function buildAppConfig(app: AiApp, origin: string, inviteMode: boolean, token?: string): string {
  if (app.format === 'url') return mcpUrl(origin)
  return buildHttpConfig(origin, inviteMode, token)
}

/** Whether this app copy carries the connection key inside the text. */
export function configCarriesKey(app: AiApp, inviteMode: boolean): boolean {
  return inviteMode && app.format === 'json'
}

/** Suggested connection name, e.g. "ChatGPT · read + submit proposals". */
export function suggestedConnectionName(
  appName: string,
  planLabel: string,
  unnamedPlanLabel: string,
): string {
  return planLabel ? `${appName} · ${planLabel}` : `${appName} · ${unnamedPlanLabel}`
}
