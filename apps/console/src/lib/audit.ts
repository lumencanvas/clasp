// The audit log: what each action means in words, for the log on People
// and Recent changes on the Overview. Actions are the ones
// crates/clasp-console records.
import type { AuditEntry } from './api'

const DID: Record<string, string> = {
  setup: 'set up the console', 'create-admin': 'made the first admin', 'sign-in': 'signed in as', 'sign-in-failed': 'failed to sign in as',
  'change-password': 'changed their password', 'add-person': 'added', 'remove-person': 'removed', 'rename-person': 'renamed',
  'set-role': 'changed the role of', 'set-namespaces': 'set the namespaces of', 'set-password': 'set a password for', 'reset-password': 'reset the password of', lock: 'locked', unlock: 'unlocked',
  set: 'set', publish: 'published an event on', disconnect: 'disconnected',
  'mint-key': 'made a key for', 'revoke-key': 'revoked the key for', 'forget-key': 'forgot the key for',
  'add-rule': 'added the rule', 'change-rule': 'changed the rule', 'enable-rule': 'turned on the rule', 'disable-rule': 'turned off the rule', 'remove-rule': 'removed the rule',
  'add-bridge': 'added', 'change-bridge': 'changed', 'remove-bridge': 'removed', 'restart-bridge': 'restarted',
  'change-settings': 'changed', 'change-app-config': 'gave a new app config to', 'keep-settings': 'kept the change to', 'undo-settings': 'undid the change to', restart: 'restarted the relay from',
  'mint-api-key': 'made a script key for', 'revoke-api-key': 'revoked the script key for',
  'set-log-level': 'changed the log level to', 'support-bundle': 'downloaded a support bundle for', 'export-audit': 'saved the audit log:',
}

/** An action in words, or as recorded when it has none. */
export const did = (action: string): string => DID[action] ?? action

// Where the words lean on what follows ("added" bridge x), the filter
// says what it was done to.
const KIND: Record<string, string> = {
  'add-person': 'added a person', 'remove-person': 'removed a person', 'rename-person': 'renamed a person', 'set-role': 'changed a role', 'set-namespaces': 'changed where a developer works',
  'set-password': 'set a password', 'reset-password': 'reset a password', lock: 'locked a person', unlock: 'unlocked a person',
  set: 'set a value', disconnect: 'disconnected a client',
  'add-bridge': 'added a bridge', 'change-bridge': 'changed a bridge', 'remove-bridge': 'removed a bridge', 'restart-bridge': 'restarted a bridge',
  'change-settings': 'changed the settings', 'change-app-config': 'gave a new app config', 'keep-settings': 'kept a settings change', 'undo-settings': 'undid a settings change',
}

/**
 * Actions to filter by, in words without the word that leads into what it
 * was done to ("made a key", not "made a key for"); where two read the
 * same ("added" a person or a bridge), the action's name tells them apart.
 */
export function kinds(actions: string[]): { action: string; label: string }[] {
  const bare = (a: string) => KIND[a] ?? did(a).replace(/( to| for| of| on| as| from|:)$/, '')
  const seen = new Map<string, number>()
  for (const a of actions) seen.set(bare(a), (seen.get(bare(a)) ?? 0) + 1)
  return actions
    .map((a) => ({ action: a, label: (seen.get(bare(a)) ?? 0) > 1 ? `${bare(a)} (${a})` : bare(a) }))
    .sort((x, y) => x.label.localeCompare(y.label))
}

export interface AuditBody {
  entries: AuditEntry[]
  intact: boolean
  broken_at: number | null
  /** Entries the filter lets through, of `total`. */
  matching: number
  total: number
  actors: string[]
  actions: string[]
}
