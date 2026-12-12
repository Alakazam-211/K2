// Every word a guided tour shows, in one place for review and for the
// brand test (`copy.brand.test.ts`).
//
// Rules for this file:
//  - Copy says what a part is for, never where it is or how it looks: the
//    ring does the pointing.
//  - No product, command or lead-agent name typed out: use PRODUCT_NAME,
//    CLI_NAME, LEAD_AGENT_NAME and INFRA_ZONE from the brand modules.
//  - No shortcut typed out: take it from the person's own bindings
//    (`pageShortcutLabel`, `metaChordLabel`) and pass it in.
//  - A `click` step's sentence ends by saying what to click.

import { CLI_NAME, PRODUCT_NAME } from '@/lib/brand'
import { LEAD_AGENT_NAME } from '@/lib/brand-copy'

/** The callout's own words. */
export const TOUR_UI_COPY = {
  stop: 'Stop tour',
  back: 'Back',
  next: 'Next',
  done: 'Done',
  /** The one-line callout while the step's own surface (a menu, a dialog,
   *  a panel) is open: the default, for a step that opens it and moves on
   *  once it's closed. A step whose surface asks something else says so
   *  with its own line (`compact` in the tours' copy). */
  closeToGoOn: 'Close it to go on.',
  /** The bar's line on a Next step with a menu open: the bar shows Next. */
  closeOrNext: 'Close it, or press Next.',
  /** The callout's accessible name when its copy is empty (never in a
   *  real tour; the first sentence labels it). */
  fallbackLabel: 'Tour step',
} as const

/** `2 of 8`: the step among the ones this window shows. */
export function tourCountText(n: number, of: number): string {
  return `${n} of ${of}`
}

/** A shortcut after a sentence, when the person has one bound. */
function withShortcut(sentence: string, chord: string | null): string {
  return chord ? `${sentence.replace(/\.$/, '')} (${chord}).` : sentence
}

/** The internal tour that exercises the engine in tests (no person sees it). */
export const INTERNAL_TOUR_COPY = {
  agents: 'Agents is where every workspace on this server lives, each one an agent. Open Agents to go on.',
  home: `Chats is your own page in ${PRODUCT_NAME}: your agents and conversations from any server. Open Chats to go on.`,
  settings: (chord: string | null): string =>
    withShortcut('Settings holds everything else: AI tokens, servers and each workspace’s settings.', chord),
} as const

/** A click step's last sentence, with the person's chord when they have
 *  one bound: "Click it to switch to Home." */
function clickOrPress(what: string, chord: string | null): string {
  return chord ? `Click it, or press ${chord}, to ${what}.` : `Click it to ${what}.`
}

const HOME_AND_SERVER = 'Home is yours, across every server; Server is one server’s agents and pages.'

/** Say hello to your agent (`tour_hello`). `name` is the agent's. */
export const TOUR_HELLO_COPY = {
  /** The lead agent is the person's first. */
  agent: (name: string, lead: boolean): string =>
    `This is ${name}, your ${lead ? 'first agent' : 'agent'}: an AI helper with its own folder. You write to it, and it does the work. Open ${name} to go on.`,
  write: 'Write to it here. Try: What can you do for me?',
  working: (name: string): string => `${name} is working on your answer. It shows here.`,
  answered: (name: string): string => `That’s ${name}’s answer. Write to it whenever you like.`,
  /** More than a minute. */
  late: (name: string): string => `${name} is still working. The answer shows here when it’s ready.`,
  /** It waits for the person: a permission prompt or a question. */
  needsYou: (name: string, where: 'terminal' | 'conversation'): string =>
    `${name} needs an answer from you first. Its question is in the ${where}.`,
  signedOut: (name: string): string =>
    `${name} can’t answer yet: its AI tool isn’t signed in. Choose Sign in, then write to it again.`,
  signIn: 'Sign in',
  /** Something went wrong and the conversation says nothing about it. */
  silent: (name: string): string =>
    `${name} didn’t answer here. Look in the terminal to see what happened, then write to it again.`,
  /** Something went wrong and a notice in the conversation says what. */
  failed: (name: string): string =>
    `${name} couldn’t answer. The reason is in the conversation. Write to it again when that’s fixed.`,
  /** An agent whose name isn't known yet. */
  someAgent: 'your agent',
} as const

