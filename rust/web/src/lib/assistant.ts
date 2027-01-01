// AI troubleshooting as the console shows it: the types of `/api/assistant`,
// the owner's clicks, and the assistant's calls in plain words.
import { posixHost } from './platform';

export interface AssistantRequest {
  id: string;
  /** Both are the assistant's own words. */
  client: string;
  reason: string;
  remaining_seconds: number;
}
/** What an access covers only once the owner turns it on. */
export type AssistantRight = 'log' | 'suggest';
export interface AssistantGrant {
  id: string;
  rights: Record<AssistantRight, boolean>;
  client: string;
  reason: string;
  /** Null without a fixed end. */
  remaining_seconds: number | null;
}
export interface AssistantCall {
  seconds_ago: number;
  call: string;
  ok: boolean;
  /** How often since the access began. */
  times: number;
}
export type ProposalState = 'waiting' | 'applied' | 'declined' | 'undone' | 'lapsed';
export interface AssistantProposal {
  id: string;
  state: ProposalState;
  /** The device it is for; absent for all devices. */
  device?: string;
  changes: { setting: string; label: string; from: string; to: string }[];
  reason: string;
}
/** How long an access lasts: `mcp_troubleshooting_duration`. */
export type AssistantDuration = '1h' | '4h' | 'restart';
export interface AssistantStatus {
  enabled: boolean;
  /** What the next Allow is for; absent while it is off, and from a host without the choice. */
  duration?: AssistantDuration;
  pending: AssistantRequest | null;
  grant: AssistantGrant | null;
  /** Newest first. */
  activity: AssistantCall[];
  /** Newest first. */
  proposals: AssistantProposal[];
  /** Which device the assistant means by `device-2`. */
  devices: { mark: string; name: string }[];
}

export type AssistantClick =
  | { action: 'allow'; id: string; duration?: AssistantDuration }
  | { action: 'deny' | 'apply' | 'decline' | 'undo'; id: string }
  | { action: 'right'; id: string; right: AssistantRight; on: boolean }
  | { action: 'end' };

export const ASSISTANT_PATH = '/api/assistant';
/** Where the console shows the requests. */
export const ASSISTANT_PAGE = '/settings/advanced?setting=mcp_troubleshooting_enabled';

type Json = <T>(method: 'GET' | 'POST', path: string, body?: unknown) => Promise<T>;

export function assistantEndpoints(json: Json) {
  return {
    status: () => json<AssistantStatus>('GET', ASSISTANT_PATH),
    click: (click: AssistantClick) => json<AssistantStatus>('POST', ASSISTANT_PATH, click),
  };
}

const CALLS: Record<string, string> = {
  request: 'Asked for access',
  overview: 'Read the overview of this PC',
  streams: 'Read the last streams',
  live: 'Watched the running stream',
  doctor: 'Asked what limits a stream',
  logs: 'Read the log, without the names and addresses Rubylight knows',
  settings: 'Read the streaming settings',
  propose: 'Suggested a settings change',
  proposals: 'Checked your answer to a suggestion',
};
/** A call in plain words; one from a newer host by its name. */
export const callText = (call: string) => CALLS[call] ?? call;

export interface RightText {
  right: AssistantRight;
  /** What it means while it is on, and while it is off. */
  on: string;
  off: string;
  allow: string;
  withdraw: string;
}
/** Both are off when an access starts. */
export const RIGHTS: readonly RightText[] = [
  {
    right: 'log',
    on: 'It can read the log. Names, addresses and paths Rubylight recognizes are left out, but a filter can miss one.',
    off: 'It cannot read the log.',
    allow: 'Let it read the log',
    withdraw: 'Stop it reading the log',
  },
  {
    right: 'suggest',
    on: 'It can suggest settings. Nothing changes until you press Apply.',
    off: 'It cannot suggest settings.',
    allow: 'Let it suggest settings',
    withdraw: 'Stop its suggestions',
  },
];

const STATES: Record<ProposalState, string> = {
  waiting: 'Waiting for you',
  applied: 'Applied',
  declined: 'Declined',
  undone: 'Undone',
  lapsed: 'No longer open',
};
export const stateText = (state: ProposalState) => STATES[state] ?? state;

/** What the prompt says about the end of the access, and what its button says. */
export const DURATIONS: Record<AssistantDuration, { ends: string; allow: string }> = {
  '1h': { ends: 'This access ends after one hour.', allow: 'Allow for one hour' },
  '4h': { ends: 'This access ends after 4 hours.', allow: 'Allow for 4 hours' },
  restart: {
    ends: 'This access has no fixed end. It lasts until the PC restarts, unless you end it earlier.',
    allow: 'Allow until the PC restarts',
  },
};

/**
 * The Allow for what the prompt showed. A host without the choice allows for one hour and
 * refuses a field it does not know, so it gets none.
 */
export const allowClick = ({ duration }: AssistantStatus, id: string): AssistantClick =>
  duration === undefined ? { action: 'allow', id } : { action: 'allow', id, duration };

/** "3 h 5 min", "42 min", or "less than a minute". */
export function timeLeft(seconds: number): string {
  if (seconds < 60) return 'less than a minute';
  if (seconds <= 3600) return `${Math.ceil(seconds / 60)} min`;
  const total = Math.ceil(seconds / 60);
  const hours = Math.floor(total / 60);
  const minutes = total % 60;
  return `${hours} h ${minutes} min`;
}

/** The entry for an MCP client. It holds no secret: consent comes from a click. */
export function assistantConfigSnippet(): string {
  return JSON.stringify(
    {
      mcpServers: {
        'rubylight-troubleshoot': {
          command: posixHost ? 'rubylight-mcp' : 'C:\\Program Files\\Rubylight\\rubylight-mcp.exe',
          args: ['--troubleshoot'],
        },
      },
    },
    null,
    2,
  );
}
