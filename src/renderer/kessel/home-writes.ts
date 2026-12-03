// What a Home view may write on another server (prd-home-cross-server-
// projects-tickets-v1 D4).
//
// Home's Tickets and Projects show your tickets and projects from every
// server you're connected to. Each row's requests go to ITS server with your
// sign-in there (`scopeForHost`), never to the window's server. On top of
// that, the Home view runs on a twin of that server's scope
// (`homeTicketScope` / `homeProjectScope` in `server-scope.ts`), and the
// request layer (`assertScopeMayWrite`) sends a write ONLY when its route is
// on the matching list below. Anything else (project settings, icons,
// colours, dashboards, deletes, users, mail, sessions) is refused before any
// request leaves: that's server management, done on the server itself
// ("Manage on <server>" switches the window there).
//
// Reads (GET) are not limited here: each server's own role checks decide
// what your login there may read.
//
// Adding a route: say why a Home view needs it on another server, and make
// sure the code that sends it uses the row's scope, never `primaryScope()`.

/** route → why Home Tickets sends it to a ticket's own server. */
export const HOME_TICKET_WRITES: Readonly<Record<string, string>> = Object.freeze({
  'feedback/comment': 'a reply or an option pick on the ticket (the server stores the author from your sign-in there and wakes its agent)',
  'feedback/answer': 'the older answer route, for a server that still takes it',
  'feedback/resolve': 'a status change: resolved, dismissed, reopened, planned, needs discussion, answered',
  'feedback/assign': 'reassign the ticket to people on its own server',
  'fs/upload-binary': 'a file attached to a reply is uploaded to the ticket’s server first',
  'fs/upload-chunk': 'a large file attached to a reply, in chunks',
  'fs/resolve-links': 'which paths in a message are files in the ticket’s workspace (a read sent as POST)',
})

/** route → why Home Projects sends it to an added project's own server. */
export const HOME_PROJECT_WRITES: Readonly<Record<string, string>> = Object.freeze({
  'project-group/msg': 'post in the project’s chat (the server stores the author from your sign-in there and wakes its point of contact)',
  'project-group/read': 'mark the project’s chat read for you on its server',
  'thread/read': 'mark the project chat’s Thread conversation read for you on its server',
  'fs/resolve-links': 'which paths in a chat message are files in a member’s workspace (a read sent as POST)',
})

export const HOME_TICKET_WRITE_ROUTES: ReadonlySet<string> = new Set(Object.keys(HOME_TICKET_WRITES))
export const HOME_PROJECT_WRITE_ROUTES: ReadonlySet<string> = new Set(Object.keys(HOME_PROJECT_WRITES))