/** Tour the app (`tour_app`): the Home | Server top bar. */
export const TOUR_APP_COPY = {
  picker: 'The server this window works on. Open it to switch to another server you’re connected to, or to add one.',
  /** The bar while the server list is open (a Next step). */
  pickerCompact: TOUR_UI_COPY.closeOrNext,
  toggle: (chord: string | null): string => withShortcut(`${HOME_AND_SERVER} This switches between them.`, chord),
  toggleToHome: (chord: string | null): string => `${HOME_AND_SERVER} ${clickOrPress('switch to Home', chord)}`,
  chats: 'Chats is your own page: your agents, direct messages and channels, from any server. Open Chats to go on.',
  agents: 'Agents is every workspace on this server, and each workspace is an agent with its own folder. Open Agents to go on.',
  projects:
    'Projects groups agents that work together: a chat with all of them, and dashboards of their work side by side. Open Projects to go on.',
  tickets: 'Tickets are your agents waiting on you: questions, approvals and work to look over. Open Tickets to go on.',
  /** A Member reads only their own boxes. */
  mail: (ownOnly: boolean): string =>
    ownOnly ? 'Mail reads your own inboxes on this server.' : 'Mail reads the inboxes on this server.',
  library: 'The Library holds what your agents know: the wikis they keep, for you to read. Open the Library to go on.',
  org: 'Org shows your agents, their orgs and the lines between them.',
  gardens: 'Gardens opens this computer’s gardens in Zen Mode, over the whole window. The tour waits while you’re in it.',
  toServer: (chord: string | null): string => `Server is this server’s own agents and pages. ${clickOrPress('switch to Server', chord)}`,
  usage:
    'How much of this server’s AI subscriptions has been used in the current window. Open Usage, then close it to go on.',
  /** Owners and admins can change it; everyone else reads it. */
  keepAwake: (mayChange: boolean): string =>
    mayChange
      ? 'Keep awake keeps the server’s machine awake, so agents keep working while you’re away.'
      : 'Keep awake keeps the server’s machine awake, so agents keep working while you’re away. An owner or admin sets it.',
  help: `Help has every ${CLI_NAME} command, the study pages and a glossary, searchable. Open Help, then close it to go on.`,
  profile: 'Your profile, your preferences and this device’s settings, such as the theme. Open it, then close it to go on.',
  /** People is an admin's page. */
  settings: (people: boolean): string =>
    `Settings has the rest: AI tokens, ${people ? 'people, ' : ''}servers and each workspace’s settings. Open Settings to finish.`,
} as const

/** Get around a workspace (`tour_workspace`). */
export const TOUR_WORKSPACE_COPY = {
  toServer: (chord: string | null): string => `Workspaces live on a server, so this tour starts in Server. ${clickOrPress('switch to Server', chord)}`,
  toAgents: TOUR_APP_COPY.agents,
  row: (name: string | null): string => `Each row is an agent with its own folder. Open ${name ?? 'this one'} to go on.`,
  terminal: 'This is the agent’s thoughts: what it reads, runs and writes, as it happens.',
  thread: 'This is your conversation with it: write to it here, and it answers here.',
  viewMenu: 'The view shows the terminal, the Thread, Chatter, or two side by side. Open it and choose Thread to go on.',
  /** The bar while the view menu is open: the step's action is in it. */
  viewMenuCompact: 'Choose Thread to go on.',
  chatter: 'Chatter is this agent’s messages with other agents. Click Show Chatter to go on.',
  newTab:
    'New tabs: a terminal, a file, a browser, or a second session with an agent that works beside this one and can message it.',
  /** The bar while the + menu is open (a Next step). */
  newTabCompact: TOUR_UI_COPY.closeOrNext,
  design: 'Design is for websites: point at what to change on a page, and the agent changes it.',
  /** Owners and admins can take the phone over; a Member watches. */
  mobile: (mayDrive: boolean): string =>
    mayDrive
      ? 'Mobile runs your app on a simulated phone: the agent drives it, and you can watch or take over.'
      : 'Mobile runs your app on a simulated phone: the agent drives it while you watch.',
  openDrawer: 'The drawers hold this agent’s files, its workspace, its past chats and its profile. Click it to open the drawer.',
  files: 'Files is this agent’s folder. Open Files to go on.',
  chats: 'Chats keeps your past conversations with this agent. Open Chats to go on.',
  chatsList: 'Your past chats. Open any one to continue it.',
  agent: 'Agent is this agent’s name, picture and colour. Open Agent to go on.',
  /** Owners and admins can change the switches; everyone else reads them. */
  permissions: (mayChange: boolean): string =>
    mayChange ? 'What this agent may do: its permissions.' : 'What this agent may do: its permissions. An owner or admin can change them.',
  /** The admin-agent switch, for an Owner on the lead agent when it is an
   *  admin agent. */
  adminAgent: `Lets ${LEAD_AGENT_NAME} manage your other agents’ permissions. Only an Owner turns it on or off.`,
  settings: 'Settings has the rest of this agent’s settings, under Workspaces / Agents.',
} as const

/** Make an agent (`tour_make_agent`). The tour ends when the sheet opens. */
export const TOUR_MAKE_AGENT_COPY = {
  homeAdd: 'Add to Home puts agents you already have into your groups; it doesn’t make new ones.',
  toServer: TOUR_WORKSPACE_COPY.toServer,
  toAgents: TOUR_APP_COPY.agents,
  add: 'Add makes a new agent, or turns a folder you already have into one. Click Add to go on.',
  create: 'Pick a kind, name it and choose its tool; it gets a folder of its own. Click Create an agent to start.',
} as const
