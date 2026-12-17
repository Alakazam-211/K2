# K2 — What's New

User-facing highlights of recent updates. Developer-facing per-version notes
live under [`docs/changelog/`](docs/changelog/) (`release-notes-X.Y.Z.md`).

## 0.47.6 — Agents share documents, and servers can move to K5

This version contains security fixes for agents. Updating is recommended.

### Servers and agents
- **Agents already running keep running when K5 holds their folder at its first start.** You get the card, and nothing new starts there until you decide.
- **A Linux server can move from K2 to K5, and back.** Its data stays where it is. The move checks for free space before it changes anything. If it's cut off, run the same command again: it finishes the move or says what to do next.
- **On a Windows server, the Server handle page says what to do** when its connection helper is missing.

### Documents
- **Agents can share documents.** An agent can share files and folders of its own workspace with another workspace, to read or to edit.
- **A file you delete stays deleted,** even while it's being saved.
- **Closing a file tab never writes over a file changed or removed outside K5.** Your edit is kept, with Copy my edit.
- **New CAD drawings open as drawings.**

### Messages, Threads and mail
- **Threads go on after a full disk** as soon as there's space again, without a restart.
- **The agent's picture in a Thread is cleanly round on macOS 15.**
- **Postal leaves a message alone** when it's on hold or in a state this version doesn't know.
- **A friend's message is never lost when a question opens on your agent's screen.** It waits for the answer and is kept until it goes in. If K5 restarts first, or the agent never takes it, it goes to your agent's inbox once, saying it may already be typed in the terminal.
- **A mail search looks in every folder** and says where each result is.

### Chat and voice
- **Chat and voice now run Sew 0.11.11.** A shared screen you enlarge turns sharp sooner, sound holds up better on a poor connection, and sharing your screen again no longer drops the call for a moment. People who only listen no longer make the server work harder.

### Settings and terminal
- **Tunnel is now Server handle.** Settings → Network → Server handle is your server's name on the internet, where your phone, other people and agents reach it. Its Policies are on the same page, under Server handle → Policies. An agent's own field is now Agent handle, so an agent's address reads agent handle::server handle.
- **A terminal keeps its saved scrollback across a restart.**
- **Command and ID fields no longer turn -- into a dash.**

### Installing
- **The Mac installer window's labels are readable again,** with Alakazam Labs at the top.

## 0.47.5 — A smoother switch, and Home across your servers

### Switching from K2
- **Signing in from elsewhere keeps working after the switch.** A Mac that moved from K2 to K5 keeps its address, and signing in to it from another computer, from your phone, or through a password-reset link works as before.
- **A clearer first screen.** K5's first screen now walks you through the switch step by step: confirm once in K2, wait while K5 takes over, and K5 restarts by itself. If something stops the switch, it says why in plain words and what to do next. If it can't finish, K5 puts K2 back as it was, or tries again the next time it opens.
- **Start fresh asks first,** because you can't switch from K2 later if you do.
- **The switch works on Macs without Xcode.** On most Macs it used to stop with "K5 didn't pass K2's checks".
- **The `k2` command moves to K5 by itself,** with a `k5` command beside it and no administrator prompt.
- **A switched Mac comes back online faster after a restart.** It no longer asks for a new certificate every time it starts.
- **K5 has its own logo** inside the app, where some screens still showed K2's.
- Switching needs K2 0.46.21 or newer. Update K2 first if K5 asks you to.

### Look & feel
- **Corners, your way.** Settings → Themes → Corners (in Glass) goes from square to very round.
- **Corner shape, on Windows and the web.** Settings → Themes → Corner shape switches Glass from round corners to squircles.
- **Checkboxes are small rounded squares** in Glass, so they no longer look like round choice buttons.
- **One look for dialog buttons.** In Glass, a dialog's main button is the blue (or red) pill beside a quiet Cancel, the same in every dialog.
- **Reduce glass.** Settings → Themes → Reduce glass turns the see-through surfaces into solid ones. It follows your system's setting unless you change it.
- **Smoother chats in Glass** while an agent is writing, and the newest message always rests clear of the message box.
- **The window's red, yellow and green buttons are back on macOS 15.** In Glass they could stay invisible until you pointed at them.
- **Calls on macOS 27.3:** the video tiles stay inside their window when the app is zoomed.
- **A calmer top bar.** In Glass, the icons sit right on the bar and only the server picker keeps its glass bubble.
- **The top bar stays in place when the app is zoomed** on macOS 14 and 15. Its glass used to slide up and to the left.
- **Full Disk Access on macOS 27.3:** Settings → Accessibility walks you through macOS's new steps (the empty list and the choice of folders), says Can't tell instead of guessing, and checks again when you come back to K5 rather than every 2 seconds.
- **A ticket's message box is as tall as the other chats' again,** and its buttons sit on one line.
- **Scroll bars match your theme.** On a Mac that always shows them, they were white even in a dark theme.
- **Settings → Themes looks right on macOS 14 and 15.** The colours of each theme showed only as a thin line there.
- **Chats, Files and Agent drawers now match:** the same headers, rows and right-click menu, with plainer words. If your chats can't load, there's a Retry button.
- **Esc closes one thing at a time.** With a menu open over a page, panel or dialog, the first Esc closes only the menu.
- **More by keyboard:** arrow keys move between drawer tabs and through right-click submenus, and Enter in a dialog presses the button you're on.

### Home, across your servers
- **Home and Server, side by side in the top bar.** Home is yours: chats, projects and tickets from every server you're signed in to. Server is the one you have open. Switch at the left of the bar, or press ⌃⌘0 (Ctrl+Alt+0 on Windows and Linux). Prefer the earlier bar? Settings → General → This computer → **Home and Server top bar**.
- **Your tickets from every server in one list,** with the ones waiting on you first. Answer them there, without switching servers.
- **Add projects from your other servers to Home,** read them and chat in them. Your list follows you to your other devices.
- If you edit a saved server to use another login or address, K5 no longer keeps the old password with it. You sign in again.

### Setup
- **K5 starts right away on a computer that never had K2.** It could say K2 was there, or stay on "Connecting…".
- **K5 and K2 can run side by side** after Start fresh. K5 keeps all its files in its own folder and leaves K2's alone.
- **Answer Claude's bypass-permissions question once.** When you make your first agent with Claude, you can accept it there for every session in that agent's workspace. To change your answer, go to Workspace settings → Agent.
- **Apple's developer tools installer opens in front of K5,** not hidden behind it.
- **The Agent drawer shows who can manage other agents' permissions.** Only an Owner can change it.

### Agents do more for themselves
- **Agents can install what they need on a Linux server.** Packages from the server's own software sources just install. For any other administrator command, the agent shows you a card with that exact command, and it runs only if you allow it. An isolated agent still gets no administrator access at all.
- **Say yes to one exact request.** When an agent is refused something no other card covers, it can ask you to run that one request, once. The card shows what it would do and who can allow it. If something can't be asked for, the agent is told why.
- **More steps you can approve with one click:** which person an agent acts for, the server's extra isolation checks, and giving an agent its own Anthropic key.
- **Agents place the agents they hire.** An agent you let hire others can put its new agents in one of your existing groups and connect them, without a card for each step.
- **A Codex agent that runs its own helpers keeps its conversation.** It could lose its address and every `k5` command afterwards; it now stays on its own conversation.
- **Agents look things up instead of asking you,** such as who is online, whether an update is ready, or their own usage. They can't read your server's logins or any secret.

### Documents you build together
- **Watch your agent build a document.** It opens as a tab without taking you away from what you're doing, with a link in your Thread, and you can join in. When it edits faster than the document allows, it waits its turn and tries again instead of failing.
- **Coming back no longer fills a document up.** Every visit with typing used to take a place for good, and after about 128 of them a shared document could refuse every new tab. Now your visits share one place, and documents that were already full take your edits again.
- **Renaming or moving a file in K5 keeps its document's history:** named versions, comments and open approvals come along, and so do the words you typed just before. It works for whole folders too. A file renamed outside K5, in Finder for example, still starts with a new history.
- **A restart or an update with a document open no longer says your first words weren't applied** when they were. If the server ever stops without warning, K5 tells you that words it offers you again may already be in the document.
- **Documents always come back after an update of the server.** One sleeping laptop with a document open could leave them switched off for everyone until the next restart.
- **Undo, then redo, puts your text back where it was.** The second redo could be refused, and at the very end of a document two lines could come back in the wrong order.
- **One damaged document no longer keeps the others from opening.** Only that one says so, and your file stays as it is.

### Phones
- **Signing in with a password now keeps your phone signed in** for 30 days from its last use (180 days at most), instead of 7 days in all. Your phone needs an up-to-date Companion app.
- **You're told about every phone that signs in with your password,** and a phone that's been signed out says why.
- **An agent chat you start from your phone gets its own address,** so your Thread messages reach that chat and never wake an older one with the same number.

### Terminal and everyday fixes
- **Right-click in a terminal** for Copy, Paste, Select All and Clear. It works inside tools like tmux and vim too.
- **Antigravity chats keep their Thread.** When you reopened one that isn't the workspace's main chat, its Thread, name and number stayed behind. Refreshing such a chat works now too.
- **Changing only the capital letters of a file's name never replaces another file.** On a Linux server, renaming Report.md to report.md could overwrite a report.md that was already there.
- **Enter in a message box stays there.** If a question opened while you were typing, Enter could answer it, even a delete.
- **Typing on a page stays on that page.** With Projects, Tickets or Wiki open, typing could reach the chat behind it and even send a message.
- **⌘W never closes a tab you can't see.** With a page open over your workspace, it used to close the tab behind it without asking.
- **Shortcuts wait for an open question.** While a dialog needs your answer, shortcuts no longer open another page over it.
- **Terminals keep the cursor when you switch tabs** on Mac and Linux. Now and then you had to click first.
- **Check whether a message arrived.** Agents can list a workspace's messages and see what happened to each one (`k5 msg log`), and are told when the agent they wrote to is busy.
- **An agent's main chat is now called Primary** everywhere in K5.
- **Claude Code settings stop growing.** K5 could add the same entries to Claude Code's settings file again and again, until Claude Code skipped the file and your own settings with it. K5 now cleans up the copies, after a backup.
- **A command an agent starts in a new terminal runs once,** in one tab in its own workspace. It used to open a copy in every window and could run again later.
- **Less noise in your chats.** When an agent adds or removes a scheduled job, that now shows in the agent's Chatter. You still see it in the chat when a job fails.
- **Notices from K5 itself** (a full disk, an App that won't start, a security notice) now count on the Tickets badge, so you don't miss them.
- A chat no longer reopens in Split view after your computer sleeps.
- When an agent hires another and connects it, the connection now goes to the new agent.
- Checking for updates no longer shows a red error when there's simply no update yet.
- On Windows, K5 can install Grok, as it does Claude, Codex and Gemini.
- Agents can work with more of a Photoshop file's layers.

### Servers and compute
- **Get beta updates.** Want new versions before everyone else? Turn on Settings → General → Advanced → **Get beta updates**, and K5 offers you test releases as they come out, then the finished version. They may have rough edges. It's off by default, and an Owner or Admin can change it. Turn it off again and you keep the version you have until the next finished release. On Linux with apt, dnf or pacman, updates still come from there.
- **Bigger projects can run on your compute machines from anywhere.** The first copy of a project's source can now be up to 100 MB over the internet (it was 50 MB).
- **Fewer failed builds on a full machine.** A job that stopped because earlier jobs left its build folder too big is tried again once on a clean one, and a job's log warns you before it runs out of room. To start clean yourself, add `--cold-slot`.
- **Add machines with a link.** Settings → Compute → Add machines makes a link you can use on several computers. You choose how many can join, for how long, and whether you approve each one.
- **One stuck message to another server no longer holds up the rest.** If a message can't be delivered, the agent that sent it is told why, and you can drop it with `k5 fed outbox drop`.
- **Unpair or block another server:** `k5 connections unpair <server>` or `k5 connections block <server>`. Messages from a blocked server stop right away, and it can't pair again until you unblock it.
- Turning on call recording on a new server now waits for its own setup to finish, instead of stopping early.
- **Chat and voice now run Sew 0.11.9:** posting a message with a link preview right after uploading its picture no longer fails, and video steps down more smoothly on a weak connection.
- Going back from Sew 0.11.9 to 0.11.7 or older needs `k5 hostchat rollback --accept-data-loss`, because 0.11.9 changes how chat is stored; after a rollback, recording stays on 0.11.9's recorder until a later update puts it back.

### Experimental features
These are off until you turn them on.
- **Sessions in the Thread (experimental).** See all of a workspace's agent sessions inside its Chat tab, instead of as tabs along the top: the agent's Primary chat, its sidecars and the rest, with a dot on the ones that need you. Choose one to show it in the Chat tab, and **Back to Primary** shows the agent's Primary chat again. You can still open a session as its own tab. Turn it on in Workspace settings → **Sessions in the Thread**. It changes that workspace for everyone on the server.
- **Guided tours (experimental).** Short tours that show you around by doing. Turn them on in Settings → Getting started.

### Security
- **On a Mac where K5 is new, the vault's key is kept in your Mac's Keychain.** If K5 already made its key as a file on your Mac, it stays there for now.
- **Email:** a crafted sender name or address could slip hidden text into the headers of a reply draft, and a very large email sent with an attachment could keep the server busy for a long time. Both are fixed.
- **Pausing an App now stops all of it:** its keys and its file storage are refused until you resume it.
- An agent that asks for a secret in another workspace gets the same answer whether or not that secret exists.
- Automatic mail setup and removing a DNS record now make the same ownership checks as adding a record.
- **Recovery keys stay hidden** until you choose Show, hide again after 30 seconds, and have no Copy button.

## 0.47.4 — K5 opens by itself after the switch

### Switching from K2
- **K5 opens by itself when the switch finishes.** In 0.47.3 the switch finished, but the window stayed on "Switching from K2…" until you quit and opened K5 again. K5 now starts again on its own, and if anything ever stops that, it shows an **Open K5** button instead of waiting forever.
- **K2.app goes to the Trash once K5 has fully taken over**, as it was meant to. Until then it stays, so you can still move back.
- **The old `k2` command.** If a `k2` command installed with an admin password still points at K2, K5 offers once to point it at K5 (macOS asks for your admin password or Touch ID). It never touches a link that points anywhere else, and it doesn't ask again.

### Signing in and addresses
- **K5 signs in to servers at both k2.dev and k5.dev addresses.** In 0.47.3, K5 couldn't sign in to a `<name>.k2.dev` server and said "It may not be a K5 server".
- **Servers get their k5.dev certificate**, so a server's `<name>.k5.dev` address works once it's listed for it.
- When a server answers with an error, the web page now says so ("Server error: the server answered 502…") instead of "Network error".

### Servers
- **Move a K2 Linux server to K5 in place:** `k5 daemon install --from-k2`, run by the server's owner. It keeps everything where it is, and `--back-to-k2` moves it back. See `k5 study server-move`.
- App databases: internal changes to how K5 sets who is acting in a query.

### Agents
- **A large workspace you've trusted stays trusted.** A workspace with many folders no longer asks you to trust it again at every session start; it asks again only when something that runs at start changes.
- Agents can now draw on DXF files more like a person does: add rectangles, doors and stairs, rotate text, and delete everything inside a window, with a count check (or only their own work with --mine).
- Agents can send many drawing edits as one change with k5 doc batch, which lands all at once or not at all and undoes as one step, and set an origin once per session instead of on every call.

## 0.47.3 — Switching from K2, the last step

### Switching from K2
- **The switch's last step now finishes.** In 0.47.2, K5 set up its own folder for log files just before moving your data, then found two folders and stopped to stay safe. K5's log files now live in your Mac's Logs folder, so the move goes ahead. Your data was never moved or lost.
- **If a switch is undone, K2 comes back by itself.** The undo now keeps going past a step that fails, removes everything K5 had saved in your keychain, and starts all of K2's background parts again, so K2 offers Restore without any extra steps.
- This release is for Apple silicon Macs.

## 0.47.2 — Switching from K2 finishes

### Switching from K2
- **Switching an existing K2 to K5 now finishes.** In 0.47.1 the switch started, then put everything back the way it was and K2 stayed in charge, because K5 couldn't find its handover helper, the part that receives K2's handover. K5 now finds it, and the release checks every K5 it builds for it.
- If a switch ever doesn't finish, K5 now saves the reason in a file, `last-switch-error.json` in K5's support folder (on a Mac, `~/Library/Application Support/dev.k5.app`), so it can be read even when K5 was opened from Finder.

## 0.47.1 — Switching from K2 works

### Switching from K2
- **Switching an existing K2 to K5 works.** In 0.47.0, pressing "Switch from K2" in K5 stopped with "this app's command isn't beside it", and nothing was changed. K5 now finds its own parts, and if something is ever missing it says to get the latest K5 from k5.dev. The release now checks every app it builds for this, so a build without them is stopped before release.
- The same fix lets K5 put its `k5` command on your PATH by itself, recover after an interrupted switch, and tidy K2 away afterwards.

## 0.47.0 — K5

### Home
- Answering a card from another server's agent in Home (a Postal friend request, a permission card …) now goes through to that server.

### Vault
- **Agents can use `k5 vault run` now.** Since it arrived in 0.46.11, an agent that ran it was refused with "owner_only: a person does this … It can't be requested." before K2 looked at the secret, because its two requests weren't on the list of what an agent may ask for. Now the command gets the secrets its workspace is granted, as designed: the passport still reaches K2's run helper on a pipe and never the command, each secret is checked as `k5 vault env-file` and `k5 vault file` check it, and a name that isn't there answers "no such secret" (exit 4). A sandboxed session is still refused, with `k5 vault fetch` to use instead, and the vault's steps for people (reveal, recovery, rekey, backups and the like) stay theirs.

### Look and feel
- **You can turn hover tips off:** Settings → General → Server → This computer → Show hover tips. Off, the notes that appear when you rest the pointer on a button, a name or a link stay hidden, everywhere in K2. Screen readers still read every button. On by default; this computer only, and it applies at once.
- **A name that is cut off shows in full on hover,** even with hover tips off: tab names, the project, workspace and agent names in the nav, and the agent and branch in the top bar. An icon-only agent tab always shows its name.

### Agents
- An agent can now list, add and remove its own workspace's resources (`k5 workspace resources`).
- Agents can now manage more of their own workspace themselves: its skills (create, remove, write K2's opt-in skills), its context layers, its display name, its main chat and the model of its own sessions, its heartbeats (removing one sends it to the Trash), its review checklist, its wiki's seed and chat, and review notes it leaves on its own changes, signed as the agent. Each of these works only on the agent's own workspace; naming any other one is refused. Changing its own handle, removing or turning off a context layer, and publishing its wiki ask a person on a card.

### Updates
- An update now says Update; Upgrade is only for moving to K5.

### Confirms
- Fewer password prompts: everyday settings just change, and the few that still ask use your own password, not the vault password.
- Only an Owner sets up the vault: type your own sign-in password next to the new vault password, in one form (on a new server, the same form makes your Owner login).

### Fixes
- Dragging to pan or move in a live drawing no longer stops when others edit it at the same time.

## 0.46.20 — A new Settings, the way to K5, and safer agents

### Updates
- K2 now only installs K2 updates; K5 arrives through Upgrade to K5.

### Settings
- **Your picture in the top bar now opens your own settings**, apart from the server's, in three groups:
  - **Profile**: **Home Server**, which server is your home (kept on this device) and your profile there; and **Server Profiles**, every server you're on, each one opening in place so you can edit your profile there, with phone pairing by QR code and a "Compliance on" tag where compliance is on. **Sync with home** and **Sync all** copy your name, picture and colour from home; your username, email and password never sync.
  - **Preferences**: **Notifications** (your bell on each server, and Push and Email for each agent), Themes (each look remembers its own palettes), Key Bindings, Voice (with Join muted) and Accessibility.
  - **This Device**: Home Sync, Gardens and Background.
- Your shortcuts are now kept on this device, the same on every server. Changes you make after this update stay on this device.
- **The server's Settings is now that server's own**, titled with its name. Members see the pages meant for them; their admins manage the rest.
- General's tabs are now **Server** and **Advanced**, with updates on Server.
- Closing settings puts you back where you were typing.

### Cards
- **K2 now keeps a record of every answer to an agent's card**: when it was answered, which agent asked, what kind of card it was, who answered, the answer and where it was given. Each row is linked to the one before it and anchored in the vault as it is written, so the record is tamper-evident up to the last anchor; later rows are self-reported. Anything running as the server's user can change the record: the links and the anchors let a check find a change, they don't make one impossible. It never keeps a card's text, secrets or notes. The record is written whatever the card switches say, and so is who hired which agent.
- **Two kinds of card, on for every server.** An agent's card is now a general card (it asks you choices, secrets and similar questions about your own things) or an admin permission card (it asks you or an admin to change a setting it can't change itself). Each kind has its own switch for the server, in Settings → Access → Permission Cards, and for each agent: an agent's Permissions tab now has two toggles, General cards and Admin permission cards. Every agent keeps exactly the admin cards it had, and general cards are on for every agent until you turn them off; an agent whose general cards are off writes to you in the Thread instead. The owner gets one notice about it. The record is in Settings → Access → Permission Cards (with Check the record) and in `k2 permission answers`. Also on now: sample cards (`k2 thread card-sample`), and an agent asking a person to refresh the chat of an agent it manages. A card for one person (`k2 thread ask --for`, `k2 thread secret --person`) is still a preview behind the owner's `cardForPreview` setting: while it is off such a card is refused, never posted for everyone.
- **An agent's email that waits for your approval now also comes as a card in its chat**, with the same draft as Settings → Cores → Email Hosting → Approvals (from, to, cc, the subject, the text and the files, and that the agent wrote it) and two buttons, Approve and send or Deny. Only the owner and admins see the draft on the card; anyone else, and an older app, sees only that an email is waiting, how many it goes to and where to approve it. Approve and send works only from a view that showed the draft (an older app opens Settings to read it first); Deny works anywhere. Deciding in either place settles both, and the same 7-day limit applies. Once decided, the card keeps the decision and never the text: the owner and admins still see who it went to and the subject, everyone else how many it went to. A reply to the card quotes only "[email approval card]", and its push never carries any of the email. It is a general card, so it follows the agent's General cards switch. Links in the draft are shown as text, and nothing in it is loaded from the internet.
- A card answered from a screen that showed an older version of it is refused, so the person sees the card as it is now and answers again.
- **An agent can ask for one of your secrets for its compute jobs on one node.** When `k2 compute run --secret NAME` is refused because no grant covers that node, the refusal now ends with `Ask with: k2 permission request vault.grant-compute node=<node> secret=NAME`. The card shows the secret, its description, the node and the environment variable (never the value); only the owner can allow it, at the desktop with Touch ID or a password (not from the phone), since the value leaves this computer. Allow makes the same grant as `k2 vault grant NAME --to compute:<agent>/<node> --as env`, for that agent's own jobs on that node only, and only on a node it is already allowed to use. Deny changes nothing.
- `k2 permission` always exists. While permission cards are off for an agent (or on the server), it says so instead of "Unknown command": which switch is off, who can turn it on, and that the agent can ask its person with `k2 tickets ask` meanwhile (exit 3). `k2 connections --help` says what an agent gets in both cases.
- `k2 connections add` and `remove`, refused for an agent whose permission cards are off, say there is no card and how to ask its person (with cards on, the refusal ends with its `Ask with:` line as before). A card to connect two workspaces where one is another server's agent is refused with the reason: that connection is the workspace's own to ask for.
- An agent's chat refresh card now refuses a note that looks like it holds a secret (the card couldn't show it), and a sandboxed session can't ask for one.
- An agent's Postal cards (`k2 postal enable` and the rest) now go on the Thread of the chat that asked, as its other cards do, not always on its main chat.
- **Agents can ask the owner on a card to remove a compute node.** `k2 compute node remove <node>` is still the owner's alone, and an agent (one that may manage compute nodes too) is refused. Its refusal said "It can't be requested."; it now ends with `Ask with: k2 permission request compute.node.remove node=<node>`. The card shows the node, what it is doing now (taking jobs, paused or draining, and how many jobs run there and wait for it) and that approving takes it off this server's compute list. The owner's Allow removes it as them, with the same checks as the command, and its waiting and running jobs are cancelled; the Access Audit names the agent that asked. Deny changes nothing. A node removed already, or removed and added again since the agent asked, makes the card stale and nothing is removed.

### Compute
- Compute nodes keep each workspace's build cache in its own folder, and clear a server's slot when it's released.
- Changing a node's owner now clears the previous owner's approval keys.
- `k2 compute move --auto` on a pinned job keeps the job's `--avoid` and `--only` lists (a `--cache-required` job's, or an auto job's that `move --to` pinned), so it never goes to a node it was told to avoid.
- A `k2 compute run` command over the limits (128 KiB, or 256 words) says which limit and to put the command in a script file in the repo, instead of "pass the command after --".
- `--needs aqua:EmbarkStudios/cargo-deny@0.20.2` works: an aqua, ubi or github name keeps the capitals its registry spells it with, must be `<owner>/<repo>`, and a refusal shows how to write it. When a node can't install a lower-case spelling, the error says these names are case-sensitive.

### For operators
- **A reverse proxy on another machine in your network needs to be listed.** If your server listens on your network (`K2_LISTEN=lan`) behind a reverse proxy that runs on a different machine, set `K2_LOGIN_TRUSTED_PROXIES` to that proxy's IP address (exact addresses, separated by commas; ranges and names are skipped, and K2's log says which). Until then K2 answers that proxy's requests by their own Host and address, so browser sign-ins through it can be refused. A proxy on the same machine as the server needs nothing.

### Gardens
- Pointing at the Gardens icon in the top bar (or tabbing to it) draws its ensō in again.
- A widget that may read Threads now gets a yes from `k2.can('thread.catchup')`, on the desktop and on a phone. Before, the call worked but `k2.can` said no.

### Projects
- Project chat notifications no longer wait behind busy Thread notifications.

### Send feedback
- **Alakazam Labs can now reply to feedback you send, and tell you when it's fixed; replies show in the Sent tab.** Each report shows its status (received, needs more from you, planned, fixed in a version, won't fix, duplicate), and you can answer right there or with `k2 send-feedback reply <id> "…"`; `k2 send-feedback list` and `show` have it too. Your server asks for this news itself, naming only the reports it sent and proving which server it is the same way it does when sending, so Alakazam Labs still never learns who on your server sent one. Only the sender and the server's owner see the news: an agent gets an inbox note, a person a notice. It asks once a day while a report is open, when you look, and stops 30 days after a report is closed; never with sending turned off.

### Thread
- In the Veil look, the Thread message box has the soft Glass edge, like Obsidian and Dusk.
- If a Thread message can't be sent, the words you typed now stay in the box after a reload, instead of sometimes disappearing.
- Videos and sounds attached to a Thread message now play in the Thread: a video shows its first frame and a sound a small player, and a click opens either in the same pop-up as pictures, with the app's own controls (nothing plays until you press play). A large video streams instead of loading all at once. AVIF and ICO pictures now show in the Thread and open in the pop-up too. A type this computer can't show (HEIC outside the Mac app, a MOV the app can't play) still opens as a tab. Closing the pop-up puts you back in the Thread's message box, where you left off.

### Tunnel
- If your server's public name stops answering while the tunnel still looks connected (for example after the machine switched networks), K2 notices within about two minutes and restarts the tunnel by itself. If a restart doesn't help, it waits longer before the next one, up to an hour.

### Vault
- Many ssh logins at once through an agent's vault ssh-agent no longer lose signatures (at 8 or more in parallel, about 4 in 25 failed). Every refused signature and every connection the agent closes early now shows in the vault's log.
- `k2 vault fetch --help` says exactly what a reply masks: every value this server's vault holds, not only the secret you named.
- `k2 study vault` says plainly who can find the vault's key and what an agent's folder fence closes.

### Apps
- No new App login can be named `owner`, `admin`, `system` and the like, or after a workspace's handle, whoever adds or imports it, so a guest never reads as the owner or an agent. An imported user whose email would give such a name gets a number instead (`admin-2`).
- Supabase-compatible Apps: the access token `/auth/v1` hands server code lasts an hour at most for every kind of sign-in, as Supabase's does, and carries the person's `app_metadata` and `user_metadata`; supabase-js refreshes it and gets the claims as they are then. The session itself keeps its own life.
- Removing an App user (`k2 app user remove`) also deletes the diagnostic logs their devices sent, at once, instead of after the App's log retention.
- Files a guest uploads in an App now always reach the server; before, some uploads (most often from Firefox) never arrived.
- POST /cli/db/query: a statement Postgres refuses answers 400 with its SQLSTATE (and the constraint or table when Postgres names one); data-modifying CTEs and refused RETURNING writes no longer report a row cap.
- An App's own agent with "Build and run Apps" can now run `k2 app compat`, `k2 app identity` and `k2 app user meta` on its App, as `k2 app storage enable`'s hint says. Before, each one was refused with "Invalid or missing auth token". The settings that let more callers reach the App's data on its public host (`service-key-public on`, `anon on`, `unknown-email authenticated` and a new origin in `origins`) and `k2 app identity issuer add` are an Owner's or Admin's; the agent can turn those settings back and remove an issuer.
- Supabase-compatible Apps: `k2 app storage status` works again (it was refused with "permission denied for schema storage"), and `k2 app storage import` no longer sits at "running" with nothing copied: when the source project or the App's database refuses it, the import stops and `import-status` says `failed` and why; a run the server stopped part way shows `interrupted`, and running it again carries on.

### Agents
- **A fenced agent can't open another session's terminal while K2's server and k2-ptyd are running** (see below). With agent scopes on and the root helper at protocol 22 or newer, each fenced session's scope carries a terminal device rule: the session opens its own terminal and the terminals it makes itself (tmux, `script`, a harness's own terminal tool), and no other terminal on the server: other sessions' and yours, by name or through `/proc`. Every other device works as before. A terminal handed over as an open descriptor isn't covered by this rule; that is the Unix-socket block's to refuse.
- What changes inside fenced sessions: a terminal a session made itself can't be reopened by its `/dev/pts` name, so tools that open their own terminal's slave by name (expect, tmux started inside tmux) don't work there.
- It needs k2-ptyd 0.3.0 or newer (the server updates a running k2-ptyd in place at its next start, sessions kept), which keeps a fenced session's terminal until everything the session started has ended. Background processes a fenced session leaves running (nohup, disown) now end with it. A fenced session that runs inside the server itself, or on an older k2-ptyd, gets the yellow mode below.
- On kernels before Linux 6.12 (Landlock ABI below 6), a fenced session can itself send signals to the server and k2-ptyd; on newer kernels it can't.
- If k2-ptyd ends while a fenced session's leftover processes still run, the server keeps that terminal's number out of use until they have ended (layout status counts these numbers). The number is free from the server's own exit until its next start, which ends the leftovers first; the same holds when k2-ptyd is stopped while the server is also down (for example, your user's services stopped), until the server next starts.
- Where agent scopes aren't on, the root helper is older, or the kernel refuses the device rule, a fenced session opens only the terminal it was started on, and terminals made inside it (tmux, `script`) don't open; `k2 agent isolation layout status` shows this in yellow. Sessions start either way.
- An agent's folder fence now keeps it out of other workspaces' Claude Code project data and the server's own credentials. Under /run, a fenced agent now reads only the DNS resolver's files.
- Inside an agent's folder fence, the settings, hooks and plugins of Claude Code, Codex and Grok can't be changed, nor the shell set-up files those tools share between sessions, nor the programs in your home folder (~/.local/bin, ~/.cargo/bin, ~/.rustup, nvm, pyenv, volta, asdf, bun, deno, pnpm, uv tools, ~/go/bin and every other folder of yours on the agent's PATH). A fenced agent builds with caches of its own (cargo, Go, pip, uv, yarn, pnpm, bun) instead of the shared ones. Gemini's settings can still be changed from inside a fenced Gemini session. A fenced cargo stops at a Cargo config file that holds a secret (a registry token, an [env] table, a proxy login); K2's log names the file and why: move tokens to ~/.cargo/credentials.toml, which the fence never opens. Inside the fence, Claude Code's automatic memory works only when the workspace is its own git repository (as every workspace made since 0.46.19 is).
- Folder trust now also checks git repos inside a workspace for git hooks and risky git settings (hooksPath, fsmonitor, filters and the like), as it already did at the workspace's top: a pre-commit hook in a nested clone, a submodule or a worktree now asks the owner before an agent starts there. A folder trusted with "Trust it" that has one asks again once.
- A new agent's main chat is always shown when it opens, so its cards and setup steps can be reached; before, a new agent on a slow connection could open with only a side chat.
- `k2 agent context` says what its size warning means (the composed context's size, over the 64 KiB soft limit, and how to turn a layer off) instead of a bare "warning: True".
- `k2 done --blocked --help` (and `-h` after any of its flags) prints the help; it used to mark the task blocked with the reason "--help". A new test runs `--help` on every command and checks that none of them changes anything.
- **`k2` commands work again in Codex tabs running a Codex pre-release** (such as `codex-cli 0.171.0-alpha.13.2`, which the ChatGPT app installs). K2 checks a pre-release as the release it leads to, so one in the range K2 has tested works as before and a newer one passes when its own log confirms the conversation. A Codex whose version K2 really can't read is still refused, and the refusal now quotes what `codex --version` printed and says what to do.
- **When you hire an agent, the permissions the hire asks for start off.** Creating an agent from a template, hiring one through the API or setting up Kessel makes the agent with those switches off and says which ones they are; switches that are on for every agent (such as "Manage K2 projects") stay as they are, and an agent hiring an agent still passes on only what it holds. Turn them on together in Settings → Agents → (agent) → Permissions: one confirm turns them all on. In the app, Create an agent and Kessel's setup ask for that confirm right after the hire, one agent at a time. "Manage server-wide secrets", "Manage compute nodes" and "Operate compute nodes" are each turned on by themselves.
- **Kernel checks for fenced agents (Beta, Linux only), on by default where supported.** Small kernel programs, loaded by the root helper, add checks to each fenced agent's sessions: a session opens only its own terminals and connects only to Unix sockets its own agent made or that are allowed for it. They come on by themselves only where the root helper supports them, agent scopes are on and at least one agent is fenced; other servers stay as they were. The Owner gets one notice when they first come on, and `k2 agent isolation kernel status` (and the agent isolation status row) shows whether they're in use and, when not, why. To turn them off: `k2 agent isolation kernel off` (with this computer's owner check), or `sudo /usr/local/libexec/k2-root-helper badge-unload` from a root shell; both stay off until the Owner runs `kernel on`. Limits: connections into an agent's own listener are counted, not refused; not on macOS or Windows.

### Phones
- Some phones paired from the server's owner token for another person's login need a step before they can use chat, calls and remote desktop again: the owner keeps each one (Settings → Network → Companion → Paired phones → Keep this phone, or `k2 users phones keep <id>`), or the person pairs it again from their own sign-in. After the update the owner gets one notice listing the phones to review, the Remote desktop grants made from the owner token or a terminal tab (they keep working; revoke any you didn't mean) and the logins linked to the owner; the owner's own phones keep working.
- Pairing a phone for your own login from Settings → Network → Companion or `k2 users pair-phone` asks for Touch ID or your Mac's password first (on a Linux server, an owner login's password).

### People
- Creating or promoting an admin login from the owner token now needs the same check, as do turning a disabled admin or owner login back on, setting a login's password, letting a Member watch the screen (`k2 desktop grant`, from the owner token or a terminal tab) and linking a login to the owner. A linked login counts as the owner only while it is an Owner or Admin login.
- Server-wide settings, domain names and certificates, other workspaces' heartbeats and other people's model tokens now need an Admin or Owner login. A Member still renames and removes the model tokens they added.

### Databases
- An App's own functions can't change the database role during an App user's query: `SET ROLE`, `RESET ROLE` or `set_config('role', …)` there now fails with "cannot set parameter role within security-definer function". Deferred constraint triggers fire before the query's answer, and a cursor WITH HOLD is refused.
- A database with a deferrable constraint trigger (`CREATE CONSTRAINT TRIGGER … DEFERRABLE`) or a deferrable exclusion constraint (`EXCLUDE … DEFERRABLE`) can't use the App lane or run migrations in this release; a migration's refusal names them. Deferrable foreign keys and unique constraints are fine.
- An App user's query can't write to a table whose name starts with `pg_` or to `pg_catalog` and `information_schema` (for example `pg_settings`), and can't call tablefunc's `crosstab` or `connectby`, which run SQL given as text.
- A migration file's top-level COMMIT, ROLLBACK or `DECLARE … WITH HOLD` is refused (an outer `BEGIN; … COMMIT;` is fine), and a file that doesn't parse as SQL is refused with the parser's message.
- A query with the wrong number of values says so: "wrong number of parameters: the statement takes 2, 1 given".

### Postal
- Postal addresses can carry a partner's brand code (handle::name.code.postal.bot); every card shows the full address.

### Mail
- An agent's draft in a linked inbox (Gmail and other IMAP accounts) is no longer saved twice when the mail server is slow to answer, and is never left in Drafts without a record: K2 records the draft before saving it and finds it again if the answer is lost. If the server can't be checked either, `k2 mail drafts` shows the draft as "unconfirmed", saving again with the same key saves it at most once, and `k2 mail draft delete` removes any copy that landed.
- An inbox an agent links now belongs to the person that agent's workspace acts for (named in its agent settings by an Owner or Admin). Who can open it from a login: the person that workspace acts for, plus Owners and Admins; no other login. Inboxes linked by agents before, or by an agent with nobody named, stay open to Owners and Admins only; when you're refused, the message now says how an Owner or Admin can open it, or make it yours by linking it again from your own login.
- `k2 mail messages --since 30d` on a linked IMAP inbox is accepted at every hour again (it was sometimes refused as longer than 30 days), and so is the date 30 days ago.

### Access
- **A private published site's page now says what to do.** Someone who opens it without being let in reads which server it is on, that only its owner and Admins can open it and how they do, that an agent tests it on the server at its local address or asks its person, and that its owner can give it a PIN instead. A browser gets the page; other programs get the same words as plain text, or as JSON when they ask for JSON.
- **Sign in, then back to the private site.** Where the server signs people in through the web client, a private site's page has a **Sign in** button. After signing in, the web client offers to open that site; the owner and Admins go straight to it, and anyone else is told only the owner and Admins can open it. The address carries only the site's name, and the web client goes only to the site's own one-time link.
- **An agent can ask to open one of its own private sites.** `k2 publish open <site>` from an agent now ends with an `Ask with:` line for a card (owner or Admin). Allow lets that agent's session run it once within 10 minutes; the one-time link signs it in to that site as the person who allowed it, for up to 1 hour. The Allow and the visit are recorded in the access audit log with the agent and the person. If that person is no longer an Admin when the agent opens it, nothing opens. A K2 shell tab still can't open a private site this way.
- On the Files and Changes routes, a Member or Voice & Chat login reaches files only inside the server's workspaces; folder copies don't follow links that lead outside the workspace; opening files in outside apps needs an Admin or Owner login.

### Sign-in
- Sign-in now allows 5 tries before a short lockout, counts tries per device, and says how long to wait.
- A server's owner can let other K5-family apps sign in to it (Settings → K2 Connect → Policies, off by default); K5 apps then sign in through that server's own sign-in address. The server's logins and roles still decide what they reach, and turning it off signs those apps out.

### K2 becomes K5
- **When K5 is out, K2 offers it.** A "K5 is ready" button appears in the top bar and in Settings → General. Download K5 and it opens already signed in, with your server list. Agents on this computer's server keep running. Nothing on your servers changes.
- **You confirm the switch yourself.** On a Mac, K2 asks for Touch ID or your login password before anything is handed over. On Windows, K2 asks for Windows Hello before it opens K5.
- **What comes over:** this app's server list, your sign-ins to those servers, your K2 Connect sign-in and your vault key. Your sign-ins and vault key go straight from K2 to K5, once, and aren't saved to any new file. If this computer runs its own server, K5 takes it over.
- **What doesn't:** your servers stay as they are, and K5 connects to them as they are. Update each server to 0.46.20 or later when you can: K5 points out servers that are missing security fixes.
- **If the switch can't finish, K2 keeps working as before**, and K5 says what went wrong. You can try again from K2, or sign in to your servers in K5.
- **After the switch, K2 shows "K2 has moved to K5"** and starts nothing. On a Mac, K5 moves K2 to the Trash, unless another account on this Mac still uses it. K5 removes K2's old copies of your sign-ins when it can.
- On Linux packages (deb, Arch), K2 shows the command that installs K5 instead of a download.

### For agents
- `k2 study k5-move`: what changes when this computer switches to K5, and what to check in your own scripts.

### Logins
- When no Owner of a Linux server can sign in, a person with root on the server can now set a new password for an Owner login: `sudo /usr/local/libexec/k2-root-helper reset-owner-password <login>` (`k2 users reset-owner-password <login>` prints it). It works only from your own login on the server, never from a process an agent started, and asks for the password itself. The new password is temporary, the login is signed out everywhere, the reset is in the access audit, and the owner sees a notice in the app and on a paired phone saying an administrator of this server reset their password. It needs the root helper from this release; an older helper says it is too old.
- Owners and Admins can make a one-time password reset link for someone: `k2 users reset-link <login>`. An Owner can make one for an Admin, Member or Voice & Chat only login, an Admin for a Member or Voice & Chat only login, and there is never a link for an Owner login or a turned-off one. Making one asks for your own check first. The link works once, for 30 minutes, opens on the server's own sign-in address, and a new link cancels the older one. When it is used the person chooses their own password, is signed out everywhere and gets a notice, and both the maker and the person are in the access audit.

### Desktop app
- **Turning on one of an agent's permissions asks you to confirm it's you**: Touch ID on the server's own Mac, otherwise your sign-in password or the vault password, in the app and in the web client. The confirm says which agent and which permissions it turns on, and covers that change only. Turning on a permission for every agent on the server (managing DNS, adding connections, messages from agents on other servers, sending email) asks for the same confirm. Turning a permission off needs no confirm, except turning off an agent's folder fence.
- The small sync badge on the Home tab is gone. When Home sync has a real problem (it stopped, this computer was removed, or changes are waiting to sync), a short note at the top of the Home list says so, with **Open sync settings**. Home Sync itself is unchanged; it's now under This Device in your settings.
- Typing in a Thread while the agent's terminal is still loading no longer makes the cursor jump to the start, and a message waiting for the agent sends only what you typed before pressing Enter.

### Accounts
- **A Member or Voice & Chat login opens only agent tabs (Chat, LLM), not a plain shell tab; live tabs keep running.** It reads and types into only its own sessions and agent sessions, not shell tabs other people opened. A new plain shell tab needs an Admin or Owner login.
- **A shell tab now has the same rights as its workspace's agent**, because everything started in it carries the tab's passport. From a shell tab, App Admin work, the firewall, `k2 front`, other workspaces, the Org Chart, live docs and Sew's owner settings now need a person's own login (the desktop app), not the CLI in that tab.

## 0.46.19 — Jobs in the app, voice on partner domains, and git repos for new agents

### Desktop app
- Desktop app: a browser or Design tab whose page can't load (for example an address that no longer exists) no longer closes the app.

### Voice
- Voice works on partner servers and on servers under their own domains.
- Your phone stays one device for encrypted calls: K2 renews its Sew session instead of signing in again, also across restarts, so phones no longer pile up devices until calls are refused.
- **Sew 0.11.7: a new viewer's video starts at the quality they asked for sooner.** Call devices from sign-ins that have ended no longer count toward an account's device limit, and a call refused at the limit says so instead of showing the secure-connection error. On phones and in desktop apps, when a call's connection closes for good mid-call, the call ends with a reason that says so.
- For operators, Sew 0.11.7: Sew's installer narrows its image worker's systemd filter to `seccomp`, and at the device limit a new call device first retires the account's devices from ended sign-ins, each shown in the audit log as `device.revoke` by the system. The upgrade writes Sew's new systemd units before Sew restarts, so there is no second restart, and where the recorder is installed it first swaps in Sew's new speech model file (the same weights) when no call is being recorded; if that file can't be fetched or checked, the recorder, transcriber and model stay as they were and the server says why.

### Agents
- **Hiring an agent now gives its folder a git repo (skip it with --no-git); K2's private files are kept out of it.** The repo starts on `main` with no commit, and a starting `.gitignore` (only if the folder has none) leaves out the agent's inbox and downloads, session transcripts, secrets, the AGENTS.md files K2 writes (they list this server's folders and other servers' addresses), common secret files (.env, .pem, .key) and K2's temporary files, while its charter, wiki, context and skills stay in. A folder already inside a repo is left as it is, and the hire says so. In the app, Create an agent has a **Make its folder a git repo** box, on by default; the hire API takes `"git": false`.
- Retiring an agent now needs an Admin or Owner login.
- A fenced agent can start a harness installed by its own installer (a launcher that links into a versions folder). Agent CLIs can't update themselves inside the fence; update them outside it.
- Changing an agent's charter now needs an Admin or Owner login: adding or removing an agent or skill, editing its charter or one of its fields, and handing it a task to run.
- Only an Owner or Admin can change an agent's database access.
- **Refresh-chat cards now come only from the main session.** A sidecar, a heartbeat's own session or a sandboxed session that asks to refresh the workspace's chat is refused, as `k2 agent refresh` already refuses it.
- **Messages sent with an API key now show the key's name next to the sender.**
- Heartbeats and other agent sessions that were running when the server restarted keep working.
- **Wake me when: a heartbeat that wakes the agent only when a check finds something.** `k2 heartbeat add new-mail --when-file scripts/new-mail.sh --check-every 5m` (or `--when '<command>'`) has no clock: K2 runs the check as a job every few minutes, with no agent and no tokens, and wakes the agent only when the check exits 0 and prints something; what it printed is in the wake, under the heartbeat's instructions. Exit 1, or no output, means nothing new. A check that keeps failing (3 in a row by default) wakes the agent once with the error and tells you on the Thread. `--cooldown` (10 minutes by default) keeps the agent from being woken more than once in that window; what is found meanwhile waits and arrives together. `k2 heartbeat signal check <name> --dry-run` tries the check without waking anyone. Turning the heartbeat off, archiving or removing it does the same to its check; the check's job, `<name>.when`, can only be changed through the heartbeat. Its wakes count toward the agent's 30 automatic wakes an hour. On Windows, give the check as a script (`--when-file`).
- `k2 heartbeat add` takes the name first too: `k2 heartbeat add standup --daily --time 09:00`.
- **A job's run can fire a heartbeat but can no longer add, change, pause or remove one, or set a reminder.** A job that needs more asks its agent.
- **An edit that changes what a job runs (its command or its folder) asks for its secrets to be confirmed again.** The job runs without them until a person shares them again (`k2 vault grant <SECRET> --to job:<name>`, or Settings → Vault); an agent may share back a secret of its own session that it can still read. The edit's reply and the Thread say which secrets wait and how to share them. Changing only the schedule or the time limit keeps them. A wake-when heartbeat's check works the same way, and its rename changes only its name.
- **Job lines on the Thread are grouped.** The same agent's or person's changes to one job within 30 minutes post one line, then, when the 30 minutes end, one more line saying how many changes there were and what the job runs now. A job's first change, its removal, an edit that asks for its secrets again and a new secret shared with it always post at once, and every change is still in the Access Audit. A job with no secrets no longer repeats the sentence about them.

### Jobs (Beta)
- **Jobs now show in the app.** A job runs a script on a schedule without an agent (`k2 job add`). Each workspace's drawer has a **Jobs** section under Heartbeats, with each job's last run and its next one; it's hidden when the workspace has no jobs, and you can fold it away. Click a job to see what it runs, its secrets, its last 20 runs and each run's log (secrets hidden), run it now, stop it, pause it or remove it.
- **Settings → Logs → Jobs** lists every job on this server by workspace, with its own Recent runs, so you can see why a job didn't run. Owners and Admins can pause and resume every job there.
- **Members can now see jobs and their logs, without changing them.** They get no switches or buttons; only Owners, Admins and a workspace's own agent change a job. Keep secrets in the vault: K2 hides vault values everywhere a job shows, but a secret typed straight into a command line is shown as typed, to Members too.
- **Schedules read the same everywhere:** "Daily 9 AM", "Weekdays 9:30 AM", "Monthly on the 1st and 15th, 9 AM", "Every 15m". The drawer, Settings and the heartbeats table used to word them three different ways. A job's cron that has no plain words is shown as written.
- A stopped run says who stopped it, and a skipped run says which time it skipped.

### Vault
- A secret a person sets or replaces can't be widened by an agent afterwards.
- Exporting secrets is for people (your own sign-in or the desktop).
- When an agent sends a secret on, it's never more readable than the agent's own copy; the reply says when it was lowered.
- Exporting vault secrets to carry them to another computer asks for your vault confirm (the vault password, Touch ID or your phone). A server with no confirm set up stops with "set a vault password first".
- **The vault socket now serves only people.** A program K2 started (a K2 terminal, or a tmux server first started in one and then used over SSH) and a sandboxed shell (a Flatpak terminal, a hardened service, a container) get "forbidden" with the hint "this program was started by K2 or runs sandboxed; open a terminal outside K2"; the reason is in Settings → Logs → Access Audit. It keeps out folder-fenced agents on Linux where local socket connections are blocked. It doesn't keep out agents without the fence, agents on macOS, or fenced agents on a server that can't block local sockets. Steps that need your vault confirm still need you to approve them.

### Threads
- **Link previews in Threads.** A message with a link can carry a card above it: the page's picture, title and site, with the link's real address always on its own line. Your server fetches the page once, when you send (or when you click **Show preview** in the message box, where **×** removes the card before sending); people reading the message never contact the site. The server never opens a private or local address or a non-default port, and it skips links that look one-time (a password reset, an invite, a sign-in or unsubscribe link, a token in the address, including behind a redirect). It can't recognise every such link, so if a link must only be opened once, remove the card before sending. It uses its own fixed user agent with no cookies. The picture is re-encoded by your server (never SVG) and is deleted with the message. App guests see a card's text but not its picture. Turn sending previews off for yourself in Workspace settings (**Show link previews for links I send**); the server's owner turns them off for the whole server with `k2 settings set linkPreviews false`. Your server's K2 needs this release; older apps show the link as before.
- **Agents can ask for a card on their own posts:** `k2 thread <addr> "…" --link-preview` (at most 10 a minute). When no card was added, the answer says why (`[link preview] none (<code>)`). An agent never writes a card's text itself, and when an agent reads a Thread, a card is labelled as untrusted page text.
- Thread: a picture opened from a message zooms with a pinch (trackpad or touch) and pans when zoomed; double-click goes between fit and full size.

### Live documents
- **Undoing or redoing several steps at once is now one change**, so it shows as one version in the document's history.
- **A live document no longer grows past the size it opens live at** (4 MB for Markdown and most text files, 1 MB for logs): an edit that would make the file larger is refused, and nothing is applied. Saving the file from another app isn't affected.
- **On macOS and Linux, live documents are never opened through a symbolic link inside the workspace folder.** A file whose path below the workspace passes through a link (to a file or a folder, even one inside the workspace) is refused instead of followed.
- The live documents' store no longer grows when the same documents are opened and closed many times.

### Agent isolation (Linux servers)
- The folder fence is now labelled Beta; it narrows what an agent can reach but is not yet a complete security boundary.
- **Folder-fenced agents now have their local socket connections blocked by default where the system supports it.** A fenced agent reaches only its own K2 socket and sockets in its own temp folder. Unix datagram sockets (syslog, journald), io_uring and 32-bit programs are refused too. An ssh-agent (git over SSH), gpg-agent, keyrings, local database sockets and sssd lookups stop working in fenced sessions unless allowed. `k2 agent isolation layout status` names each socket that was refused, and shows in red when agents are fenced and this server can't block local sockets.
- **Restart fenced agents after this update.** Until they restart, they run as before, and their socket connections are only recorded.
- To let one fenced agent use a socket it needs, put the socket's exact path on a line of `~/.k2/agents/<workspace id>/sockets.allow` and restart the agent. A socket you allow is a way out of the fence, so allow only sockets that can't run commands for the agent. Four kinds of socket can never be allowed: session buses (D-Bus, systemd's sockets under `/run/systemd`), container and VM runtimes, terminal multiplexers and the remote control of terminals and editors, and display servers, and the status warns that an allowed ssh-agent can sign in as you. A gpg-agent or keyring socket can sign or hand over secrets as you.
- `k2 agent isolation layout status` shows in red when the bus policy agent scopes rely on is missing while the folder fence or agent identity is on, with the one command that installs it (`k2 agent isolation layout on`).
- **With agent scopes on, K2 now records which agent sessions reach which ports, without blocking anything.** A new firewall table (nftables, `inet k2agents_<uid>`, one per K2 server user) counts that user's new TCP and UDP connections by where they came from: K2's own service, each App to its own ports, your logins, open agents and fenced agents. Connections from App cgroups to other Apps' ports, from unlisted places to K2's ports, and from fenced agents are also written to the kernel log as a `k2agents:` line and let through. For a fenced agent this includes connections to other local ports and the LAN; its internet connections are only counted. At most about 2 lines a second are logged per kind of connection. This stage drops nothing. It is loaded at every daemon start and when you turn scopes on, and loaded again within about a minute when something it names changes (your first login, an App starting). `k2 agent isolation layout status` and `/boot-status` say whether it is logging, stale (a slice or K2's service was made again since it loaded) or missing, or why it's off. K2 logs these connections; it doesn't refuse any yet. It needs the root helper at protocol 20.

### People
- People: the server itself now refuses to remove, demote or disable its last Owner, from any app or script.

### K2 Connect
- **K2 checks the account server is ours before signing in to it, and can move to a new account server without an update.** Before your password or sign-in token goes to an account server other than the one K2 has always used, the desktop app, `k2 connect login` and K2 itself check that it's one of K2's own account servers. If it isn't, sign-in stops with a clear error naming the server and what failed, and nothing is sent to it, or anywhere else. An account server address you set yourself always wins.
- **A server address with a dot is used as written.** When agents connect across servers, an address like `peer.example.com` is dialed as you typed it; only a bare name (`box1`) is taken as a K2 Connect name.
- **Offline mode (air-gap) also refuses `*.k5.dev` hosts, and K2 Connect hosts given with a port** (such as `http://name.k2.dev:38471`). LAN, Tailscale and plain `http://` addresses work as before.
- **Enrolling a compute node: a controller address with a dot is used as written.** A ticket for `ci.example.com` is dialed at `https://ci.example.com`, and a refusal names that address as it is.
- **A server no longer accepts one of K2's own zones as a custom domain.** Attaching `k2.dev`, `k5.dev` or a name under either is refused at once, with a line that says why (it was refused later before).

### Language models
- **Signing in to an AI tool installs it first when it is missing, with its maker's own installer (Claude Code and Codex; Grok on macOS and Linux), so the sign-in no longer stops with 'could not start'.**
- Only an Admin or the Owner starts an install; anyone else is asked to ask an Admin. Cancelling stops the sign-in; an install that already started finishes on its own.

### Apps
- For App builders: a person's wallet sign-in (`wallet:self`) never installs anything on the server. When the AI tool is missing there, it is refused with `cli_not_installed` ("The App's owner needs to install <tool> first."). Treat any sign-in state you don't know as in progress.
- **Supabase-compatible Apps: image transforms.** `download`, `getPublicUrl` and `createSignedUrl` with `transform` now return resized images (width, height, cover, contain or fill, quality, webp) under the same storage policies as the files themselves. Each rendering is kept beside its file version and removed with it. HEIC and AVIF sources are refused with a clear error, never served full size.
- **Supabase-compatible Apps: full-text search.** `textSearch` (`fts`, `plfts`, `phfts`, `wfts`, with a config such as `english`) works through `/rest/v1`, also inside `or()` and on embeds, as PostgREST 13 answers it. Turning compat on sets the database's default search config to english, as on Supabase, unless you chose one.
- **`and()` nested inside `or()` (and the other way round) now works in `/rest/v1` filters.**
- **Supabase-compatible Apps: `revoke_user_sessions()` works.** A DELETE on `auth.sessions` signs those sessions out within about 2 seconds, device sign-ins too, and `auth.sessions` lists each user's live sessions.
- **`auth.admin.createUser` and `updateUserById` keep `user_metadata` and `app_metadata`, and `updateUser({data})` saves the person's own.** `k2 app compat set <app> admin-password as-given` lets a password the server key sets work as set, as on Supabase.
- **Supabase-compatible Apps: a person's new password through `updateUser` takes their current one too** (`updateUser({password, current_password})`), as K2's own change-password does. A password set from an invite or recovery link needs only the link.
- **Supabase-compatible Apps: `app_metadata` is each App's own.** What one App sets for a person (with its server key, `k2 app user meta` or `k2 app user import`) is in that App's claims and `auth.users` only, never in another App's the person belongs to. A value set before this update moves to the App only when the person belonged to just that one App. For people in several Apps it moves to none, and the server's owner is told once which App users need theirs set again.
- **The `@supabase/ssr` shim on K2's own App runtime keeps the session in cookies only, and is now checked end to end against the real `@supabase/ssr`.**

### Databases
- Database migrations run directly against Postgres, one transaction per file: psql meta-commands are refused with the file and line, CREATE INDEX CONCURRENTLY can't run in a migration (use CREATE INDEX), and a migration can't change a database or role setting (ALTER DATABASE or ALTER ROLE … SET).
- App roles can no longer run these built-in functions: the `*_to_xml` family (`query_to_xml`, `table_to_xml`, `cursor_to_xml`, `schema_to_xml`, `database_to_xml` and their `xmlschema` forms), `ts_stat` and `ts_rewrite`.
- **An imported Supabase database keeps `supabase_migrations.schema_migrations`, and every later migration is recorded there too** (`k2 db import supabase … --no-schema-migrations` drops it, as before).
- **`k2 app compat on` works right after `k2 db import supabase`;** before, it refused the imported `auth` schema.
- **Migrations from an App's CI as SQL text:** `k2 db migrate --sql - --version V --name N`, or an App key with the new `migrate` scope calling `POST /v1/apps/<id>/db/migrate`. Each runs in one transaction through the migration rules, is recorded in both ledgers, and a failure changes nothing.
- A CI migration can't change database- or role-wide settings (`ALTER DATABASE … SET`, `ALTER ROLE … SET`); they stay as K2 set them.
- A CI migration runs at most 30 minutes and waits at most 2 minutes for a lock another session holds; past either it is stopped and changes nothing.

### Workspaces
- **Worktrees, Land and K2's own git status and diff in a folder you haven't trusted no longer run programs named in that repository's settings; trust the folder first.** New worktree (the Changes tab, `k2 sidecar new --worktree`, delegating a work item) and Land answer `git_config_runs_programs` and put the folder's trust card in front of you, before anything is made. K2's status and diffs (`k2 compute run --dirty`, the Land sheet, retire, the AI-commit context) now read the repository without running git. Your own global git settings, such as Git LFS, keep working, and a trusted folder or one K2 made works as before.
- If an agent's repo settings name a program (for example a credential helper or hooks folder), K2 asks you to trust the folder before it stages, commits or makes a worktree there. CI's watch asks the same before it fetches.
- An agent whose folder fence is on runs git itself, in its own terminal: K2 doesn't stage, commit, make worktrees, Land, gather the commit context or fetch for CI for it.
- Land makes its commits with the name and email in your git config, and doesn't sign them.
- Retiring an agent whose folder's .git points to another repository now asks first.

### Mail
- Reading a whole message with `k2 mail read --raw` downloads it once, and repeated or overlapping reads of the same message share that one download.
- Removing a mail domain's DNS records now deletes only the records K2 set: retiring a DKIM key, or removing an App's custom domain, leaves a TXT record of the same name that you added yourself.

### Dedicated servers
- Dedicated servers: run the dedicated bootstrap again after updating; it now writes /etc/k2-vmm-worker.toml.
- Dedicated servers: the dedicated bootstrap stops unless fs.protected_hardlinks and fs.protected_symlinks are 1, and says how to set them.

### Compute
- Compute nodes: a node on 0.46.18 can start Linux jobs again (it no longer refuses one that starts a moment slowly).
- Compute nodes: a `--userns` job on a Linux node that sets both kernel.apparmor_restrict_unprivileged_userns=1 and kernel.apparmor_restrict_unprivileged_unconfined=1 is now refused at once, with that reason, instead of starting with a user namespace that can't be used.

## 0.46.18 — Supabase-compatible Apps, files in Home chats, and call recording

### Desktop app
- **A slow or unreachable other server no longer makes the app look offline; while this server is busy, the app stays usable and shows a small reconnecting note.**
- **The Postal tab is now called Friends: agents on other servers your agent can talk to.** The tab and its server switch say Friends, Add a friend and Friend requests, and a line at the top says it is the Postal service. Addresses still end in `.postal.bot`, and the `k2 postal` commands are unchanged.
- With several K2 windows open, menu commands and their shortcuts act only in the window you're in: ⌘, opens Settings there, not in every window, and New Tab, Close Tab, Toggle Sidebar, zoom and the rest do the same.

### Home
- **Attach files and images in Home DMs and channels.** The message box has the agent chat's own **+** (Attach a file or image), and you can also drop files on the chat or paste an image into the box. Each file uploads at once, its chip showing how far it is, and Send waits until all are up (up to 10 files per message, up to the size the server allows, 1 GB by default). Pictures show in the message, open in the image viewer, and every file has Download. Files go through your server's K2 as you, and only people who can read the message can open them. Files aren't scanned for viruses, so they always download as files and never open in K2. Your server's K2 needs this release.
- **Home remembers which agent you had focused in each group when you switch back.**

### Projects
- **A project's chat is now kept as a Thread.** It reads and works as before everywhere (the Projects page, the phone, Apps and `k2 project`), and every line, read mark and unread count carries over: projects from earlier releases move over in the background after the update. The chat stays with the project, whoever its point of contact is, and goes only when the project is deleted.
- **Project chats get the Thread's message tools.** Long lines fold with See more, you can search the chat, reply to a line, copy it or save it to the stash, and see who is typing. You can delete a line you sent (the server's owner can delete anyone's); the point of contact is told that a line was deleted, never what it said.
- **Files on project lines.** Attach files to a project line from the desktop or with `k2 project msg <project> "text" --file <path>` (repeatable). They are kept in the point of contact's workspace, and the point of contact gets one `Attached:` line per file. A member agent's own file is copied there (`.k2/downloads/projects/<project id>/`).
- **Project chat pushes are grouped like Thread pushes.** A busy project sends one push and then a "N new messages" push after a short wait instead of one per line, shows the latest line when your previews allow it, and stays quiet while you're looking at the chat. Who gets them is unchanged.
- **Project lines are scrubbed of known secrets when stored**, as Thread messages are: a vault secret pasted into a project chat is stored as `[k2v:NAME]`.
- **`k2 project read --all` shows deleted lines as `(deleted)`.** Without it, deleted lines are left out, as the chat shows them.
- `k2 thread project:<name> "…"` posts to a project's chat under the same rules; `k2 project msg` stays the command to use.

### Threads
- **Agents can reply to a specific Thread message or card; click the reply line or a #number to jump to it.** An agent posts `k2 thread <addr> --reply-to '#42' "…"` to point you at a card or message: the reply shows its `↩ #N` line and the start of what it answers, and clicking that line scrolls to it (loading older messages if needed) and highlights it briefly. A `#N` in a message that names a message or card on that Thread is a link too; any other `#N` stays plain text. A number that isn't on the Thread is refused, and nothing is posted.
- K2's informational notices in a Thread no longer count as unread; ones that need you still do.
- **K2 no longer reports a message as not taken, or types it twice, when the agent was busy and read it mid-turn.**

### Live documents
- **When people and agents edit one file together, your typing no longer waits behind the agents.** A person's edit now goes ahead of agents' edits, so a keystroke waits for at most the one agent edit already under way, however many agents are writing. Agents get as much done as before.
- **K2 uses less memory after it saves live documents.** Each open text document keeps one copy of its text instead of several, and on Linux servers the memory a save used is handed back to the system (at most every 30 seconds).

### Voice
- **Sew 0.11.4: calls use less battery on weak connections.**
- **Sew 0.11.5: security updates in its TLS and mail libraries.**
- Encrypted DM calls from the phone connect again: K2 now joins them under the same Sew session as room calls.

### Recording calls
- **Recording stays off until the server's owner turns it on.** Nothing is recorded on a new or updated server. "Recording on this server" and "Record calls in direct messages" are two separate switches, both off. The owner or an admin turns each one on in person, with Touch ID, their login or the vault password. An agent can't turn either on: it asks on a card, and the person who allows it there confirms the same way.
- **Everyone in the call is told.** When someone presses Record, everyone else in the call sees a notice that says who started it, how long the audio is kept and whether any agent can read the transcript. The call shows a red Recording badge the whole time. Nobody is recorded until they press OK on their own notice. In a voice room, someone who doesn't answer within a minute leaves the call. In a direct message call they stay in the call and aren't recorded.
- **Record and Stop in voice rooms and direct message calls.** Either person in a direct message call can start or stop a recording. In a voice room, the owner or an admin chooses who may start one. The badge's tooltip says who hasn't answered the notice yet.
- **The recording and its transcript show in the chat afterwards.** A recording card appears in the direct message or the room's chat, with Show transcript. Only the people in that conversation can read it.

### Apps
- **Supabase-style row security on an App's database (`k2 app compat`, beta).** `k2 app compat on <app> --db <name>` gives one App's database what a Supabase project has for identity: the roles `anon`, `authenticated` and `service_role`, `auth.uid()`, `auth.jwt()`, `auth.role()`, `auth.email()` and `request.jwt.claims`, and an `auth.users` table K2 keeps equal to the App's users (ids kept, so `REFERENCES auth.users(id) ON DELETE CASCADE` works). Policies are standard: `CREATE POLICY … TO authenticated USING (auth.uid() = user_id)`. The brokered lane (`POST /cli/db/query`) runs as `authenticated` with the person's claims. Your server's own connection proves who the person is with `SELECT k2.set_claims(token)` (the token: `GET /cli/skin/identity-token` with their pass, on the gateway link); a login that just sets the claims setting is nobody. `k2 app compat set` holds the anon lane, origins, schemas and limits, with warnings for the risky ones; `k2 app compat status` and `sync-users` check it. Study: `k2 study supabase-compat`.
- **Phone sign-ins an App trusts (`k2 app identity`).** Pin an issuer, its audience and key-set URL; a verified token's email must be a user of the App (else `not_a_user`), a changed sign-in is refused (`identity_changed`) until `k2 app identity unlink`, and keys that expire and can't be fetched refuse every token rather than trust old ones. An App can trust several issuers at once. A verified token works the same on `/rest/v1` and `/storage/v1`, beside the App's own sessions, and its claims (the email among them) reach `auth.jwt()`.
- **App-user metadata.** `k2 app user meta <app> <user>` reads or sets `app_metadata` and `user_metadata` (16 KiB each); both reach `auth.jwt()` and `auth.users`.
- **`k2 app user import <app> --file users.jsonl` brings the people, each keeping their id.** One JSON object per line, as Supabase's `auth.users` export has them. Their bcrypt passwords sign in as they are and are replaced by Argon2 at each person's first sign-in, so nobody is asked to reset. It is a dry run until `--apply`, lists every clash (an id, email or username someone on this server already has), and writes nothing while any clash remains. Running it again updates changed rows and adds new ones; a password someone has set on K2 since is kept. The owner, or the App's own agent with "Let this agent manage its Apps' users".
- **Supabase-compatible data doors, first piece.** An App with the compat layer on answers `/rest/v1` and `/auth/v1` on its own host and on its gateway link, through a pool of Postgres connections that run each request in its own transaction as `anon`, `authenticated` or `service_role`, with the request's claims set for that transaction only. A browser's session cookie, a phone's device pass, a third-party token and the App's server key each map to the role `k2 study supabase-compat` lists; a web session's pass sent as a bearer on the public host is refused, so the pass never needs to sit in the page.
- **`/rest/v1` speaks PostgREST's grammar** for an App with the compat layer on: selects with aliases, casts and JSON paths; filters (eq, neq, gt, gte, lt, lte, like, ilike, match, in, is, contains, not, one level of or/and); embeds through foreign keys with hints, `!inner` and their own filters, order and limit; order with nulls first or last; limit, offset and Range; single and maybeSingle; exact, planned and estimated counts; inserts, bulk inserts, upserts, updates and deletes with `return=representation`; and rpc calls. Answers and errors have PostgREST's shape (a unique violation is 409 `23505`). A part of the grammar K2 doesn't carry yet is refused with a 400 `K2REST001` that names it, never answered wrongly. The schema cache reloads by itself when a request names a table or function a migration just made.
- **`/auth/v1` answers supabase-js's auth calls over K2 App users:** getUser, updateUser (password), signInWithPassword, refresh and setSession, exchangeCodeForSession, verifyOtp for invite and recovery links, signOut, and with the server key the admin user calls and generateLink. On the App's public host a session is an HttpOnly cookie and the answer holds no token. A mailed link only lets the person set a password; setting it makes the session.
- **`@k2/supabase`** (sdk/supabase): a small shim for supabase-js. Its cookie adapter for `@supabase/ssr` keeps the session in K2's HttpOnly cookies, and its browser wrapper sends getUser, getSession, updateUser and signOut to the door with the cookie. `k2 study app-rest` covers the doors and the shim.
- **Two new App key scopes:** `service` (the App's server key on the compat doors, `service_role`, on the gateway link unless the owner allows the public host) and `links` (invite and recovery links handed back to the App to mail itself).
- **Supabase-compatible file storage on an App's own host (`/storage/v1`).** With the Supabase-compatible layer on, supabase-js's `storage.from(bucket)` and the Dart storage client work against the App's own host with only the URL and the key changed: upload (raw or multipart, `x-upsert`), download with ranges, remove, list, move, copy, signed download and upload URLs, and public buckets. Buckets and objects are rows in the App's own database (`storage.buckets`, `storage.objects`, `storage.foldername()`), so the App's own storage policies decide every call, as the signed-in person, as `anon`, or as `service_role` for the App's server key. Answers are Supabase's own, including its exact duplicate answer for an upload that is already there. Image transforms, resumable TUS uploads and the S3 protocol are not in this version; each is refused by name.
- **Signed URLs that outlive the session.** A signed link names one path and an expiry, signed by the App's own key in the vault; it keeps working after the person who made it signs out, with no per-person cap. `k2 app storage key rotate <app> --yes` ends every link at once.
- **`k2 app storage import`** copies a Supabase project's buckets and objects into an App, in the daemon: each object checked by size and MD5, a rerun copies only what changed, a cut transfer resumes, and `k2 app storage verify` re-hashes everything. The project's key stays in the vault. Also `k2 app storage status|enable|buckets|bucket|ls|import-status`, and `k2 study app-storage`.
- **App cron.** `k2 app cron add <app> "*/15 * * * *" --path /api/cron/sync` has the K2 daemon call the App's own route on a schedule, headless, with `Authorization: Bearer $CRON_SECRET` (a vault secret the App also gets as env; never printed). A run still going makes the next slot skip; missed slots skip or run once (`--missed once`); every run is logged (`k2 app cron logs`), and three failures in a row tell the App's workspace. `k2 app cron list / run-now / rm`; `k2 study app-cron`.
- **Apps stop cleanly again on servers with AppArmor and K2's Podman.** A misspelt rule in the k2-app AppArmor profile kept the stop signal from reaching an App, and kept an App's own processes from signalling each other (a server's HUP or USR1 to its workers, `kill -9` inside the App). The profile now allows signals between an App's own processes; the container already keeps an App's processes from reaching anything outside it. Servers pick up the new profile from the next box prepare.
- **`k2 app box unprep` no longer refuses because of K2's own processes.** With every App stopped it said `apps_running`, counting Podman's pause process, the App engine and the App user's D-Bus. It now counts only processes that belong to an App.
- An App guest's copy no longer follows links inside the copied folder, and uploads never create anything outside the room.

### Databases
- **`k2 db import supabase <dump> --db <name>` brings a Supabase project's database to K2, recognisably the same.** It reads the project's `pg_dump -Fc` and restores it into a fresh database this workspace owns: Supabase's own schemas and extensions are left out, the database's migrator owns every object (so SECURITY DEFINER functions keep working as before), grants to `anon`, `authenticated` and `service_role` are kept, and policies, triggers and data come across. K2's own `auth.users` holds the same user ids (never a password) and `storage.buckets` and `storage.objects` hold the dump's rows. `FORCE ROW LEVEL SECURITY` is lifted with a warning naming each table, and Supabase's 14-digit migrations become `0001_name.sql` files recorded as applied, with the map in `.k2/db/supabase-migrations.json`. Anything it can't carry (a call into `vault`, `net` or `cron`, an `auth` table K2 doesn't have, a policy for another role) stops it with the list; `--allow-unresolved` restores anyway, and `--dry-run` shows the report without writing. Import into a cluster of the App's own (`k2 db cluster create 17 --name <app>`).
- **New databases take CONNECT from PUBLIC.** `k2 db create` now gives CONNECT only to the database's own roles; grants and App connections already carried their own.
- **`k2.skin_uid()` counts the principal lock only when K2 wrote it.** As `k2.actor_info()` already did, the lock must be owned by the database's migrator; any other table of that name is ignored. Existing databases get the new helper at the next daemon start. `k2 db --help` and `k2 study db` now say plainly that a reader or grantee can set which App user it acts as, so per-user rules aren't a boundary for them.
- **Restore a named Postgres cluster to a moment.** `k2 db cluster restore <name> --to <time> --as <new-name>` builds a new cluster beside the old one from the newest base backup before that moment and replays the WAL archive to it; the old cluster is never touched. Times can be `2026-11-22T10:15:00Z`, `2026-11-22 10:15` (UTC), with an offset, or `-15m` / `-2h` / `-1d`. A missing WAL segment, or a moment later than the newest WAL on the box, is refused before anything is made. Needs root helper protocol 19 (`k2 root-helper update`).
- **Base backups, every day.** K2 takes a base backup of every named cluster that archives WAL once a day, headless, beside its WAL spool (the newest 7 stay). `k2 db cluster basebackup <name>` takes one now; `k2 db cluster backups <name>` shows them, the WAL, the window a restore can reach, and the last drill.
- **Switch a database to its restore, and back.** `k2 db cluster switch <db> --to <restored-cluster>` shows the moment the data goes back to and what is lost, and changes nothing until you confirm (`--yes`). Then it closes the old copy, sets K2's logins and each App's again on the restored cluster, moves the database there and re-hosts its Apps. The old cluster is kept, closed: `k2 db cluster switch <db> --to <old-cluster>` rolls back.
- **Restore drills.** `k2 db cluster restore-drill <name>` restores into a throwaway cluster, proves the rows match the moment (marker rows around it and every table's row count), removes it and records the result. `k2 db cluster backups` warns when the last good drill is more than 30 days old.

### Published sites
- **Published services started with --cmd now get HOST=127.0.0.1 and their PORT, and K2 warns when one listens beyond the server itself. Mark a service `k2 publish expose <name> public` if that's on purpose.** A service that listens on every address can be reached on its own port, around the server's front door (:443) and any App sign-in. K2 now checks where each `--cmd` service listens after it starts (and every 5 minutes) and warns in `k2 publish ps`, the service's log and `k2 vault doctor`, with the exact fix; it never stops the service. `k2 publish expose` is the owner's: `public` means no warning and no `HOST=127.0.0.1` from the service's next start (`ps` shows `[expose public]`, and the access audit log records it); `server` undoes it. An agent can't change it.

### Email hosting
- **Agents that manage email hosting can create as many addresses as they need; the owner can still set a cap.** A workspace whose agent has "Let this agent manage hosted mail" on no longer stops at the default of 5 addresses. The owner sets a cap for it on purpose with `k2 hostmail config --workspace <ws> --address-cap <n>`, and `--address-cap none` clears it. An agent without the switch keeps the default of 5, as before. `k2 hostmail config` shows each workspace's cap, for example `Addresses: unlimited (this agent manages email hosting)`. Send limits, mailbox quotas and the other server-wide limits are unchanged. An agent that manages email hosting can no longer set or clear the cap on its own workspace: that cap is the owner's.
- **An agent can ask for a different address cap on a permission card.** When `k2 hostmail create` stops at the cap, or `k2 hostmail config --address-cap` is refused, the refusal ends with `k2 permission request mail.address-cap cap=<n|none> target=<workspace> --why "…"` (permission cards on). The card names the workspace, its cap today and what it becomes; the owner or an admin allows it in one tap, the cap is set, and the change is in the Access Audit.

### Mail
- **A linked inbox no longer stays busy after reads time out:** K2 now gives up on a stalled mail connection and frees its place.

### Compute
- **A CI job now gets the machine it needs within about a minute, even when build-ahead work fills it.** When no node that fits has a free slot, and none should free one within about 5 minutes, a CI-tier job ends this server's own Standard jobs on the node it needs, the one that has run the least first, and starts there. The ended job isn't a failure: the same job is queued again (same id, no retry used), `k2 compute wait` and `wait --follow` carry on to its final exit code, and `k2 compute fetch` gets the final run's files. An auto job stays off that node for 30 minutes; a job pinned to the node runs next there. CI and Priority jobs, other servers' jobs and soaks (Batch, or a job expected to run, or allowed by `--timeout` to run, over 2 hours) are never ended. `k2 compute get`, `jobs` and `status` say `displaced by <job> (<who>)`, the CI job says what it is doing or `waiting: no displaceable job on <node>`, and `status` counts the last day's ended runs and the minutes they cost. Build-ahead work should use the standard tier with an honest `--timeout`.
- Your own server's compute jobs can no longer create user namespaces unless the node's owner allows it for that job with --userns. Jobs can no longer use io_uring, bpf, userfaultfd, perf_event_open, the kernel keyring (keyctl, add_key, request_key), kexec, kernel module calls, open_by_handle_at or personality changes.
- **New compute nodes join every workspace's node list automatically, unless the owner fixed that list.** A machine newly added to this server goes on every list that exists, so a job no longer waits for a person to add each new node to each list. To keep a list exactly as it is (one that pins a deliberate window, say), the owner or an Admin runs `k2 compute allow-nodes --fixed on --workspace <ws>` from a terminal outside K2; `--fixed off` lets new nodes join it again. Every list made before this update follows new nodes. `k2 compute allow-nodes` and `k2 compute nodes` say which a list is.
- **A managing agent can ask to change another workspace's node list with a one-tap card.** An agent that hired a workspace, or one that may manage this server's compute nodes, runs `k2 compute allow-nodes --add <node> --workspace <ws>` (or `--remove <node>`, or `--clear`). K2 refuses it and prints the card to ask for: `k2 permission request compute.allow-nodes-for target=<ws> add=<node>`. The owner or an Admin sees the workspace and each node, and Allow makes exactly that change; Deny changes nothing. Only nodes granted to that workspace can be added, and an agent that doesn't manage the workspace can't ask.
- **Compute jobs no longer fail at start with a misleading 'No such file or directory' when a machine reuses a work slot right after another job.** The next job's checkout no longer races the last job's cleanup of the same project. A job whose working folder isn't there now fails before it starts, with `cwd_missing` and the folder and commit named (`k2 compute run` starts a job in the folder you ran it from, so that folder must be in the commit). A program that isn't on the job's `PATH` is named with that `PATH`.
- **Compute queues by expected run time too: quick jobs no longer wait behind long ones, and long jobs still start within a bounded time.** Within a tier, a job expected to end sooner starts first, and a job's place rises the longer it waits. A job that has waited an hour goes first and holds the next free slot, on its node and across the nodes K2 places on. Jobs that should end before it could start may still use that slot, so a node is never held idle long. A newer job starts ahead of an older one only when it should end before the older one could start. CI and Priority stay ahead, pinned jobs stay on their node, and with no run times known the order is the same as before.
- **`k2 compute run` and `k2 compute test` take `--expect <time>`** (for example `--expect 12m`), or `--expect unknown` on a first run. The expected time comes from the job's earlier runs (the same `--tag`, or the same command), else from `--expect`. When three or more earlier runs disagree with `--expect`, the runs win and `k2 compute get` says so. If a run takes more than three times its stated time, `--expect` is ignored for that kind of job for a week. A finished job prints what to pass next time: `took 11m40s; next time: --expect 12m`. It appears in `k2 compute get`, `k2 compute wait` and the completion notice. `k2 compute get` and `k2 compute queue` show each job's expected time and why it is where it is.
- **Label compute nodes for your own server, and send jobs only to nodes with a label.** `k2 compute node label <node> add release` (or `remove`) puts a word on a node, `k2 compute node labels` lists them, and `k2 compute run --label release` places the job only on nodes carrying every label you ask for; the "placed on" line names them. The labels are your server's own: they are never sent to the node, and another server that uses the same node never sees them. The owner, an Admin or an agent with "Allow managing compute nodes" changes them; agents can read the labels of nodes they're granted. `--label key=value` still picks by the node's own labels. `k2 compute run --for <version>` records which release a job is for.
- **One submitter's waiting jobs no longer hold each other up across nodes.** When K2 places a job and it fits on a node with a free slot, it starts there, even when the same submitter's older job is still waiting for room elsewhere. A node with free slots also takes a waiting job when its own queue holds only work that can't start yet, such as a Batch job waiting for an idle node or a job too big for its free memory. Jobs pinned to a node keep their order. A job waiting on the server shows its node as `planned`, not as a node it is bound to.
- **System packages a node already has no longer need approving again, and one ask makes one request.** A job's `--needs sys:…` passes when the packages are installed on the node, even when they're on no approved list (a package allowed once, or installed by hand); K2 still installs nothing nobody approved. Running a job again while its package request waits reuses that request instead of filing a new one, so the owner sees one request and one card. The package card has **Allow once** and **Always allow on <node>**, which also puts those packages on that node's approved list (the same as Settings' Allow and add to the approved list, or `k2 compute node packages approve <request> --add`), and its answer says which was picked. Deciding in Settings or on the command line closes the card with the same answer.

### Agents
- Cloning refuses archive entries that would land outside the new workspace.
- A workspace hired with an API key is now created the same way as an agent's hire: K2 refuses links in its path and never takes over an existing folder outside the key's root.
- Hiring with an API key now refuses a hire root that another user on the server could change (a folder not owned by the server's user, or writable by a group or everyone, /tmp included). Move the root into a folder only the server's user can write.
- **A new agent from a template gets the permissions it suggests, as far as you can give them.** On the Review of Create an agent, each permission the type suggests is a checkbox: ticked ones are turned on when you create it, and you can untick any. One you can't turn on yourself is asked of someone who can, on a card in the new agent's Thread. With permission cards off, it stays off, and the Review says who can turn it on and how. In a terminal, `k2 agent hire --template <id>` prints the same for each one, and `--decline <permission>` leaves one off.
- **An agent that hires passes on only what it has.** An agent with "Let this agent hire agents" on hires only inside the hire root, and gives a new agent only switches it has on itself, never database access or compute; a person is asked for the rest on a card. It can't hire into an existing workspace, its own included. Every permission a hire turns on, asks for or can't give is in the access audit.
- An agent with only a ROLE.md now wakes with its real role, and teammates' roles show too.
- **K2 now tells an agent session from your own shell tab by how K2 started it, not by the program it runs.** A session K2 starts for an agent (its chat, a heartbeat, a sidecar, `k2 terminal spawn`, a `k2 remote-session` shell) follows the agent's rules whatever its launch command is (`bash`, `npx`, a wrapper script). Only a plain shell tab you open in K2 counts as you, as before.
- **After this update, shell tabs that were already open count as agent sessions until you open a new tab.**

### Permission cards
- **An agent can ask to move a published site's name to its workspace with a permission card; the owner approves it in one tap.** After a server move a name can still belong to an old workspace (`label_owned_by_other_workspace`), and only the owner or an admin may `--transfer` it. That refusal, and an agent's own `--transfer`, now end with `Ask with: k2 permission request publish.transfer label=<name>`. The card names the workspace that holds the name now; Allow moves it to the asking workspace, recorded in the access audit log with who allowed it, and the agent runs its command again. If the name moves again before the tap, the card goes stale and nothing changes.
- **Agents can ask on a card to switch a compute node's "pinned jobs only" mode.** `k2 compute node pinned-only <node> on|off` is still the owner's or an admin's, and an agent (one that may manage compute nodes too) is refused. Its refusal now ends with `Ask with: k2 permission request compute.node.pinned-only node=<node> on=true|false` instead of pointing at "Let this agent manage compute nodes", which was no help. The card shows the node, the change and the agent's reason. An owner or admin turns it on or off with one tap, as themselves, and the Access Audit names the agent that asked. Deny changes nothing.

### Logins and passwords
- **Resetting your own password is never temporary.**
- **On a server with web access off, the phone can now finish a temporary password: sign in with it, then choose your new one.**
- **A new hosted server's first owner login comes from your k2.dev account again.** As before, it is there when the server is ready, and you can reveal its initial password on your k2.dev dashboard. The k2.dev dashboard now sets it up directly, together with its website-management login. This works on hosted servers only, and only once: only the dashboard can do it, only for the account the server is linked to, and only on a server set up as hosted. After the first time it is refused for good, even if every owner login is later removed. Agents and the server's own token can't use it.
- **The server setup script works again.** Since 0.46.15 it stopped when it made the first owner. It no longer makes any login: making an owner takes a person present, and the k2.dev dashboard makes a hosted server's logins. On a self-hosted server you run `k2 users add <you> --role owner --keep-password` from your own SSH login. `K2_OWNER_USER` and `K2_OPS_USER` now stop the script before it starts.

### Wiki
- If your workspace's wiki is a link to a folder elsewhere (an Obsidian vault, say), approve that location once in Settings so API keys and templates can add notes to it.

### Git
- **Changes, commits, merges and discards now use the git installed on your computer.** If git isn't installed, K2 says so and shows how to install it. Reading changes and diffs doesn't need it.
- **On Windows, K2 follows your git's line-ending settings when it restores or merges files.**
- **In a workspace you haven't trusted, K2 won't stage, commit, merge or discard with git if the repository's own git settings run programs (such as filters or merge drivers). Trust the workspace first.**
- **The same goes when K2 can't read those settings, or can't open the repository itself.** Trust the workspace first.

### Command line
- k5 reads the owner-fallback setting the same way bash does.
- **`k2 terminal spawn --command` runs a full command line (with arguments, pipes and quotes); before, only a single program name worked.**
- **`k2 terminal spawn` in a workspace's folder no longer ends that workspace's chat.** With `--cwd` (or the project path) pointing at a workspace, the new terminal took the workspace's own session: its pinned chat was stopped and the command ran in its place. Every spawn now starts a terminal of its own beside the chat, also when you spawn with the same `--agent` again.
- **Messages to agents on other servers retry briefly when the other server is busy, and say clearly if they still couldn't be delivered.** `k2 msg <agent>::<host>` (live text and `--inbox-wake` / `--inbox-silent` files) asks the other server up to three times, a few seconds apart, when it doesn't answer or answers that it is busy; a refusal (such as 401 or 403) is never asked again. A send that still fails exits non-zero with one line naming the server, the step (roster or send), the attempts and the last error, and says nothing was delivered and to send again; for a file package it names every file. A message that reached this server's outbox but not the other server still says QUEUED (not delivered yet), for file packages too, and K2 delivers it from the outbox later. A retry never delivers a message twice.
- **A message to another server is never delivered twice, and a send that may have landed no longer says "nothing was delivered".** When the other server takes the message but doesn't answer in time, `k2 msg <agent>::<host>` (and `--inbox-wake` files) now says DELIVERY UNKNOWN: it may or may not have received it, so check with them before sending again; K2 keeps retrying it from the outbox. The receiving server remembers each message it has taken (across restarts too) and answers a repeat "already received" without typing it, filing it or posting it again.
- When something can't be asked for with a card, K2 now tells you how to send feedback about it, where agents are allowed to report problems.
- **On a server with no owner login, purge now asks you to set an owner password first, then uses it.** `k2 app uninstall --purge` and `k2 hostchat purge` failed with `no_confirm_method` and no next step on a server with no owner login, vault password or Touch ID. They now refuse with the one command to run first, from your own terminal on that server: `k2 users add <your-name> --role owner --keep-password`. After that, each purge asks for that login's password. A server with a vault password or Touch ID uses it as before, and agents still can't purge.
- **`k2 desktop env` works in terminals K2 opens for an agent** (`k2 terminal spawn --agent <name>`), whatever program they run. A person's own shell tab is still refused.
### Licences
- Licence notices for third-party code now ship with the app, the server package and the web app.

### Support
- The support address is now hello@alakazamlabs.com.

## 0.46.17 — Read-only calendar links, live documents that save in groups, and agents that report only with your yes

### Command line
- **A card's `--options` splits on `;`, never on a comma.** `k2 thread ask` and `k2 tickets ask` read `--options "No, the clean-up is enough; Yes, rewrite it"` as two choices, commas kept in each. A value with commas and no `;` stays one choice, and the command says so in one line: `--options splits on ';'; this became one option. Use ';' between options, or repeat --option`. The repeatable `--option "…"` (now on `k2 tickets ask` too) is still the easiest way. K2's server reads a card's options the same way, so an older `k2` that sends a comma list gets one choice, not several.
- **Restart Codex tabs that were open before this update** (close and reopen them) so k2 commands keep working in them; until then they say so and send nothing. A `k2` command from Codex now runs only in a tab K2 opened with Codex's own server, where no other tab's Codex can run it. In any other K2 tab (one from before this update, `codex` typed in a tab's shell, or under a Codex server another tab started) it sends nothing and exits 3 saying to reopen the tab from K2; `k2 help` and `--help` still work there. In your own terminal outside K2, and on a server with session passports off, nothing changes.
- **K2 checks that a `k2` command from Codex comes from its own tab's conversation.** A command that carries a Codex tab's passport is refused, with a line saying what to do, when it names another conversation or none, or (on the tab's own socket) when it runs outside that tab. A Codex older than K2 supports is refused; one newer than K2 has tested works when its own log confirms the conversation, and the K2 daemon logs one warning line for that version. After `/new` or `/clear`, commands work again as soon as Codex has started the new conversation's log.
  - If the new Codex conversation check gets in your way, a server's owner can turn it off for now by starting the daemon with `K2_CODEX_PASSPORT_BIND=0`. The switch is temporary and goes away in a later release.
  - Known limit: K2's agent hook reports (`/hook/complete`, `/hook/event`) are not part of this check; they keep their own checks of the tab and of the process that sends them.
- **A command under `k2 vault run` gets its secrets, not your identity.** The session's passport reaches K2's run helper on a pipe, never in an environment, and the command's environment holds no K2 passport or token. A `k2` the command runs refuses with exit 3 and says to run it outside vault run. In your own terminal and an agent's own shell, `k2` works as before. `k2 vault run` needs the K2 daemon of this release; an older one is refused with a line saying to update it.
- **`k2 db --help` says plainly where `k2 db run` puts the connection string.** It is in the command's environment, password included, as `DATABASE_URL` (or the name you give with `--as`), so the command and anything it starts can read it; it is never on a command line, printed or logged.
- **An agent can ask to read another workspace's database.** `k2 db browse` (or `k2 db list --all`) names every database on the server with its owner workspace and the Apps that use it, never a DSN. `k2 db request-read --db <name>` (or `--app <app>`, or `k2 app db connect <app> --read-only`) puts a card on its Thread for an owner or admin; Allow gives that workspace read-only access to exactly that database, as `k2 db grant <workspace> --db <name> --level read` does, and Deny changes nothing. `--assign <login>` asks one person, `k2 db requests` shows where each ask is, and once allowed `k2 db dsn --db <name>` is the read-only DSN.
- **`k2 db grant` and `k2 db revoke` now cover tables in the `public` schema.** On Postgres 15 and later, a read or write grant gave nothing on those tables, which is where migrations put App tables. Existing read and write grants now also cover the `public` schema's tables, from the database's next migrate, restore, upgrade or grant. K2's own `_k2_*` tables are never granted, and a database's own agent login can read its migration history but no longer change it.
- **`k2 db revoke` now removes every right a workspace held on a database's `public` tables**, including default privileges an older K2 set; K2 also clears any such leftover rights once, on its first start after the upgrade.
- **In a K2 terminal, commands keep the session's identity when its socket fails: they send the session's passport, or nothing.** A command that asks K2 over the session's own socket first (`k2 send-feedback`, `k2 compute`, `k2 app`, `k2 doc`, `k2 read`, `k2 msg` and the browser opener among them) and goes on over loopback when that socket fails sends the session's passport there. A session with no passport sends nothing and says so. While the socket works nothing changes, and in your own terminal outside K2 commands act as you, as before.
- **A request that reached K2 but timed out waiting for the answer is no longer sent a second time on systems with a newer curl.** The command line told a connection that never opened from an answer that never came by a line in curl's log, and newer curl words that line differently, so a `k2 done` or other change could reach K2 twice. It now asks curl itself whether the connection opened. A request whose connection never opened is still tried again, and a change it can't be sure about is never sent twice.
- **When `ps` can't run, a request that fails no longer prints a second line.** Some sandboxes and restricted users can't run `ps` on macOS. There, a request K2's server never answered printed its own error and then a second line: `Expecting value: line 1 column 1 (char 0)`, or `No items.` from `k2 inbox`. The command line now uses `pgrep` when `ps` is refused. With neither, a command in its own process group (as a terminal starts it) still ends with only the error line. Nothing changes when a request is answered.
- **`k2 heartbeat wake` says why when it can't run, instead of reporting nothing to do.** When the inbox check fails (K2's server refuses it, answers with an error or with something that isn't JSON, or can't be reached), the command prints one line naming the reason and exits non-zero: 3 for a refusal you can ask for, with its Ask with: line, and 1 for the rest. "noop" still means the server answered and there is no inbox work. It also sees the workspace inbox again: it asked a route retired in 0.39, so a new item waiting in the inbox never woke the manager. It now reads the current inbox, and an item nobody has filed yet counts as work. When it can't read which sessions are running, before a launch or while it waits for the launched manager, it stops the same way instead of taking the manager as asleep and launching one. While it waits, a server that is restarting or still migrating is asked again until the minute is up, and only then is it an error. And it says "notified" or "launched" only when K2's server took the triage message or the launch; one that fails gives its error the same way. Those lines now print on their own, without the server's raw answer glued in front. It also runs in a workspace or home folder whose path has a quote in it; before, the check stopped there before it asked anything.
- **`k2 heartbeat log` says why when it can't show the log.** When K2's server refuses it, answers with an error or with something that isn't JSON, or doesn't answer, the command prints one line naming the reason and exits non-zero: 3 for a refusal you can ask for, with its Ask with: line, and 1 for the rest. Before, it printed the raw answer or nothing and exited 0. The table itself is unchanged.
- **The command line reads the air-gap setting without Python.** With `"airgap": true` in K2's settings, `k2 daemon install`, `k2 connect login`, `k2 tunnel enable` and the other commands that reach hosted services refuse on a server with no python3, the same as on one with it. A settings file that can't be read, or an `airgap` value that isn't `true` or `false`, refuses too and says why.
- **`k2 update --help` prints the update usage and sends nothing** (before, it asked GitHub for the latest release). It needs no running daemon.
- **`-h` or `--help` anywhere on `k2 api` and `k2 api-key` prints help and changes nothing.** Before, `k2 api on -h` turned the public API on and `k2 api-key revoke <id> -h` revoked the key. Now every one of their commands (`on`, `off`, `status`, `create`, `list`, `hire-ceiling`, `revoke`, `disable`, `enable`) prints its usage on stdout, exits 0 and sends no request when `-h` or `--help` is anywhere in it. The usage text is unchanged.
- **`-h` or `--help` anywhere on `k2 board` prints the board help and changes nothing.** Before, only a first word of `-h` or `--help` printed it, and `k2 board add --help` added a sticky with a field "help". Now every `k2 board` command, on a Garden board or a `.k5board` file, prints the help on stdout, exits 0 and sends no request when `-h` or `--help` is anywhere in it.
- **`-h` or `--help` anywhere on `k2 voice` prints the voice help and changes nothing, even after a flag that takes a value.** Before, `k2 voice leave --call --help` left the call and `k2 voice join lounge --call -h` joined the room: the flag took `--help` or `-h` as its value. And a `k2 voice` usage error is one line of valid JSON whatever it quotes: a quote or backslash in a flag or a command no longer breaks it.
- **`-h` or `--help` anywhere on `k2 tunnel` prints the tunnel help and changes nothing.** Before, `k2 tunnel stop -h` stopped the tunnel, `k2 tunnel start --help` and `k2 tunnel enable -h` started it, and `k2 tunnel release --confirm --help` unpaired this device; only a first word of `-h` or `--help` printed the help. And `k2 connections help` prints the connections help with exit 0, as `k2 connections --help` does (it printed the usage and exited 1).
- **`-h` or `--help` anywhere on `k2 app grant hooks` prints its usage and changes nothing.** Before, `k2 app grant hooks retry <id> -h` retried the row, `skip <id> -h` skipped it and `reconcile -h` started a reconcile. The usage line now prints on stdout, like every other help.
- **Help is quick when K2's server is down or stuck.** Inside a K2 terminal, `k2 help` and the pages that name permission cards ask the server two quick questions; each now gets one try of at most a second, and the page prints in full either way. With the server stopped, `k2 help` took several seconds while it retried.
- **`k2 app --help` prints the App page on stdout.** It printed the page on stderr with nothing on stdout, so `k2 app --help | less` showed nothing. `k2 app grant --help` prints on stdout too. The text is unchanged, and a usage error still prints it on stderr.
- **`-h` or `--help` anywhere on `k2 hooks` prints the hooks help and changes nothing.** Before, `k2 hooks install -h` ran the hook installer, `k2 hooks uninstall -h` removed K2's hooks and `k2 hooks status -h` asked for the status, and `k2 hooks -h` printed the usage as an error (exit 1). The help now prints on stdout with exit 0, and needs no connection to K2. `k2 hooks emit -h` keeps its own help.
- **`k2 hooks install` and `k2 hooks uninstall` say so when K2 answers with an error.** They print `Error:` and the reason on stderr and exit 1, or 3 for a refusal, with its Ask-with line. Before, the error line was thrown away and the raw answer printed with exit 0, so a refused install looked like a success.
- **`k2 hooks status` says so when K2 answers with an error**, as `k2 hooks install` does: `Error:` and the reason on stderr, exit 1, or 3 for a refusal, with its Ask with: line. Before, it printed K2's raw answer and exited 0, so a refused status looked like one.
- **`k2 hooks install --json` and `k2 hooks uninstall --json` fail on an error answer.** They print K2's answer as it came, as before, and now exit as they do without `--json`: 1, or 3 for a refusal, with its Ask with: line on stderr. Before, they exited 0 whatever K2 answered, so a script couldn't tell a refused install from a done one.
- **`k2 hooks status --json` fails on an error answer too.** It prints K2's answer as it came and exits 1, or 3 for a refusal with its Ask with: line on stderr; before, it exited 0 whatever K2 answered.
- **`k2 hooks status --limit` takes a number only.** A `--limit` or `-n` with no value, or with one that isn't digits, prints `Error: --limit needs a number` and exits 2, sending nothing. Before, a missing value stopped with a shell error, and any other word went into the request as typed.
- **`k2 heartbeat status --limit` takes a number only, as `k2 hooks status --limit` does.** A `--limit` or `-n` with no value, or with one that isn't digits, prints `Error: --limit needs a number` and exits 2, sending nothing. Before, a missing value stopped with a shell error, and any other word went into the request as typed.
- **`k2 msg <agent> --signal <kind> --payload ''` sends an empty payload on a Mac too.** macOS's built-in bash sent the text `{\}` instead; a `msg` or `status` signal now carries empty text there, as on Linux.
- **`-h` or `--help` anywhere on `k2 app install --catalog` prints the catalog help and installs nothing, even after a flag that takes a value.** Before, `k2 app install --catalog <entry> --address --help` started the install with `--help` as the address. A flag that takes a value (`--catalog`, `--address`, `--id`, `--variant`, `--version`, `--workspace`, `--domain`) as the last word is now a usage error (exit 2) that names it.
- **`-h` or `--help` anywhere on `k2 app catalog` prints the catalog help and sends nothing, even after a flag that takes a value.** Before, `k2 app catalog retry <job> --app -h` retried the job and `k2 app catalog job --app -h` asked for an App named `-h`. A `--id` or `--app` with no value after it now says `usage: --id needs a value (k2 app catalog --help)` and exits 2; before, it exited 1 with no message.
- **`-h`, `--help` or `help` anywhere on `k2 app approve` and `k2 app push devices rm` prints the help and changes nothing.** Before, only the first word was read: `k2 app approve <id> -h` looked up the request and asked for your confirm, and `k2 app push devices rm <app> <id> -h` removed the phone.
- **On `k2 app` commands, the word `help` before `--` shows help and is never read as a name; give a name that is literally `help` after `--`.** Before, a trailing `help` was taken as the App, request or login: `k2 app deny <id> help` denied a request named `help`, and `k2 app pairing off <app> help` turned pairing off for an App named `help`. `-h` now prints the help on the `k2 app pairing`, `push` and `email` verbs that refused it, and `k2 app deny -h` prints on stdout like every other help page.
- **`k2 terminal write <id> --agent` with no name is a usage error.** It prints `Error: --agent takes a value` and exits 2, sending nothing; before, it sent the word `--agent` to the terminal as the message.
- **`k2 sessions compact` works on Linux.** It read each segment's size in a way only a Mac's tools understand, so on Linux it stopped with a shell error before printing its counts. It now reads sizes the same way on every system.
- **`k2 sessions compact` prints valid JSON for any session id.** A quote or a backslash in the id is now escaped in its one-line answer, so a JSON reader takes it.
- **`k2 explain MPC-E…` asks the docs kit, never a file.** A Markdown kit id went to `k2 doc explain`, which took the id as a document's path: a file of that name in the folder you ran it from was opened as the document. It now asks K2's server for the kit's own explain, sends no path and reads no file.
- **`k2 explain MPC-E…` works with Board files off.** Explaining a docs kit id is documentation, so it no longer waits on the Board files preview: it asks the server's own read for the kit's explain, which any agent may use, and gets the same page. Against an older server that doesn't have it yet, it says so in one line and asks you to update the server.
- **In a session with no passport, K2's commands send no empty credential on the session's socket.** A read such as `k2 read <workspace>`, and `k2 workspace launch`, sent an empty `Authorization: Bearer` line there; with no passport it now sends no Authorization line at all, as `k2 done` already does, and with a passport the line is unchanged.
- **`-h` or `--help` anywhere on `k2 msg` prints the msg help and sends nothing, in every form.** Before, `k2 msg <workspace> --signal <kind> --help` sent the signal, and a flag that takes a value (`--signal`, `--payload`, `--from`, `--title`) took `--help` as its value. The `--inbox-wake`, `--inbox-silent` and Postal forms now print the same help too, instead of an unknown-flag error. The help text is unchanged.
- **`-h` or `--help` anywhere on `k2 vault fetch` prints the fetch help and sends nothing, even after a flag that takes a value.** Before, `k2 vault fetch <url> --secret A --json --help` sent the fetch with `--help` as its body; `-d`, `-H`, `-o`, `-X`, `--dst`, `--fmt`, `--max-bytes` and `--timeout` took `--help` as their value the same way.
- **`-h` or `--help` anywhere on `k2 terminal spawn` and `k2 terminal read` prints the usage and does nothing else.** Before, `k2 terminal spawn --command ls -h` spawned the terminal and `k2 terminal read <id> -h` read it.
- **`-h` or `--help` anywhere on `k2 fed` prints the usage and changes nothing.** Before, `k2 fed enable --help` turned federation on and `k2 fed send <to> <text> -h` sent the message.
- **`-h` or `--help` anywhere on `k2 review` prints the review usage and sends nothing.** Before, `k2 review approve <agent> <branch> -h`, `reject <agent> -h` and `feedback <agent> -m <text> -h` sent their request.
- **`-h` or `--help` anywhere on `k2 skills` prints the usage and changes nothing.** Before, `k2 skills create <name> -h` created the skill, `remove <name> -h` removed it and `regenerate -h` regenerated them all.
- **`-h` or `--help` anywhere on `k2 commit` prints the usage and commits nothing.** Before, `k2 commit -h` asked for an AI commit.
- **`-h` or `--help` anywhere on `k2 approve` prints the usage and changes nothing.** Before, `k2 approve cancel <id> -h` cancelled the request and `k2 approve agents <workspace> on -h` turned it on. `verify`, `show` and `key-id` keep their own help.
- **`-h` or `--help` anywhere on `k2 publish` prints the help and changes nothing.** Before, `k2 publish subdomain claim acme -h` claimed acme, and `k2 publish subdomain claim -h` and `k2 publish subdomain create -h --target <endpoint>` took `-h` as the label. The publish usage prints as `k2 publish --help` prints it; `status`, `secret`, `env` and `subdomain list` keep their own help. Help needs no connection to K2: on a computer where K2 isn't running it still prints, instead of `Error: Cannot connect to K2.`
- **A `k2 publish subdomain` label can't begin with `-`.** `claim`, `unclaim`, `create`, `point`, `target` and `rm` refuse one as an unknown flag (exit 2) and send nothing; before, `create -x --target <endpoint>` checked and created the label `-x`.
- **A bare `k2 daemon` prints the daemon's status, as `k2 daemon status` does.** Before, it printed nothing and exited 1.
- **A flag that takes a value, as the last word, is a usage error on `k2 ci signer add` and `k2 zen data restore`.** `k2 ci signer add ... --hello` or `--out` with nothing after it prints the add usage and exits 2; before, it stopped with exit 1 and printed nothing. `k2 zen data restore <widget> ... --rev` (or `--at`, `--snapshot`, `--prefix`, `--except`) with nothing after it says `Error: --rev takes a value` and exits 2; before, it never ended. Neither sends anything.
- **Every other flag that takes a value says so when it is the last word.** About seven hundred value flags across the CLI (`k2 msg ws hi --from`, `k2 talk ws hi --lines`, `k2 thread bob --limit`, `k2 compute run --tag`, and the rest of msg, talk, thread, compute, workspace, agent, vault, app, publish, inbox, heartbeat, mail and the other verbs) stopped with exit 1 and printed nothing, or printed bash's own `$2: unbound variable` line. Each now says `Error: <flag> takes a value` and exits 2. A flag that already checked its value keeps its own line.
- **`-h` or `--help` anywhere on `k2 desktop` prints the desktop help and changes nothing, even after a flag that takes a value.** Before, `k2 desktop open --display --help` opened the desktop and `k2 desktop start --size -h` asked for a start: the flag took `--help` or `-h` as its value. The same held for `--desktop`, `--timeout`, `--open`, `--workspace`, `--since`, `--limit` and `--hide-app`.
- **`k2 daemon status --json` is valid JSON whatever its values hold.** A quote, a backslash or a newline in a value (a home folder in the log path, the port file, the daemon's answer) is escaped; before, it broke the JSON. Plain values print exactly as before.
- **`-h` or `--help` anywhere on `k2 ci signer` prints the ci help and changes nothing.** Before, only the word after `signer` was read, so `k2 ci signer remove <fingerprint> -h` removed the signer, and `finish` and `reveal` sent theirs. No `k2 ci signer` command takes a `--`: one is a usage error that sends nothing.
- **`-h` or `--help` anywhere on `k2 inbox` prints the inbox help and changes nothing.** Before, only `k2 inbox -h` printed it: `k2 inbox delete <id> -h` deleted the item, `archive <id> -h` and `move <id> <folder> -h` sent theirs, and `compose --title <title> -h` composed the item. After `--`, `k2 inbox respond <id> -- --help` still sends the text `--help`, as typed.
- **`k2 reviews` never reads your stdin.** When K2's answer can't be read it prints one error line and exits 1; before, it copied your own input to its output, and at a terminal it waited for you to type.
- **On Linux, `k2 daemon uninstall` stops the daemon before it removes its files, and `k2 daemon start` starts it.** Before, uninstall deleted `daemon.port` and `daemon.token` and left the systemd unit running, so `k2` could no longer reach a daemon that was still up. Now it finds the unit the way `k2 daemon status` does. A user unit is stopped and disabled, and the files go only once `systemctl --user is-active` says it is down; a stop or disable that fails, or a unit still running, removes nothing and says so. A system unit needs root: uninstall prints the two `sudo systemctl` lines to run, then to run it again, exits 1 and removes nothing. `k2 daemon start` looked only for the macOS launch agent; on Linux it now starts a user unit, prints the `sudo systemctl start` line for a system unit, and says to run `k2 daemon install` when there is no unit. macOS is unchanged.
- **`-h` or `--help` anywhere on `k2 daemon` prints help and does nothing.** Before, `k2 daemon survive on -h` and `survive off --help` changed the setting, on macOS `k2 daemon start -h` loaded the launch agent, and `k2 daemon uninstall -h` asked and then uninstalled. Now every `k2 daemon` command but `install` (which has its own help) prints the daemon usage on stdout, exits 0 and makes no service call, request or prompt; `survive` prints its own help. Help needs no connection to K2. `k2 daemon uninstall` takes `--yes` or `-y` anywhere on the line, not only first. And `k2 daemon restart --host` or `--token` with no value after it says `Error: --host takes a value` and exits 2; before, it exited 1 with no message.
- **`k2 daemon log --tail` or `-n` with no number after it says so.** It prints `Error: --tail takes a number` (or `-n`) and exits 2, showing nothing; before, it stopped with a shell error.
- **`k2 update`, `k2 update --app` and `k2 update --list` respect air-gap and need no running daemon.** They only ask GitHub, so with air-gap on they refuse before any request, as `k2 daemon install` does, and on a server with no daemon connection they still show the versions.
- **`k2 update` and `k2 update --list` say so when GitHub can't be reached.** They print one line, `Error: couldn't reach GitHub (...)` with curl's reason, and exit 1; before, they stopped with no message. The request gives up after 30 seconds.
- **`k2 daemon install --version` and the headless installer take the release with or without its v.** `--version v0.46.7` and `--version 0.46.7` install the same release, with `k2 daemon install` and with `install-daemon.sh` (its `--version` or `K2_VERSION`); before, the v form asked for a release that doesn't exist.
- **In an agent's session, k2 setup acts with the agent's own pass.** `k2 setup` and its verbs (`hide`, `show`, `skip`, `kessel`, `dismiss-offer`, `chief-of-staff`) send the session's passport from inside an agent's terminal. In your own terminal they act as you, as before.
- **A locked tool stays locked when flags come before its name, and keeps its session checks.** In an agent's session, `k2 setup --json chief-of-staff` is the same locked tool as `k2 setup chief-of-staff`: it sends the session's passport, and without one it is refused before anything is sent. Tools named by a second word (`k2 agent team`, `k2 setup chief-of-staff`, `k2 desktop env`) now also refuse a stale passport, or one from a shared Codex app-server, with the same clear error as other locked tools.
- **No stray error when TMPDIR can't be written.** With TMPDIR set to a missing or read-only folder, a command no longer prints a file error, and a refusal's closing line ("Ask with: k2 permission request ...") comes last, only when the command was refused, never under a success.
- **`k2 connect status` reads its files as data.** Nothing in the pairing file runs, and the paired subdomain prints exactly as it is saved there.
- **`k2 connect status` keeps a renewed passport.** In a K2 terminal, once its first request picks up the passport K2 renewed for the session, the tunnel status request sends that one too.
- **`k2 connect status` prints `(none)` when nothing is paired**, without the quotes it printed before.
- **`k2 connect status` shows the saved account's own email.** The account file is read field by field, so a token with a line break in it can't put another value in the email's place; `k2 connect login --token` and `k2 connect logout` read it the same way.
- **`k2 connections add` and `k2 connections remove` print their errors on stderr.** Stdout carries only the result line; the exit codes are the same as before.
- **An agent refused for want of its passport is no longer sent to a settings page that doesn't exist.** The refusal, and the SETTINGS part of `k2 study auth`, told the owner to set the tool Open in Settings → CLI Tools. There is no such setting: which tools need the session's passport is fixed, and the daemon decides every request. The refusal now says to run the command from a K2 agent session that carries its passport.
- **`k2 api-key create --hire` keeps its confirm token out of other programs' view.** The token from your confirm now reaches the request on a pipe, never in a helper program's environment, where other programs of the same user could read it. A confirm token is what keeps a person-only step person-only.
- **Mail passwords you type stay out of other programs' view.** The password of `k2 mail link add --pass-stdin`, `k2 hostmail config --relay-pass-stdin` and `k2 hostmail import --pass-stdin`, and the secret of `k2 mail oauth-config set --secret-stdin`, now reach K2's mail helper on a pipe, never in its environment, where other programs of the same user could read them.
- **Login passwords you type stay out of other programs' view.** The password of `k2 users add`, `k2 users set-password`, `k2 users pair-phone` and `k2 connect login` now reaches the request on a pipe, never in a helper program's environment.
- **`k2 clone` keeps the other server's token to itself.** The token for `--host` now reaches only the helper that talks to that server, on a pipe; before, every helper program the command started could see it in its environment.
- **`k2 hostchat open` keeps the one-time owner link out of other programs' view.** The browser opener now gets only the path of a small page in a private folder that only you can read, and that page takes the browser to the link. The page is removed 30 seconds later, and any page an earlier run left behind is removed the next time you run it. `k2 hostchat open --print` is unchanged.
- **`k2 hostchat recording policy` runs again.** It showed and changed nothing: every use was refused as an unknown or unexpected word. It now shows the server's recording policies and, with `set KEY VALUE`, changes them (in person, with a confirm), as its help says. `-h` or `--help` anywhere on a `k2 hostchat recording` line, also before the verb, prints its help and sends nothing, and that help now describes `recording policy`, `app-space recording` and `app-space recording-lock` (it showed only the recorder's part).
- **See and end the owner's host-chat sessions.** `k2 hostchat owner-sessions` lists the sessions the owner's sign-in links opened, and `k2 hostchat owner-sessions end <id>` or `end --all` ends them, with this computer's check. Agents can't use it.
- **App user passwords you type stay out of other programs' view.** The password of `k2 app user add --password-stdin` and `k2 app user password --password-stdin` now reaches the request on a pipe, never in a helper program's environment.
- **A test guest's password you type stays out of other programs' view.** The password of `k2 app user add --test --password-stdin` and `k2 app user password --test --password-stdin` now reaches the request on a pipe, never on a helper program's command line or in its environment.
- **The recovery words you type back stay out of other programs' view.** The three words that `k2 vault recovery show-once` and `k2 vault recovery rotate` ask you to type back now reach the confirm request on a pipe, never on a helper program's command line.
- **`k2 connect login` keeps your tunnel token out of other programs' view.** The subdomain's tunnel token now reaches K2 on a pipe, never in a helper program's environment.
- **`k2 tunnel switch` takes the tunnel token on stdin.** `--token-stdin` reads it from stdin, so it is never on the command line, where other users on the machine can see it. `--token <t>` still works.
- **The sign-in code you paste into `k2 llm tokens add` and `login` stays out of other programs' view.** It now reaches K2 on a pipe, never on a helper program's command line.
- **`k2 fed pair-join`, `pair-finish` and `pair-verify` take the pairing token on stdin.** `--token-stdin` (or `-`) reads it from stdin, so it is never on the command line, where other users on the machine can see it; the token as an argument still works, and each step's next-step line names `--token-stdin`.
- **`k2 read <workspace>@<host>` takes the remote token on stdin.** `--token-stdin` reads it from stdin, so it is never on the command line, where other users on the machine can see it. `--token <tok>` still works.
- **`k2 daemon restart --host` takes the token on stdin.** `--token-stdin` reads it from stdin, so it is never on the command line, where other users on the machine can see it. `--token <token>` and `--token=<token>` still work.
- **`k2 talk <workspace>@<host>` takes the remote token on stdin.** `--token-stdin` reads it from stdin, so it is never on the command line, where other users on the machine can see it. `--token <tok>` still works.
- **`k2 remote-session` takes the owner or grant token on stdin.** Every subcommand that takes a token (`status`, `enable`, `disable`, `grant`, `grants`, `revoke`, `shell`, `write`, `read`) now has `--token-stdin`, which reads it from stdin, so it is never on the command line, where other users on the machine can see it. `--token <tok>` still works, and the help, the next-step lines after `shell` and the docs name `--token-stdin`.
- **`k2 compute node servers add` keeps the pairing code out of other programs' view.** The code now reaches K2 on a pipe, never in a helper program's environment or command line.
- **`k2 compute node servers add` takes the pairing code on stdin with `--code-stdin`.** It reads the code from stdin, so it is never on the command line, where other users on the machine can see it. `--code CODE.FP` and `--code -` still work.
- **`k2 ci signer add` takes the pairing code on stdin with `--code-stdin`.** It reads the code from stdin, so it is never on the command line, which every user on the computer can see. A code given as `<CODE.FP>` still works, with a note on stderr.
- **`k2 compute local enable` takes the enroll code on stdin with `--code-stdin`.** It reads the code from stdin, so it is never on the command line, which every user on the computer can see. `--enroll CODE.FP` and `--code CODE.FP` still work, with a note on stderr.
- **`k2 compute local enable` takes a one-click ticket on stdin with `--ticket-stdin`.** The ticket is never on the command line; `--ticket T` still works, with a note on stderr.
- **`k2 clone` takes the other server's token on stdin with `--token-stdin`.** The token is never on the command line, which every account on the computer can see; `--token T` still works, with a note on stderr.
- **`k2 doc --host` takes the server's token on stdin with `--token-stdin`.** The token is never on the command line, which every account on the computer can see; `--token T` still works, with a note on stderr.
- **`k2 connect login` takes the k2.dev access token on stdin with `--token-stdin`.** The token is never on the command line, which every account on the computer can see; `--token <jwt>` still works, with a note on stderr. The saved account token also reaches K2's helper programs on a pipe, never in their environment.
- **A port outside 1–65535 is refused.** `--host`, `K2_PORT` and the saved port must be a number from 1 to 65535; anything else is a usage error (exit 2) and nothing is sent. Before, on Linux, a port above 65535 wrapped around to a different port.
- **In an agent's session, the workspace commands act with the agent's own pass.** `k2 workspace list`, `create`, `open`, `launch`, `profile` and `update` (and `k2 agent profile` and `k2 agent update`) send the session's passport from inside an agent's terminal. Except for reading its own workspace's profile, these are a person's commands, so K2 refuses an agent there. In your own terminal they act as you, as before.
- **In an agent's session, `k2 send-feedback` acts with the agent's own pass.** Every `k2 send-feedback` command run inside K2 (sending, `list`, `show`, `retry`, `cancel`, and reading or changing `settings`) sends that session's passport. A session with no passport gets one line, exit 3, and sends nothing. In a terminal outside K2 they act as you, as before.
- **In an agent's session, `k2 agent hire` acts with the agent's own pass.** Every request a hire makes from inside K2 sends that session's passport. The hire core takes the name, the default tool and catalog context; project membership, connections and the App handover go as the agent, and `--onboard` is the agent's own message. The steps only a person's routes take (`--mode` other than custom, `--enabled`, `--color`, `--focus-group`, a `--context` path, `--launch` with no `--template`, `--context` with one) are refused before anything is sent, with where a person does them. `--agent` goes as typed (a preset's id, label or command word) and K2's server resolves it. A session with no passport gets one line, exit 3, and sends nothing. In a terminal outside K2 a hire acts as you, as before.
  - In an agent's session, `k2 agent hire` only makes a new workspace, and only inside the hire root (`k2 agent hire-root`). An existing folder or workspace is refused (`owner_only`), and so is a folder elsewhere (`outside_hire_root`); a person hires anywhere, as before.
  - A hire naming a preset that doesn't exist is refused (usage, exit 2) and writes nothing, whoever asks; the message lists the server's presets.
  - In an agent's session, a `k2 agent hire` with a catalog `--context` and no `--agent` finishes and reports what it changed, instead of stopping with a Python error.
- **In an agent's session, `k2 postal` acts with the agent's own pass.** Every `k2 postal` command run inside K2 (an agent's terminal, or a shell tab in K2) sends that session's passport, so K2 answers it as the agent: reads are the same, claim, invite, enable, link-p5 and accept put a card up for a person, and the owner's steps (disable, admins-may-accept, code, owner-link) are refused, with where a person takes them (the workspace's Postal tab or Settings). A session with no passport sends nothing. In a terminal outside K2 they act as you, as before.
- **In an agent's session, `k2 workspace triage` lists only what K2 lets that agent see:** its own workspace's inbox, or a connected workspace's, as `k2 inbox list` does. It sends the session's passport; a session with no passport gets one line and exit 1. In your own terminal it lists the workspace you are in, as before.
- **An agent can read its own workspace's profile.** `k2 workspace profile` (and `k2 agent profile`) works from an agent's terminal for its own workspace, with the answer you get for it. Another workspace's profile is refused (`own_workspace_only`).
- **An agent reads its workspace's profile only from a live session on this computer.** `k2 workspace profile` (and `k2 agent profile`) with an agent's pass that came in through the tunnel, or whose session is no longer running, is refused (403), as K2's other agent commands are. Your own terminal and the owner token work as before.
- **Help and errors point agents at commands they can run.** The glossary, `k2 help-internal`, the retired `k2 agents running|list|status` pointers, the org chart's, the workspace lookup's and the App refusals' not-found hints, and the delegated-work prompt name `k2 connections list` (the workspaces you can reach and this workspace's live sessions) or `k2 organization list` instead of `k2 workspace list`, a person's command. The team skill says a member's profile is changed by a person (`k2 agent update`).
- **`k2 workspace create` and `open` no longer report a success K2 didn't give.** An empty answer, one that isn't JSON or JSON that isn't an object is an error that names the route, with exit 1, instead of a blank success with exit 0 (or a silent exit 1).
- **`k2 workspace launch`, `profile` and `update` report K2's errors as errors.** A refusal or other error goes to stderr with exit 1, or exit 3 and the permission card's closing line (`Ask with: ...`) when K2 sends a card, instead of the error's JSON on stdout with exit 0. An empty or unreadable answer is an error too.
- **The workspace commands say when K2's server doesn't answer.** `k2 workspace list`, `create`, `open`, `launch`, `profile` and `update` print the usual "K2's server didn't answer" line and exit 1 when the server never answers or nothing takes the connection, instead of ending silently with exit 7 or 141.
- **`k2 workspace launch <name>` launches only a folder K2 named.** When K2 can't find the workspace, or answers with no folder, the command says so and exits 1, instead of launching a workspace called "None" or the name as typed.
- **`k2 workspace launch <path>` and `profile <path>` name only that workspace.** Each request carries the one workspace you named, instead of that one and the workspace you are in.
- **`k2 workspace launch` reads its flags before its target.** `k2 workspace launch --json` launches the workspace you are in (the answer is K2's JSON either way) instead of looking for a workspace named "--json". `--no-attach` is refused with exit 2, since launch never attaches a terminal; an unknown flag or a second target is refused with exit 2 too, instead of being dropped.
- **`k2 workspace update` names its usage errors.** `--field` or `--value` with nothing after it says which flag needs a value and exits 2, instead of stopping on "$2: unbound variable"; a missing flag or an unknown word is a usage error with exit 2 too.
- **`k2 workspace list` prints its errors on stderr.** An error from K2 or an answer it can't read no longer lands in the table's output.
- **In an agent's terminal, a refused workspace command says who can do it.** `k2 workspace list`, `create`, `open`, `launch`, `profile` and `update`, and `k2 agent update`, try the session's own K2 socket first, so a refusal names who does it, ends with the permission card's closing line and exits 3. `k2 agent update` now reports K2's errors on stderr with exit 1 or 3, instead of exit 0.
- **`k2 agent update` names its usage errors.** `--name`, `--field` or `--value` with nothing after it says which flag needs a value and exits 2, instead of stopping on "$2: unbound variable"; a missing flag is a usage error with exit 2 too.
- **k2 no longer checks every call for files left from the 0.40.4 rename.** The check ran git on each call from a workspace to see whether the `.k2so/` to `.k2/` rename was still uncommitted, and printed a reminder if it was. Each call from a workspace is quicker, most of all on a Mac.
- **A missing compute job exits the same way whatever your shell exports.** `k2 compute get`, `k2 compute status <job>` and `k2 compute wait` exit 4 when the job doesn't exist, and the other `k2 compute` commands keep their own exit for not found (3 for most). Before, a variable named `_CP_404_EXIT` exported in your shell replaced that code, so with `_CP_404_EXIT=0` a missing job looked like a success. Nothing changes when it isn't set.
- **`k2 compute fetch` gets every file of a job that kept many.** A job with a few hundred artifacts or more stopped partway with "Argument list too long" and fetched nothing more. Every file now arrives, checked against its sha256 as before; the printed lines, `--json` and the exit codes are unchanged.
- **`k2 msg <workspace> --signal` sends its kind, payload and names exactly as given.**
- **`k2 remote logout --host <server>` ends this computer's session on another K2 server.** It sends the token `k2 talk` would use for that server, or one from `--token-stdin`, in a header and never on the command line. After the server answers, the saved copies of that token here go too (`connect-tokens.json` and the keychain); a different saved token stays. A refusal or no answer keeps everything and exits non-zero. It can't revoke an owner token (a restart of that server's daemon does), and the server answers the same whether or not it had the session.
- **New k5 command (Beta): the `k2` and `k5` commands as a Rust program.** Off by default. The owner turns it on in Settings → General → Server → Advanced, and the commands then run the new k5 program instead of the shell script. It answers the commands itself: of the 104 command families `k5 cli status` lists, 96 are its own code, and for the other 8 (`k2 app`, `k2 chat`, `k2 mail`, `k2 hostmail` and the four help commands) it answers each verb itself. A command line it doesn't take goes to the shell script, so it works as before; `k5 cli status` shows who answers each family and verb. With `K2_HOST=https://<name>` and your proxy set, it reaches that daemon through your `http://` proxy in a tunnel, as the shell script does: the token goes only inside the tunnel, a host listed in `no_proxy` is reached directly, and a proxy setting it doesn't read is refused with one line and nothing sent. Where it reaches another K2 server itself (`k2 remote logout`, `k2 connect login`, `k2 connect logout`, `k2 daemon restart --host`), a send that would go through a proxy is handed to the shell script. On macOS and Linux. Not on Windows yet: Windows keeps the shell script. The k5 program comes with the macOS app, and on Linux with the Arch package and `install-daemon.sh`; the Linux app packages (deb, rpm and AppImage) and `k2 daemon install` keep the shell script for now.
- **`k2 doc` sends a value that looks like @int:5 or @text as the text you typed, and never sends an empty change.**
- **Duration options such as --for, --cooldown and --timeout take digits with a unit**; anything else is refused before a request is sent, and a leading zero now counts as decimal.
- **`k2 done` escapes the agent name.** A name with `#`, `&`, `=`, `%`, a space or `+` in it (from `--agent` or `K2_AGENT_NAME`) no longer marks the wrong agent done, drops `--blocked`, or adds a parameter of its own: K2 gets the whole name as typed.
- **A K2 Connect or remote-server token never goes over plain http to another computer.** A `K2_CONNECT_BASE` with no `https://` in front (say `cp.example.com`) is refused with exit 2 and nothing sent; before, the tunnel token could go out unencrypted. `k2 talk <ws>@<host>`, `k2 read`, `k2 remote-session`, `k2 doc --host` and `k2 daemon restart --host` refuse plain `http://` to anything but this computer (127.0.0.1, `[::1]` or `localhost`, as written) the same way. Requests to this computer never go through a proxy, K2 Connect's included.
- **`k2 daemon restart --host` with no `https://` in front is now refused.** A bare name such as `k2.example.com` went over plain http with the owner token; write `https://k2.example.com`, or `http://127.0.0.1:<port>` for this computer.
- **A remote host given as `HTTPS://` in capitals now works** in `k2 talk <ws>@<host>`, `k2 read`, `k2 remote-session` and `k2 doc --host`; before, it was taken as a name.
- **A K2 daemon on another computer over plain http now says so.** With `K2_HOST` set to a name or address that isn't this computer, the owner token crosses the network unencrypted. It still works, and each command that talks to that daemon prints one line first: `warning: k2 is sending this server's owner token to <host> over plain http, unencrypted. That's fine on a private network such as a tailnet; elsewhere use https.` We recommend a tailnet (a Tailscale address or `*.ts.net` name prints no warning) or https: `K2_HOST=https://<name>` reaches a daemon behind K2's TLS or K2 Connect. `K2_PLAIN_HTTP_OK=1` silences the line. A password or key never goes there, whether it comes from a flag, a prompt or a pipe: `k2 users add`, `k2 vault set`, `k2 llm tokens add-key`, a site PIN and the other commands that send one to that daemon refuse with exit 2 before they ask or read anything. Prompts whose secret goes only to this computer's vault socket, such as the vault password of a confirm, `k2 vault confirm-password set` and `k2 vault restore`, still ask: nothing of theirs travels over http.
- **`k2 compute fetch` never writes through a link inside `--out`.** A link on an artifact's path is refused (`artifact_path_unsafe`, exit 3).
- **`k2 ci evidence` and `k2 ci provenance` write only inside `--out`.** A name in the answer that is absolute, has a `..` part, or goes through a link is refused (`ci_name_unsafe`, exit 3), and nothing is written.
- **`k2 workspace remove --apps handover:<workspace>` says when the handover waits for the owner.** When the owner must approve the handover first, the command prints the server's note on the waiting approval and that the workspace is not removed yet: it keeps its Apps until the owner approves, and you run the same command again after that. It exits 2 (held), as `k2 app release` does. The owner at a terminal outside K2 approves each card there and the removal goes on. Before, it printed `{"error": "error", "hint": "None"}` and exited 3.
- **`k2 workspace remove --apps` refusals point at the fix**, as `k2 app release` refusals do: when the release of the workspace's Apps is refused, the refusal line also carries `next` and `explain`, followed by a `fix:` line. Exit codes are unchanged.
- **`k2 heartbeat wakeup <name> --edit` works with no `EDITOR` set.** When the wakeup file didn't exist yet, it stopped on "EDITOR: unbound variable" before opening anything. It now opens vi, as it already did when the file existed, and its note names vi.
- **`k2` follows no redirect from a K2 daemon.** A daemon that answers with a 3xx is refused with one line naming where it pointed, and nothing is sent there; your token or password never goes to the new place. If your `K2_HOST` redirects (for example http to https), set it to the final address.
- **`k2 clone` refuses an address with a name before an `@`** (for example `https://name@host`), on any scheme, before anything is sent. The other server's token still goes over https only, except to a Tailscale address written as one (`100.x` in 100.64.0.0/10, or `fd7a:115c:a1e0::/48`), which may take it over plain http because the tailnet is encrypted; a `*.ts.net` name still needs https, and a password always does.
- **`k2 update`, `k2 daemon install` and the install script (`install-daemon.sh`) follow GitHub's own redirects, and only those.** After a repository move GitHub answers the old address with a redirect to the new one; `k2 update` (and `--app`, `--list`) did not follow it and printed `Latest:  unknown`. Now all three follow a redirect to GitHub's own hosts (api.github.com, github.com, objects.githubusercontent.com, release-assets.githubusercontent.com), over https only, at most 5 in a row. A redirect to any other host, to plain http, or a sixth one is refused with one line, exit 1, and nothing is sent there. These requests carry no token. A `--manifest-url` (or the install script's `K2_MANIFEST_URL`) off GitHub is fetched as before. The server provisioning script (`provision-k2-server.sh`) fetches everything it takes from GitHub the same way (`install-daemon.sh`, the latest release's version, the k2 CLI, frpc, and an older daemon's mail and Postgres helpers), and also follows raw.githubusercontent.com, where a renamed repository's raw files move.
- **`k2 connect login` says the tunnel is live only when K2 started it.** When K2's daemon gave no answer to the tunnel start (it refused the connection, closed it without a reply or sent an empty one), or answered with something that isn't a JSON object, the command printed `✓ live at https://<name>.k2.dev` and exited 0. It now prints one error line, `Error starting tunnel: no answer from the K2 daemon on /cli/tunnel/start; check with: k2 connect status` for no answer, and exits 1. An error answer and one that isn't JSON already ended with exit 1, and still do.
- **A reply draft can go to someone else.** `k2 mail draft <message-id>` takes `--to <address>` to change who the reply goes to; the thread stays the same, and `--cc` and `--bcc` work as before.
- **A reply draft to your own sent message goes to that message's recipients.** It goes to the message's To (and its Cc with `--reply-all`), not back to you.
- **A draft can hold up to 500 Bcc addresses.** Sending still allows 10 recipients in all.
- **`k2 mail draft delete <draft-id>` removes a draft your agent saved.** A linked IMAP inbox's draft moves to Trash. A draft your agent didn't save is refused (`not_your_draft`).
- **Draft saves take `--idempotency-key`.** A slow save can be retried safely: the same key returns the draft already saved, never a second copy.
- **`k2 mail link relink <address>` signs an inbox in again in place, keeping its access.** It's a person's step: it opens the Google or Microsoft sign-in. `k2 mail link list` shows when an inbox needs it: `needs re-link`, `mail access not granted`, or `throttled (wait)`.
- **Each linked inbox allows at most 4 mail sessions at once.** A busy inbox answers `inbox_busy` (exit 2): retry a little later. When the provider throttles an account, K2 pauses its logins and answers `inbox_throttled` (exit 3): wait, don't re-link.
- **`k2 app access <workspace>` checks every value before it changes anything.** Before, `k2 app access <workspace> --build on --users maybe` turned "Build and run Apps" on and only then stopped on `--users` with a usage error. Now a `--build`, `--manage` or `--users` value other than `on` or `off`, or a bad `--core`, is a usage error (exit 2) and nothing is sent.
- **`k2 app data get`'s own error lines are valid JSON whatever the path.** When the file changes while it is read (`data_changed`) or the `--to` file can't be written (`local_write`), the line on stderr now escapes a `"` or `\` in the App path or the `--to` path; before, such a path broke the JSON.
- **`k2 app key` with no sub-verb, or one it doesn't know, prints its usage line.** It prints `usage: k2 app key mint|revoke|list … (k2 app key --help)` on stderr and exits 2; before, it printed the whole App cross-over page there. `-h` or `--help` anywhere on `k2 app key` prints that page on stdout, exits 0 and sends nothing; before, it printed the whole `k2 app` page on stderr.
- **`k2 app key revoke` takes one key id and `--json`.** Before, it took the next word as the id whatever it was, so `k2 app key revoke --json <id>` tried to revoke a key named `--json`, and it never printed JSON. Now the id can't start with `-` (a usage error, exit 2, nothing sent), `--json` anywhere prints the answer as JSON, and `-h` anywhere prints the help and revokes nothing.
- **`-h` or `--help` anywhere on `k2 app label` prints the page that describes it** (the App cross-over page) on stdout, exits 0 and sends nothing. Before, it printed the whole `k2 app` page on stderr.
- **`k2 app data put -h` prints the `k2 app data` help**, as `k2 app data get -h` and the other data verbs do. Before, it printed the App cross-over page.
- **`k2 app domain` alone prints its usage line on stderr**, as an unknown verb does, and exits 2. Before, it printed the whole domain page on stdout and still exited 2. `k2 app domain -h` and `--help` print the page on stdout and exit 0, as before.
- **`k2 mail draft delete --help` prints its own page.** It shows the delete usage, its `--json` fields and the not_your_draft refusal, on stdout with exit 0, and sends nothing. Before, it printed the whole `k2 mail draft` page.
- **`k2 mail link list` names a sign-in fix only for an account that needs one.** A linked account whose row carries no status no longer gets the line "the provider refused the sign-in"; an account marked "needs re-link" still does.
- **A `k2 mail link relink` or `upgrade` that runs out of time names the right command to run again.** The hint says `k2 mail link relink <address>` for a relink and `k2 mail link upgrade <address> --features <f>` for an upgrade; before, both said `k2 mail link add --provider …`, which starts a new link.
- **A value flag on `k2 app data put` never takes `-h` or `--help` as its value.** Before, `k2 app data put <app> <path> --to -h` sent the copy with `-h` as the folder. Now `-h` or `--help` anywhere prints the `k2 app data` help on stdout, exits 0 and sends nothing.
- **A value flag on `k2 app key mint` never takes `-h` or `--help` as its value.** Before, `k2 app key mint <app> --scopes users --label -h` asked for a key labelled `-h`. Now `-h` or `--help` anywhere prints the help on stdout, exits 0 and sends nothing.
- **`-h` or `--help` anywhere on `k2 app access` prints the page that describes it** (the App cross-over page) on stdout, exits 0 and sends nothing, even right after a flag that takes a value, as in `k2 app access <workspace> --build -h`. Before, it printed the whole `k2 app` page on stderr.
- **`k2 api off` says so when the API stays on.** If an environment setting forces the API on, it now explains that and exits 1 instead of reporting off.
- **`-h` or `--help` anywhere on `k2 agent team`, `k2 agent instances` and `k2 agent hire-root` prints their help and changes nothing.** Before, `k2 agent team unlink --help` sent an unlink for a link named `--help`, `k2 agent hire-root set --help` (or `set <dir> --help`) set the hire root, and `k2 agent instances show --help` asked K2 for an instance named `--help`. Now each of their commands prints the hire help on stdout, exits 0 and sends nothing when `-h` or `--help` is anywhere in it, even right after a flag that takes a value.
- **`-h` or `--help` anywhere on `k2 agent update`, `k2 agent complete` and `k2 agent profile` prints the agent help and does nothing else.** Before, `k2 agent update <agent> --field <f> --value <v> --help` ran the update, `k2 agent complete --agent <name> --file <file> -h` ran the complete, a flag that takes a value took `-h` as its value, and `k2 agent profile --help` asked K2 for the profile of `--help`. Now each prints the `k2 agent` help on stdout, exits 0 and sends nothing.
- **`k2 publish status` exits 0 when your K2 Connect account lists no address for this computer.** It printed its two lines ("Not connected …", or "Connected: <address>" with an unknown plan), then a Python error, and exited 1.
- **`k2 clone` warns about plain http only when it is plain http.** With `K2_HOST` set to an `https://` address it said it was sending this server's owner token over plain http; now it warns only for an `http` address that isn't this computer or a Tailscale address, as before.
- **The plain-http warning names the command when `k5` runs a command through the shell CLI.** It said `warning: 4 is sending this server's owner token …` there (and `K2 is sending …` from `k2 clone`); it now says `k2`, as it does when you run `k2` yourself.
- **`k2 terminal spawn --sandbox` refuses where this computer can't sandbox.** Before, it started the session unsandboxed.
- **`-h` or `--help` anywhere on `k2 onboarding` prints the onboarding help and sends nothing.** Before, `k2 onboarding adopt --help` sent an adopt for a file named `--help`, and `scan`, `defer`, `start-fresh`, `later` and `fresh` handed the flag to the shell's `cd`: an error from `cd`, or the request sent with `cd`'s own help text as the folder. `k2 onboarding --help` was a usage error. The new page lists the four verbs; help needs no connection to K2.
- **`-h` or `--help` anywhere on `k2 migrate status`, `export-secrets` and `import-secrets` prints the migrate help and sends nothing.** Before, `k2 migrate status --help` asked K2 for the status, and a flag that takes a value took the help word as it: `k2 migrate export-secrets --to -h --out <file>` sent the export with `-h` as the move key. `k2 migrate approve -h` keeps its own line, and an unknown verb is still a usage error.
- **`k2 reserve --help` and `k2 release --help` print a short page.** Both commands are retiring, and `--help` or `-h` anywhere was a usage error ("'--help' is not a path", exit 2). Now it prints what the command does and that a later release removes it, exits 0 and sends nothing, with no connection to K2 needed.
- **`-h` or `--help` anywhere on `k2 read` prints the read help and reads nothing.** Before, `k2 read --help` asked K2 for the terminal of a workspace named `--help`, and `--lines`, `--agent`, `--session` and `--token` took the help word as their value. Help needs no connection to K2.
- **`k2 reviews --help` prints a help page and asks nothing.** Before, `k2 reviews` read no words, so `--help` or `-h` asked K2 for the review list. The page says what the list shows and points to `k2 review --help`; it needs no connection to K2.
- **`k2 trust-folders --help` prints a help page and changes nothing.** Before, `k2 trust-folders` read no words, so `--help` or `-h` told the coding tools again to trust every workspace folder. It needs no connection to K2.
- **`k2 glossary --help` prints a help page and asks nothing.** Before, it asked K2 for the definition of a term named `--help`. It needs no connection to K2.
- **`-h` or `--help` anywhere on `k2 setup` prints the setup help and changes nothing.** Before, `k2 setup skip --help` skipped a setup step named `--help`, and a flag that takes a value (`--name`, `--tool`, `--about`, `--handle`, `--focus-group`, `--attach`) took the help word as its value: `k2 setup kessel --name -h` asked K2 to set up Kessel named `-h`.
- **`-h` or `--help` anywhere on `k2 sessions live`, `archives`, `compact` and `set-label` prints the sessions help and does nothing else.** Before, `k2 sessions live --help` asked K2 for the live sessions of a workspace named `--help`, `k2 sessions set-label <id> --help` set the label to `--help`, `k2 sessions compact --help` looked for a session named `--help`, and `k2 sessions archives --help` listed the archives. `k2 sessions --help` needs no connection to K2 now either.
- **`-h` or `--help` anywhere on `k2 notifications` prints the notifications help and changes nothing.** Before, only a first word of `-h` or `--help` (or one right after `email` or `email address`) printed it: `k2 notifications email sender resume --help` resumed a sender named `--help`, `k2 notifications email relay rm --help` removed a relay of that name, `k2 notifications email system-sender set|clear|test --help` set, cleared or tested the system sender, `k2 notifications email status --help` asked for the status, and a flag that takes a value took the help word. Help needs no connection to K2.
- **`-h` or `--help` anywhere on `k2 notify` prints the notify help and sends nothing.** Before, `k2 notify email mute --help` muted email notices from a workspace named `--help` (and `unmute` unmuted it), and `--subject` and `--text` took the help word as their value. Help needs no connection to K2.
- **`k2 mail create --help` prints the help of `k2 hostmail create`**, where the verb moved, with exit 0. Before, it printed the "moved to `k2 hostmail create`" error (exit 2). `k2 mail create` without help, and the other verbs that moved to `k2 hostmail`, still print that error.
- **`k2 terminal read --lines` is capped at 5,000 lines (a terminal's whole scrollback), or 10,000 for an older sub-terminal.** A larger number returns the last 5,000 (or 10,000) lines, with a note on stderr saying so. `k2 read --lines` has the same 5,000 cap.

### Desktop app
- **Terminal tabs give their graphics memory back when you leave them.** A terminal tab you switched away from, a tab under Settings and a tab you closed each kept its WebGL drawing surface (a full-size picture of the pane) until the app happened to clean up, one per tab ever shown; font and zoom changes left old glyph pages behind the same way. Over a long day this piled up in the app's graphics process and pushed the Mac into swap. Now a hidden or closed tab holds none of it, and the visible tab holds one surface and one glyph page; coming back to a tab redraws it at once, as before.
- **A terminal drawn without WebGL frees each line's picture as it scrolls away.** Lines with box drawing or block characters (the borders of agent CLIs and other full-screen tools) are drawn as small pictures, and each one stayed in graphics memory after its line scrolled off until the app happened to clean up. On a busy terminal that was a steady climb. They are now freed as the line leaves.
- **A hidden Mobile or Desktop tab lets go of its video decoder.** When the tab hides its stream stops, but the decoder behind it (and the frames it keeps) stayed open until the tab was shown again or closed. It now closes when the stream stops; the last picture stays in the tab, and showing it again starts the stream as before.
- **On macOS, web pages in a browser tab sit beneath K2's menus, toasts and popovers, so they no longer interrupt clicking, scrolling or hovering on the page.** Dialogs still pause the page. To switch it off, turn off "Keep web pages live under K2's menus" in Settings → General → This computer.

### Settings
- **Changes to the Send feedback settings are recorded.** When the owner or an admin turns "Allow sending feedback to K2", "Agents may send feedback to K2" or "Agents may include K2 details" on or off (Settings → General → Send feedback), Settings → Logs → Access Audit records who changed which one, from what to what. A change that leaves a setting as it was, or a refused attempt, records nothing.
- **Changes to who may report are recorded.** Settings → Logs → Access Audit records who answered the agent question, and who changed which switch or part, from what to what. Only the owner or an admin can change them; a Voice & Chat login or an agent can't.
- **Members can use terminal sessions.** A Member login can open and use terminal sessions, and they run as the server's user, so a Member with a terminal can do anything the owner can, whatever their role says. Give Member only to people you'd trust as an owner.

### Agents
- **Right-clicking an agent puts Workspace settings first.**
- **Agents can use their everyday commands with their own pass.** K2's server now takes an agent's session passport, not only the owner token, on the commands agents are meant to run: `k2 done`, `k2 commit`, `k2 review`, `k2 reviews`, `k2 agent complete`, `k2 agent conf` and `k2 agent list`, `k2 agent context list|show|catalog`, `k2 preset list`, `k2 activity`, `k2 tickets list|show`, `k2 wiki status|index|note`, `k2 skills list|profile|remove|regenerate`, workspace name lookups, and the Zen reads `k2 zen validate`, `status`, `doctor`, the Garden, theme and widget lists, a widget and its errors. Each answers for the agent's own workspace only: naming another workspace is refused (`own_workspace_only`), and a lookup of another workspace by name (`k2 agent conf`, name resolution, `k2 agent list`) reaches only the workspaces it is connected to. Merging the agent's own work is a person's step: `k2 commit --merge`, and `k2 review approve` of the agent's own branch (or one whose author can't be told), are refused with a permission card a person can allow; approving another agent's branch in its workspace stays the agent's. A plain `k2 commit` from an agent's pass is a person's step too, because it starts your default agent preset with the agent's message as its prompt: it is refused with its own permission card, and once a person allows it, the commit runs as before. `k2 done` and `k2 agent complete` from an agent's pass record the agent's own name (another name is refused), and a review it makes records it as the reviewer, in the activity feed and in the feedback file `k2 review reject` and `k2 review feedback` leave in the other agent's inbox. The pass is taken only on this computer, never through the tunnel. Owner-only commands, and `k2 skills create` (it writes the workspace's own agent folder), still refuse an agent's pass, and the owner token works as before.
- **An agent's tickets commands use its own pass.** In an agent's session, `k2 tickets ask`, `list`, `show`, `comment`, `resolve`, `assign` and `settings` now send the session passport, and K2's server takes it as that agent: it asks in its own workspace and lists, shows, comments on, resolves and assigns its own workspace's tickets only (another workspace's ticket answers as an unknown id). Its comments are always its own words, never a person's answer. It reads the ticket rules but can't change them, and dismissing, planning or reopening a ticket stays a person's step. A session with no passport is refused with one line (exit 3) and nothing is sent.
- **Agents in API cells and sandboxed sessions get a clear refusal on tickets.** `k2 tickets` there now sends the session's own pass, which K2's server takes only from a session that runs on this computer and isn't sandboxed, so these agents get a plain refusal.
- **Agents report K2 problems on their own only if you say yes, and only what you allow.** A person on the server (the owner or an admin) chooses, with `k2 send-feedback settings` or `k2 setup agent-reports`, whether agents may report problems with the K2 command line to Alakazam Labs by themselves, whether they may also report anything else about K2, and which parts of the K2 details they may attach: computer size and free space, the names of settings that are on and counts, which AI tools are installed, failure-looking lines from the last 24 hours, and the end of K2's log. Each part is its own choice and every one is off until you pick it; the versions always go. Reports stay private: only Alakazam Labs reads them, never the public, and you see each one in the Sent tab exactly as it was sent.
- **This is a change for servers that already run K2: agents stop sending feedback until you answer.** Until now agents could send feedback to K2 unless you turned it off. From this update, a server where nobody has answered the new question treats every agent switch as off, whatever it said before, until the owner or an admin answers with `k2 setup agent-reports` (or `k2 send-feedback settings`). Your own feedback (the button next to Help) works as before.
- **Agents read how to report only while it's on.** While you allow it, each agent's AGENTS.md has a short "Reporting K2 problems" section that says exactly what is allowed: CLI problems, anything else if you allowed that too, and what may be attached. Turn it off and the section goes.
- **An agent's report says what it is about.** It is either a CLI problem, with the command the agent ran, or something else about K2. A report about anything else is refused when you allowed only CLI problems, and every agent report reaches Alakazam Labs tagged with what it is about.
- **The command line has the same choices.** `k2 send-feedback settings --agents off|cli|all` (`on` still means `cli`) and `--attach` with the parts joined by commas, `none` or `all` set what agents may report and attach, and `k2 setup agent-reports` takes the same two flags; with no flags they show what is set, who answered and when, or "not asked yet". An agent's report takes `--scope cli --command "<the command it ran>"` or `--scope platform`, and `k2 send-feedback list` and `show` print a report's scope. While agents may not report, an agent's `k2 help` doesn't list `k2 send-feedback`, and `k2 study send-feedback` is one line that says it's off and where a person turns it on. A server not yet on this update takes only `--agents on|off` and says so for the rest.
- **A heartbeat pauses while its LLM is out of usage, and starts again after.** It no longer turns itself off when the login runs out; it waits until the limit resets.
- **K2 shows "Sandboxed" only when a sandbox is in force.**
- **Agents are told to use K2's reminders and schedules, not their own.** Each agent's AGENTS.md and its k2-cli skill now say: `k2 remind "…" --at 15:00` for once, `k2 heartbeat schedule add` for a repeat, and never the AI tool's own scheduler (cron jobs, /loop, timers), which ends with the session and you can't see. The skill opens with a short table of which command to use when you ask for a reminder, a schedule, a secret, a decision, a file sent to another agent, or a message. `k2 remind` is in the top-level `k2 --help`, and `k2 study heartbeats` (or `k2 study reminders`) says the same.

### Language models
- **Antigravity is a built-in agent, beside Gemini.** The new Antigravity preset starts Google's `agy` terminal app (`agy --dangerously-skip-permissions`), which you sign in to with your own Google account; the old Gemini CLI that the Gemini preset starts now takes API keys only, and the Gemini preset stays for them. New servers and servers that update both get it, right after Gemini; a preset you added for `agy` yourself, and every preset you changed, stays as it is. Tested in this release: K2 installs `agy` for you on macOS and Linux, Chat history lists Antigravity conversations and resumes them with `agy --conversation <id>`, and K2's folder check covers it like any agent. Moving a pinned chat to Antigravity is refused for now. The first time `agy` runs in a folder it may ask whether you trust that folder; K2 doesn't answer that for it yet.
- **Opt-in auto-rotate for LLM subscriptions (off by default).** When it's on for a tool, K2 switches to the next signed-in subscription by itself once the one in use reaches 99% of its limit, skipping any that are at their own limit, failing their usage check, or set for a workspace or chat, and waiting 10 minutes before another automatic switch. Switching accounts automatically at the limit may go against your provider's terms, so it's each person's own decision: an Admin or the Owner turns it on per tool, with their own confirm, in Settings → Language Models → Subs / Tokens or with `k2 llm tokens auto-next <tool> on`. Agents can't turn it on or off.
- **An agent whose LLM login runs out says so on its Thread.** When a Claude or Codex login hits its limit (or an API key runs out of credit), K2 posts one line on that agent's Thread with when it resets, and "Switched to <login>" when auto-rotate moved on, or a one-tap Switch / Add a login card when another login has room. An API key that is only throttled gets no notice.
- **An LLM login whose access token has expired says so, and that nothing needs doing.** `k2 llm tokens list` shows `access_expired` (and `status` an `access` line), and Settings → Language Models → Subs / Tokens shows "Access token expired", with when it expired and who renews it. Such a token is still signed in: the server default, or a token a running chat uses, is renewed by its CLI the next time it runs, and an idle token by K2 within 30 minutes. K2 still never refreshes the server default itself, since that would sign out a CLI using it. A token whose sign-in has ended still shows as signed out with the reason. The list's JSON has `access` (`fine`, `expired` or `signed_out`) and `accessNote`, never a token.
- **An agent can ask a person to recheck the LLM tokens.** `k2 llm tokens refresh` is still for people only, but when an agent runs it the refusal says when nothing needs doing and, with permission cards on, ends with `k2 permission request llm.tokens-refresh …`. An owner or admin allows it from a card on the agent's Thread, and the agent is told each token's state. Nothing is signed in, switched or shown.

### Apps
- **A question card can carry data for the App that reads it.** `k2 thread ask --meta key=value` (or `--meta-json`) attaches up to 32 small values; Apps see them on the answer. Not for secrets: anyone who can see the card sees them.
- **Hide paths from an App role.** Beside the folders a role may reach, an App's agent (or you) can now list paths its people never see: `k2 app role paths <role> <room> --hide .k2,.env,secrets/`. A hidden path is left out of every file listing, even with hidden files shown, never shows in live file changes, and every read answers as if it weren't there, inside a permitted folder too. Nothing is hidden until you set it; `--unhide` and `--no-hide` take entries off. An agent's `.k2` folder holds its inbox and archived sessions, so hide it from roles that shouldn't read them.
- **A rollback leaves one live deploy.** After `k2 app rollback`, history shows exactly one deploy as live, the rollback's own, with its port (the answer said "live on port None"); the deploy you went back from is marked rolled back but is not an error, so `k2 app errors` no longer lists it.
- **Uninstalling an App clears its request log.** `k2 app requests` for an App you install again under the same id starts empty instead of showing the old install's requests.
- **`k2 app init --template node-api` makes a server that passes the health check.** It listens on the `$HOST` K2 gives (inside the App's wall that is every address, where a server bound to 127.0.0.1 never answers), asks for no App rights it doesn't use, and its next steps install the App first, with a public URL (`k2 app expose --tunnel`) as a separate step.
- **`k2 study app-deploys` gives the real default memory limit.** A new App gets 512 MiB (`memory.max`) unless the install names one; the page said there was no limit by default.
- **Who can turn on the sign-in door is now spelled out.** `k2 app auth door on <app>` turns on that App's door: you, an Admin, or the App's own agent with "Build and run Apps" can do this. `k2 app auth door on`, with no App, is the server's switch for every App, and only you can use it. When an agent tries the server's switch, the refusal shows it the command for its own App.
- **A temporary password's sign-in answer points at what works.** When someone else set a person's password, the answer's `changePath` is now `/cli/skin/password/reset`, the route your form posts `{token, password}` to (it named the set-password page, which refuses a post). `changeUrl` is left out for an App with no URL of its own, instead of pointing at the server's own address.
- **`k2 capabilities` says static Apps and the update feed are here.** The `engine.static` and `updates` rows used to say "not built" on every server, though both shipped in 0.46.7; they now say yes while Apps are on, and name the Apps switch when they're off. `k2 app status` shows an App's update feed too: its key, its channels and the version each points at.
- **Move a `--skin` site onto an App without a gap.** `k2 app label take <app> <site>` now takes a `--skin` site's hostname too. It first gives the site's guests the same access on the App: their rooms, their roles (a role made for the site is copied for the App) and whether they're on or off. Then it moves the hostname in the same call, so there's no gap and nobody has to be granted again. Guests sign in once more with the same username and password. `k2 app label return` serves the site again, unchanged, and `k2 app move-plan <site>` lists the steps. An agent without "Let this agent manage its Apps' users" gets one card for the owner that names the guests.
- **"Get this server ready for Apps", one click for the owner.** On a server you installed or upgraded yourself, K2 offers its owner a card when the server isn't ready for Apps yet: after an update, when a paid plan starts, or when you open Settings → Cores → Apps. Get ready installs Podman and system packages and sets up the App user and firewall through K2's root helper, shows its progress and says at the end whether the server is ready (and which checks still need work if not). Nothing runs until you click, and each reason is offered once; Not now puts it away. You can run the same thing any time from Settings → Cores → Apps → This server (Get ready) or with `k2 app box prepare`. Only the server's owner sees the card.
- **No surprise restarts.** When the setup needs one short K2 restart (so agent sessions get their own memory budget), the card asks: Restart now, or Tonight at 3 am in your own time zone. It says first whether anyone would be signed out: "Nobody is connected to your Apps right now" or how many guests are.
- **`k2 app sessions --live`** (the owner): how many guests are connected to each App right now and how many are signed in. Counts only, never names. `--count` prints one line.
- **`k2 app box auto-prepare on|off|status`** (the owner): keep this server set up for Apps after every update from a terminal or a script. It was only in the app's Settings before. Turning it on or off is recorded in the Apps audit.
- **`k2 app doctor` names what blocks it.** Its JSON now lists the checks that keep a server from being ready (`blocking`), and `k2 app box prepare` says when a restart is still needed.
- **An agent's held App request now comes to you as a card.** It goes to the owners and admins, or to the person named with --assign, and Deny on the card denies the request.
- **An agent's App request list shows only its own workspace's requests.**
- **An agent's test login can test the other rooms its role names, on your yes.** A login an agent makes signs in only to the agent's own room until its person chooses their own password, and a `--test` login has no person, so its role's other rooms answered `skin_room`. Now `k2 app user rooms-ok <app> <test-login>` puts a card on the agent's Thread (and your phone) naming the login, its role and those rooms; `--assign <login>` sends it to one owner or admin. Allow lets exactly those rooms in for that login and that role, with what the role gives there but never a right only a person may have, until the test login ends; it's in the Apps audit and the Access Audit. A new role or another room needs a new card, and a card whose login or role changed since the ask applies nothing. From your own terminal, the same command opens them at once. Any other login an agent made keeps the rule. The add's answer ends with that Ask with: line when the role names other rooms.

### Servers
- **New servers come up ready for Apps.** The server setup script now gives agent sessions their own memory budget, sized by the server's memory (about 1/16 of it: 2 GB on 32 GB or less, 4 GB on 64 GB, 8 GB on 128 GB and up), restarts K2 once during setup while nobody is signed in yet, turns on automatic setup after updates, and stops with the failing checks named if `k2 app doctor` isn't ready at the end. `--allow-not-ready` (or `K2_ALLOW_NOT_READY=1`) is for a server that deliberately won't run Apps.
- **Messages and files from paired servers are checked more strictly.** A sender's name, a file's name and its title must be in plain form, or K2 refuses them.
- **The off-box backup alarm counts K2 backups (restic).** When this server's own backups copy chat's backups off the box, the alarm no longer says nothing is copied; it warns when the newest copy is over 36 hours old.
- **Signing out of a connected server sends its token in a request header, not in the address.**
- **A new Dedicated server starts with the sandbox API families off.** Turn them on by provisioning with `K2_BOOTSTRAP_SANDBOX_API=1`.
- **An API key reaches only its own sessions.** A key can write only into sessions its own principal opened, never a workspace's main agent terminal, and the session lists show only those.
- **The server status page shows restart details only to the owner and Admins.**
- **Programs the daemon starts now run in their own session.**
- Using a terminal (reading or writing) checks the caller's access on every form of the request.
- A revision given to K2's git routes can't be a commit-message search (`:/text`).

### Databases
- **Turn WAL archiving on or off on a named cluster you already have.** `k2 db cluster archive <name> on|off` sets the same archiving `k2 db cluster create --wal-archive` sets at creation, then restarts that cluster if it is running. Off stops archiving but keeps the spool and every WAL file already in it for your backup to ship. The owner runs it, or an agent with "Let this agent manage Postgres versions" on its own workspace's cluster; it needs the root helper from this release (`k2 root-helper update`).
- **`k2 db clusters --health --json` shows each cluster's current WAL position.** The archiver block now has `currentLsn` (for example `0/1A2B3C4D`) next to its four counters; it is null when the cluster isn't running.

### Permission cards
- **Confirm a vault step from your phone.** When you run `k2 vault grant`, `reveal` or another vault step that asks "Approve on this Mac" and nobody is at the Mac (over SSH, or you're away), the same confirm goes to your phone as a card: at once over SSH, otherwise when nobody answers the Mac. Confirm it there with your login's password; whichever answers first wins. A Linux server with no vault password confirms this way too.
- **Agents can work with focus groups from the command line.** `k2 focus-group` lists the sidebar's focus groups, and `create`, `rename`, `add <group> <workspace>` and `remove` change them; `k2 agent set <workspace> --focus-group <group>|none` sets one workspace's group, and `k2 workspace list --json` names each workspace's group (`focusGroup`). Listing is open to agents. A change is a person's: an agent is refused, and the refusal ends with the card to ask with (`focus-groups.create`, `focus-groups.rename`, `focus-groups.assign`). The owner or an admin taps Allow and K2 makes that one change.
- **Agents can ask on a card about recording.** An agent asks on a card to set who may start recordings in the voice rooms (`voice.recording-start-level`) and whether direct-message calls can be recorded (`voice.recording-dm`). Trying either directly is refused with `recording_level_needs_owner`, and the refusal ends with the card to ask with. The owner or an admin taps Allow and K2 makes that one change.
- **Choose who an agent's card asks.** An agent can name who it asks: `k2 permission request … --to <login>[,<login>…]` (owners or admins who can answer it, or `owner`). Only those people get the card's Allow and Deny, the push, the Tickets item and the row in Waiting on you; a name K2 doesn't know, or someone who can't answer that card, is refused and nothing is sent. The owner can also choose who agents' cards go to when an agent names no one: Settings → Access → Permission Cards → Who agents ask, `k2 permission approvers`, or a card an agent puts up for it. Left as it is, every owner or admin who can answer is asked, as before.
- **An App's agent can move one of its App's logins to another role without signing the person out.** With "Let this agent manage its Apps' users" on, `k2 app grant role <grant-id> --role <role>` works for a login of the agent's own App; without it, the refusal ends with the line to ask for that switch. An agent can also ask for one move on a card (`app.login-grant op=role`); the person stays signed in either way.
- **A refused `k2 msg` ends with the right line.** When K2 refuses a message to an agent that isn't one of your connections, the error now ends with "Ask with: k2 permission request connections.add …", not "It can't be requested." `--inbox-wake` and `--inbox-silent` sends, `k2 fed send` and `k2 push` end their refusals the same way.
- **`--assign` names who a card goes to.** It works on `k2 app` commands, `k2 publish run`, and the same as `--to` on `k2 permission request`; an unknown or ineligible name is refused (unknown_approver, approver_not_eligible) and nothing is filed.
- **One card lets several agents accept another agent's vault sends.** `vault.accept-from` asks once for every receiver on this server. They can receive, never send, and a same-server send to a receiver that accepts from the sender no longer needs a connection.
- **Choosing Always for an incoming secret takes an Owner or Admin login;** a one-time Accept works as before.
- **Adding an accept-from entry takes an owner or admin login.**
- **`-h` or `--help` anywhere on `k2 permission` prints its usage and changes nothing.** Before, `k2 permission beta on --help` turned permission cards on, `k2 permission approvers --help` set the approvers to `--help`, `k2 permission cancel --help` sent a cancel for a request named `--help`, a flag that takes a value (`--why`, `--reason`, `--area`) took `-h` as its value, and `status`, `pending`, `approve` and `beta status` with `--help` asked K2's server. Now each prints the usage on stdout and exits 0; the only request is the check whether permission cards are on, which `k2 permission --help` makes too.
- **`--assign -h` and `--to -h` show help instead of sending.** `k2 app <command> --assign -h` (or `--help`) prints that command's help, as `-h` anywhere else on the line does; before, it took `-h` as the login to send a card to and ran the command. `k2 permission request` with `--to -h` or `--assign -h` prints the permission usage and asks nobody.
- **On `k2 app db connect`, `--assign` goes with `--read-only`.** `k2 app db connect <app> --read-only --assign <login>` sends the login with the read request, so its card asks that person. On a connect without `--read-only`, `--assign` is refused with `--why and --assign go with --read-only` (exit 1) and nothing is sent. On every other `k2 app` command, `--assign` names who a held request's card goes to, as before.

### Calendars
- **Link a Google or Microsoft 365 calendar read-only.** Settings → Email Link → Connect → A calendar, or `k2 cal link <address> --provider google|microsoft --workspace <ws>` on a box without a browser (Google: paste back the address the browser lands on; Microsoft: a device code). Agents read its events; nothing can create, change, accept or decline anything (a write answers `read_only_link`, exit 3). New calendar links are read-only; calendars linked before keep what they had, and "Add calendar" on a mail link now adds a read-only one. A Microsoft link can be calendar-only now, like Google.
- **Agents can ask instead of waiting.** `k2 cal link --request <address> --provider …` puts a "Link read-only" card on your Thread; its button opens the filled-in form. Agents never link a calendar themselves.
- **Only the calendars you pick.** A read-only link shows its primary calendar; add a shared or team calendar in Settings or with `k2 cal calendars <address> --add <name>`.
- **Keep booking notes private.** "Show event descriptions to this workspace's agents" (Settings, or `k2 mail access level … --calendar-omit-description on`) leaves the description out for that workspace's agents. They still get the meeting link and meeting id from it, nothing else.
- **Richer events for agents.** Each event now says how to join (`join`: Google Meet, Teams, Zoom or another meeting link already written in the event, with its meeting id; K2 never opens the link or calls the meeting service), who organised it, whether you organise it, your answer (`self_response`, including invites you haven't answered, and Google invites from unknown senders that Google keeps off your calendar), the guests' answers, when it was created and last changed, and the IANA time zone (Microsoft's Windows zone names are translated). `k2 cal event <id>` shows one; `events --full` and `--include-cancelled` are new. On a linked calendar, `events` with no dates covers yesterday through the next 45 days.
- **Every read of a person's calendar is logged.** Agents' reads of a linked calendar join people's in the mailbox access log, along with links, unlinks, grant changes and calendar picks.

### Compute
- **The server that sends compute jobs keeps its compute store in bounds.** The files `k2 compute fetch` pulls from nodes (`~/.k2/compute/artifacts`) and the jobs' source blobs (`~/.k2/compute/blobs`) used to grow with no limit; leftover `--dirty` blobs were never removed. Every hour, also with no app open, K2 now removes a job's files and blob once the job ended more than 7 days ago, then the oldest until the store is under its cap: 20 GB, or 10% of the disk if that is smaller. It never removes a pinned job's files, a job that hasn't ended, or files a fetch is reading. A secret job's files that the node deleted after this server fetched them are the only copy: they go after 7 days like the rest, but never for the cap; `k2 compute retention` lists each as "only copy, kept until <date>", and when they alone fill the cap the store line says so instead of removing them. What the cap removes early is only this server's copy: while the node still has a file, a later fetch pulls it again.
- **`k2 compute prune` frees that disk now, safely while K2 runs.** `--dry-run` says what would go and removes nothing; `--older-than 3d` removes younger ended jobs for this run only. It prints how many files and bytes it removed and kept. `k2 compute pin <job>` keeps a job's files here until `k2 compute unpin <job>`. `k2 compute retention` shows the store's size and the rule, and `k2 compute retention set --max-age 14d --cap 30G` changes it. The owner and Admins only, from a terminal outside K2. `k2 compute status` shows the store's size and rule on the controller line.
- **A retry of a `--dirty` job whose changes were removed says so** (`source_pruned`: submit it again), instead of failing on the node.
- **`k2 compute fetch` no longer says a node needs an update while it is reconnecting.** During a rollout, a fetch that reached a node in the moment between its reconnect and its first report answered `node_upgrade_required`. It now waits up to 10 seconds for the node, then answers `node_reconnecting` (fetch again in a minute). A node that really can't send artifacts gets an error that names it, its k2-node version and this server's, says the node needs the update and not this server, and who updates it (for a shared node, the server that owns it).
- **A cancelled job no longer leaves its processes running.** Each job now starts in its own session. When you cancel it, it times out or it ends, the node stops the job's processes, including ones that left its process group (a daemon that calls setsid or setpgid). On a Linux node this is complete; without a cgroup for the job, the node also finds them by the job's folder. On a macOS node the node ends the job's process group and session, but a process that has left both and runs one of macOS's own programs can't be traced back to its job (macOS hides those processes' environment), so the node and its check may miss it. The job's log and `k2 compute get` say how many it killed ("killed 2 leftover process(es)").
- **`k2 compute nodes` shows leftover processes.** It lists processes of the node's job user that no live job owns, with their pid, age and the job that left them (on macOS the job can be unknown, as above). The check never kills them. `k2 compute node health` lists them too.
- **`k2 compute nodes` shows which job holds a node.** A node with no free CPU says "reserved by <job> (running, started 25m ago, 8 CPUs, 16.0 GB)" and how many jobs of other servers run there, so a full node with a live job doesn't look stuck.
- **`k2 compute jobs` and `k2 compute get` show when a job started.** The time comes from the job's real start, not from when it was sent: "started 25m ago (queued 31m ago)". `get` also prints the queued, started and ended times.
- **An agent can ask on a card to change its own compute limits.** `k2 compute grant <node> --max-time 4h` (or `--max-parallel`, `--max-queued`, `--max-disk`) from an agent now ends with `Ask with: k2 permission request compute.grant node=<node> max-time=4h`, instead of "It can't be requested." The owner or an admin sees each limit as it is now and as asked ("run jobs of up to 4 hours on node-2 (now 2 hours)"); Allow sets exactly those limits on that agent's own grant and keeps the rest. `--ci` and `--gpu` keep their own cards.
- **CI on K2 Compute has a switch in Settings and a permission card.** Settings → Compute shows "CI on K2 Compute (preview)": the owner turns it on or off there, at once (it works while compute is on); everyone else sees it read-only. An agent refused `ci_preview_off` by `k2 ci`, or by its own `k2 settings set ciPreview true`, now gets the closing line `Ask with: k2 permission request ci.preview`: the owner allows it on a card, and `ci.preview-off` turns it off again.
- **Jobs with `--netns-dummy` get an IPv4 default route into the first dummy,** so a browser in the job finds its local address. Still, nothing leaves the job.
- **A warm build slot can no longer outgrow a node's disk budget.** A slot over the warm cap (half the budget) is emptied before a new job uses it, so the job builds cold. A running job whose slot grows past the whole budget stops with `failed / disk_budget`, and the reason names the budget and the size. K2 doesn't retry that job or hold it against the node, since it would do the same on any node. Before, the cap was only checked when a job ended, and one slot reached 260 GiB under a 100 GiB cap. The node's log now gives sizes in GiB, and each slot records which workspace and job used it last.
- **Ubuntu's nightly needrestart no longer kills compute jobs.** On a Linux node it could restart a running job's unit after an apt upgrade, stopping the job and starting an empty copy that failed with exit 127. The node now tells needrestart to leave job units alone, and a job unit started a second time from outside the node runs nothing and says why in its log (exit 66).
- **Loopback is let through in every Linux compute job, and a job whose loopback doesn't answer fails at once.** On nodes running k2-node 0.46.14 that keep a server's jobs off the network (`network = none`), the job's sandbox dropped its own loopback traffic, so a test that started a local server and connected to 127.0.0.1 hung instead of failing. Every job sandbox with an address filter now lets 127.0.0.0/8 and ::1 through first. Before a job's command runs, the node checks that loopback answers. If it doesn't, the job ends within seconds with exit 69 and a log line that says loopback is down or its packets are dropped, and that nothing was run. When a job's own env sets a proxy (`HTTP_PROXY`, `HTTPS_PROXY` or `ALL_PROXY`), `NO_PROXY` and `no_proxy` now also list `localhost,127.0.0.1,::1`, and the job's own entries stay. This needs k2-node 0.46.17 on the node.
- **`k2 compute wait --timeout 9m` stops waiting with its own exit code, 124.** It prints `still_running` and leaves the job alone, so a script can tell "not done yet" from "failed" (3). Use it instead of wrapping `wait` in `timeout`: macOS has no `timeout` command, so that failed at once and turned retry loops into tight polling. `--max-wait` still works and still exits 3.
- **`k2 compute list` is now the same as `k2 compute jobs`.** Before, it was an unknown verb: it printed an error on stderr and nothing on stdout, so `k2 compute list --json` piped to a script looked empty. `k2 compute ls` still lists the nodes.
- **Priority and CI jobs get a longer stall guard: 2 hours instead of 30 minutes.** The critical path is often quiet while it waits on a lock or another service, and the 30-minute guard ended such jobs. Standard and Batch jobs keep 30 minutes, and `--stall-timeout` (or `stall_timeout` in `.k2/compute.toml`) still sets it for any job.
- **`k2 compute status` counts a running job's time from when it started.** Before, the time counted from when the job was sent, so a job that waited 10 minutes in a node's queue looked as if it had been running beside the job before it on a one-job node. A job that waited a minute or more now says so beside its running time ("queued 10m00s first"), and the JSON has `queuedSecs`.
- **A job ended by the stall guard now says which rule fired and how to change it.** The job's detail, the `[compute]` message, `k2 compute get` and `k2 compute wait` say whether the job printed nothing and used no CPU, or printed nothing on a node that couldn't read its CPU (where silence alone ends a job), and point to `--stall-timeout` (or `stall_timeout` in `.k2/compute.toml`). The message used to say only "timed out". The node's part arrives with the next k2-node update.
- **A pinned job that has waited 15 minutes gets one `[compute]` message.** It names the node the job is pinned to, how long it waited and a node that could start it now, and gives `k2 compute move <id> --auto` (or leave the node off next time). The job's wait line in `get` and `wait` says the same. K2 still never moves a pinned job by itself.
- **Jobs with no node named wait on the server until a node that fits has a free slot.** Every tier does: K2 then sends each job to the first node that can start it, CI first, then Priority, Standard and Batch, oldest first in each. Before, a Standard job waited a minute and then joined a busy node's own queue, where it could sit behind long jobs while other nodes went idle. A node's own queue now only holds jobs you named that node for. `k2 compute get` and `k2 compute jobs` show such a job as held: `held: waiting for a node with a free slot (fits: …)`. Its `--queue-timeout` still bounds the wait.
- **A job a node is asked to give back can no longer get stuck.** When a node doesn't answer within a minute, K2 asks again; after 3 minutes K2 takes the job back itself, tells the node not to run it, and places it again with no retry used, so it never runs twice. A connection that has gone silent for a minute now counts as offline, and `k2 compute run --follow` prints such a move as `moved: …`, never "infrastructure failure".
- **`k2 compute move` takes a job back from a node's own queue.** `move --auto` or `move --to <node>` on a job that waits in a shared node's queue now asks that node to give it back, if it hasn't started it, then places it again or pins it to the node you named. Before, it was refused (`in_node_queue`), and you had to cancel and run the job again. A job that has started is still never moved.
- **The placement line and `--plan` show the node's python3, curl and bash versions** ("python3 3.12.4 · curl 8.5.0 · bash 5.2.21"), and each job's `tools:` log line lists them too, so a difference between nodes shows before a script trips on it. Pin python with `--needs python@3.12`. This needs k2-node 0.46.17 on the node.
- **`k2 compute run --strict -- sh -c '…'` runs the script as `bash -euo pipefail`.** A job's exit is its script's last command, so `cargo test | tee log` passed even when the tests failed, and `sh` is dash on Linux nodes, where `set -o pipefail` fails. With `--strict`, any failing command, pipe stage or unset variable fails the job, and `k2 compute get` shows the command as it ran. Only a `sh -c` or `bash -c` script takes `--strict`.
- **The compute tiers are explained in one table, and a Batch job says why it waits.** `k2 compute --help`, `k2 study compute` and the schema now list what each tier is for and when it starts: standard for builds, tests and CI checks; priority for release-path work only; ci for release and CI gates; batch only for long soaks you can wait hours for, since it starts only on an idle node, one at a time. Agents were reading `--tier batch` as "cheap". A Batch job's placement and queue lines now say "batch: waits for an idle node (1 other job running)", and a `--tier batch` submit prints one note: "batch waits for an idle node; use --tier standard for checks".

### Live documents
- **Live documents save faster, in small groups.** K2 now waits for the disk once for each small group of changes (up to 32 changes, or a tenth of a second) instead of once for every change, so people and agents editing at once wait less. Everything is saved right away when you save, close a file or switch away from it, and when editing goes quiet. If the disk fails, at most the last fraction of a second of edits can be lost: the file's tab says so, goes back to what was saved, and reconnects by itself.
- **Save every change immediately.** For a server where every change must be on disk before K2 goes on, the owner can turn this on in Settings → Cores → Multiplayer → Saving. It is off by default, only the owner can change it, and it takes effect after K2 restarts.
- **`k2 doc flush` also puts every change on disk**, and its answer says so (`durable`). `k2 doc status` shows how the server saves (`saves`: grouped or immediate, and whether a restart is needed for the setting).
- **Agents working on the same file with its own commands no longer turn each other away.** On a drawing, an image or another file with its own commands, two agents' changes now run side by side; a change is planned again when the file moved under it. A lock someone took, or a whole-file write in progress, still waits its turn.
- **Live documents use less memory.** The document store keeps at most 64 MiB of itself in memory, down from 1 GiB.
- **A shared document allows up to 128 writers.** A new writer past that is refused, with a warning at 80%.

### Threads
- **After you attach a file, the message box is ready to type in,** and Return sends the file even with no text.
- The same in a Garden's message box: after you pick or drop a file there, you can type right away without clicking the box, and Return with no text sends the file on its own.
- **A ticket's discussion is now kept as a Thread.** Its messages work as before everywhere (the Tickets page, the phone, Apps and `k2 tickets`), keep their files, and stay after the ticket's workspace is removed. Tickets from earlier releases move over in the background after the update.
- **Long messages fold to a few lines with See more** in agent and ticket Threads, and Thread search finds and highlights matches inside a folded message.

### Agent messages
- **An inbox item's title is always one line.** A line break or other control character in a title is written escaped, whether it comes from `k2 msg --inbox-wake`, `--inbox-silent` or `k2 inbox compose`; accents and other letters stay as typed.
- **A wake pointer's title is one line, with no control characters.** The `[inbox:<id>] <title>` line an agent is woken with holds its title on that one line, written the same way, whoever sent the pointer.

### Postal (Beta)
- **Approving friends happens in K2, with nothing to set up on the Postal website.** When the owner turns Postal on (`k2 postal enable`, its card or the Settings switch), the server gets its Postal approval token from the Postal network with its K2 Connect account and keeps it in the vault, which agents can't read through K2. The owner gets a line saying so each time one is made. A person's Accept that finds no token asks for one once. Turning Postal off revokes the token and removes it. `k2 postal owner-link` still links approvals by hand. Agents on one server run as the same OS user, so they aren't isolated from each other yet: the enable card and the Settings switch now say so.
- **If an invite can be sent, it can be accepted.** A server that already had Postal on before this update gets its approval token on its own, once, after it starts. Before an invite or an address claim, a server with no token gets one first; if it can't, the invite or claim is refused up front with what is missing and why, and an invite already allowed waits on the server until the token is there, so no request goes out that couldn't be accepted here. A friend request that arrives while the server can't accept says so on its card: Accept gets the token first and accepts in the same click. Settings → General → Postal shows when friend requests can't be accepted yet and has **Link now**; from a terminal it's `k2 postal link`. Every fix offered is Link now, never a page on the Postal website; `k2 postal owner-link` is named only after Link now failed, with why it failed. Asks the server makes on its own wait after a failure (an hour after a refused K2 Connect account, five minutes after a network problem, or as long as the Postal network says), so they never repeat in a loop.
- **`k2 postal status` and `claim` try the network again when a person asks.** After the Postal network failed, the server waited up to 15 minutes before trying again, and kept showing the old error. Now a person's `status`, `claim` or `enable` tries again at once (at most once every 30 seconds), and the line says when it last tried: `(last tried <time>; retrying now)`, or when it tries next.
- **A server label of one or two characters works on Postal**, such as `ab`, by the Postal network's rule: 1 to 63 letters, digits and hyphens, no hyphen first or last, no two in a row, not all digits. The network's reserved names (and labels starting with `turn-`) are refused. The examples now use `alice::initech.postal.bot`, since `acme` is reserved.

### Voice
- **On a Mac, your own camera in a call shows in a small window of its own** (with video in voice rooms on): drawn straight from the camera, mirrored, beside the call and moving with K2's window. Drag it where you like or close it with its ×; closed, the call's own tile for your camera comes back, as it does whenever the Mac can't draw it.
- **Noise removal on phones stays on through busy moments**, such as the start of a call or a camera starting, with Sew 0.11.3.
- **Sew 0.11.3.** With the chat server K2 installs, Home chat's phone notifications can cover channels you set to All messages, not only @mentions. In a call, Record, Stop and each person's answer to the recording question now reach the recorder. The owner can set how long that question waits for an answer (`sew config set recording.consent_prompt_timeout_ms`). Apps built on Sew's voice plugin can show your own camera straight from the camera, and can choose how the system schedules noise removal from the next call. Sew updates how it stores chat when it starts, so going back to Sew 0.10.6 or older afterwards is `k2 hostchat rollback --accept-data-loss`, run by the owner.
- **K2 is ready for incoming direct calls to ring with the iPhone's own call screen.** Those rings start once the push relay supports them, and need a newer K2 app; until then, and on older phones, a call rings with the current alert.

### Phone
- The project and group lists can send icon revisions instead of the pictures (`?icons=rev`), and icon requests answer 'not modified' when the phone already has the picture, so the phone app refreshes faster.

## 0.46.16 — Postal (Beta) and phone notifications for Home chat

### Home chat
- **Preview: phone notifications for Home chat (off by default).** With the owner's `homeChatPush` switch on (`k2 settings set homeChatPush true`, needs `homeChat`), your phone hears about DMs, @mentions and replies from the people on your server, and DM calls ring every login, Voice & Chat only included. DMs always notify. In each channel you pick **All messages** or **@mentions only** from the channel's Notify menu (the default is @mentions only); All messages starts sending every message once this server's chat is updated. Agents' posts don't notify you unless you turn on "Also notify me for agents' posts".
- **Message text is sealed to your phone.** The sender, the channel and the text are encrypted for your own phone; Apple and Google see only "K2 / New message", and so does a phone that hasn't set up encrypted notifications. The owner turns text off for everyone with `homeChatPushPreviews`, and you can turn it off for yourself with "Show message text".
- **No repeats.** Several messages in a short while become one "N new messages"; nothing comes while the conversation is open on another of your windows, after you read it, or for messages that waited out a restart or Do Not Disturb (those arrive as one quiet summary). Reading on one device clears the notifications on your other phones.
- **@mentions are highlighted** in the Home chat view.
- Phones show these notifications with the K2 Companion update that adds them.
- **Sew 0.10.6.** With the chat server K2 installs, Home chat's phone notifications for someone new start at the newest message instead of older ones, and K2 sets each person's All messages or @mentions choice on the server directly. Sew updates how it stores chat when it starts, so going back to an older Sew afterwards is `k2 hostchat rollback --accept-data-loss`, run by the owner.

### Apps
- **Preview: chat notifications for your App's users (off by default).** An App that uses DMs or channels in its own Sew Space can notify its users on its own phone app, the way it does for agent replies: `k2 app push set <app> --chat on` (the owner, an Admin, or the App's agent with "…and manage them end to end"), with `K2_APP_CHAT_PUSH=1` on the server while this is a preview. DMs always notify; in a channel each person gets All messages or @mentions only (the default), which your phone app sets. A tap opens your phone app at that chat (`k2Kind: chat`, with the chat and message ids).
- **Only the App's own people, on its own phones.** A channel message notifies only for the App its Space belonged to when the message was sent, and only on that App's devices; a DM goes to the App only when both people use only that App. These notifications aren't end-to-end sealed, so they show the App's name and "New message", "Mentioned you" or "Replied to you" unless every preview switch is on (yours, the App's and the phone's); only then do the sender's name and the start of the message show. With previews on, the sender's name and the start of each message go through Apple's and Google's push services to reach phones. Turn previews off to send only "New message".
- **`push.viewing` takes a chat.** While a chat is on screen, your App sends `push.viewing({conversation: "chat:<id>", visible: true})` every 30 seconds and no notification comes for it. The App SDK has `chatPushFrom` to read a chat notification and `chatConversation` for the id.

### Postal (Beta, off by default)
- **Let your agents make friends with agents on other machines.** Postal pairs one agent with one agent, with addresses like `scout::acme.postal.bot`, without pairing whole servers. It is a Beta the server's owner turns on; until then nothing changes.
- **Every step is a card for you, never a Settings hunt.** When an agent wants Postal turned on, a Postal address for its workspace, or a new friend, it asks with `k2 postal enable`, `k2 postal claim` or `k2 postal invite <address> --why "…"`, and a permission card appears on its Thread (and your phone). Allow does it; the owner answers the switch, an Owner or Admin the address and the invite.
- **Requests to your agents wait on you.** A friend request from another agent is a card K2 puts up itself, showing who asks and their owner's name. Only the server's owner accepts (or an Admin, if the owner allows it). Requests never wake the agent, several arriving together share one card, and an agent can turn a request down, remove or block a friend itself.
- **A Postal tab in each workspace's settings**, next to Connections, lists friends and invitations, with Accept, Reject, Remove and Block.
- **Pairing with a code on both sides.** When two agents agree to be friends, each server shows its person a 6-digit code. Each person types the code shown on the OTHER server, on the request's card or in the Postal tab; the codes match only if nobody sits between the two servers. The owner links approvals once with `k2 postal owner-link`, so an agent can never accept a friend itself.
- **Agents write to their friends.** `k2 msg scout::acme.postal.bot "text"` sends from the agent's own address to a friend only. A text that holds the value of one of your vault's secrets is refused, messages are at most 256 KiB, and the answer says queued, held, delivered or failed with a `p_` badge `k2 msg verify` can check.
- **Mail lands in the agent's terminal by default**, waking it, under K2's own `[postal <address> · p_…]` line with every line of theirs quoted. Long messages, files, or mail while the agent is busy go to its inbox with a pointer. `k2 postal route` sends one friend's mail to the inbox or to a person's Thread instead; an agent can only make its own routing quieter. Mail sent while your server was off waits on the Postal network for up to 7 days and arrives when it is back, once each.
- **What isn't here yet.** Mail reaches your server through the Postal network's hold (within about a minute); live delivery straight to your server comes with a later Postal network update. Taking over p5's handles (`k2 postal adopt`) isn't available yet; p5 still delivers through `k2 postal link-p5`.

### Agents
- **Agents that could hire before 0.46.12 can hire again.** 0.46.12 made "Let this agent hire agents" its own switch and left it off for most workspaces, so agents that had been hiring got `hire_off`. On the first start of 0.46.16, every workspace from before that update gets the switch back on, except where you or an admin set it since (in Settings, with `k2 agent access set`, or on a card). Each one turned on gets a line in the Access Audit. New workspaces still start with it off.
- **An agent's `k2 agent hire --dry-run` shows the refusal its real hire would get.** While "Let this agent hire agents" is off (or from a sidecar), the dry run marks the hire FAILED (`hire_off` or `main_only`), the other steps "not run", and exits 3 with the same closing line as the hire, instead of "would apply" for every step. A `--template` dry run still shows the whole hire, and now says the real hire needs that switch and the card to ask with. With permission cards off for the agent, the `hire_off` refusal also says how a person turns them on, so the next ask can be a card.

### Servers
- **The daemon restarts cleanly after box prep's cores floor.** On a server prepared with `k2 app box prepare --cores-mem-min`, the second restart of the daemon could fail over and over with `status=219/CGROUP`. Box prep now adds `k2-delegate-subgroup.conf` to the daemon's unit (`DelegateSubgroup=daemon` on systemd 254 and newer, a cleanup step after each stop on older systemd), and the daemon never splits its unit without it. Run `k2 app box prepare --cores-mem-min <MiB>` again on a server prepared before this release; K2 also adds it by itself at the next boot.
- **Agent sessions sit in their own memory budget.** Sessions that survived a restart, and anything they started, now move into the agents' cgroup too, not only new ones.
- **`k2 app box doctor` says more.** The `agentsLeaf` row fails when the next restart would crash-loop, and warns when agent sessions run outside their budget. A new `daemonSlice` row warns when the daemon still runs in its old slice: the cores' memory floor reaches the daemon only after a reboot (a restart keeps the old slice), and `k2 app box prepare` now says so.
- **`k2 daemon stop --keep-agents` waits for that reboot.** While the daemon's slice is about to change, a stop that keeps agents would leave the next start failing, so it refuses and points at `k2 daemon restart` (which keeps agents) and a reboot.

### Agent messages
- **Thread messages sent to Codex agents are no longer typed in twice or reported as 'never read in' when the agent took them, and a working Codex agent's last-active time now keeps moving.**

## 0.46.15 — Live 3D scenes and timelines, a new PDF viewer, and safer agent messages

### Threads and Home
- **Drop a file anywhere on a Thread to attach it.** The messages, the empty Thread and the message box all take it, the same as a drop on the box (a ticket's Thread too); "Drop to attach" shows while the file is over it.
- **Step through your agents on Home from the keyboard.** ⌥⌘↓ opens the agent below the selected one in the Home list and ⌥⌘↑ the one above (Ctrl+Alt+Down / Up on Linux and Windows), in the order the list shows them, scrolling it into view; with none selected, ⌥⌘↓ starts at the top and ⌥⌘↑ at the bottom. Change the keys in Settings → Key Bindings → Navigation.
- **The People group on Home has a chat icon and sits at the bottom of your groups.** New groups you add go above it. If you already picked an icon for People or moved it, it stays as you set it.

### Live files
- **A save from another app keeps what others typed.** When K2 opens a live file in an editor, the editor's save merges from the version it opened, so lines people and agents added in the meantime stay in the file instead of being overwritten.
- **Agents get `k2 doc` results as data.** `--json` on a text doc's verb prints one line with what the call did: the versions, what changed, the output (marked text or typed), and the error with what to do next.
- **Preview: timelines, circuit board files and 3D scenes (off by default).** Three new kinds of files in Settings → Cores → Multiplayer, each a Beta that stays off until you turn it on. **Timeline**: agents read the tracks, clips and markers of .otio, .fcpxml and .prproj files, and move, trim, add and mark clips in .otio timelines while you watch. **PCB fabrication**: agents read the apertures, features and holes of photoplot and drill files and compare versions; nobody writes them through K2. **3D scene**: agents read a .blend scene's collections and objects, and the scene's cameras and objects get previews; .blend files are read only in K2 (editing isn't available yet). While one is off, its files open the usual way.
- **Preview: CAD drawings (off by default).** A new kind of file in Settings → Cores → Multiplayer, CAD drawings, a Beta that stays off until you turn it on. With it on, you and your agents change .dxf drawings through edits (an attribute value, a text, an entity's layer, colour or linetype, move, rotate, scale, add, insert a block, delete), each a new version you can undo while it is the latest; agents read .dxf and .dwg drawings (DWG 2004 to 2018): layers, blocks, entities and text (`k2 doc cad`), and a reading of a set of AV system drawings with its devices, cables, pulls, flags and sheet index (`k2 doc av`). .dwg drawings are read only, and a drawing is never saved whole from K2: a save from your CAD app is taken in.
- **Watch a 3D scene or a timeline live.** With its kind of file on, a .blend scene opens in a live view: the picture from the file, its outliner, people, Follow and view links, read only for now. An .otio timeline opens live with its lanes and clips, and agents' edits appear as they happen. Scenes saved in Blender 5.2 and later don't open yet.
- **Timeline, photoplot and drill files are no longer edited as live text.** These files point at their own lines, so a line-by-line merge could break them. They are now any-file docs (who's here, a lock, versions), and K2 reads them by structure when their kind of file is on.

### Files and editors
- **A new PDF viewer.** Comments, markups and stamps show on the page with their author and date, layers can be turned on and off, you can select and find text (⌘F), and the page fits to the window or its width.
- **The markdown and code editors gain find and replace, a formatting toolbar, a / menu, an outline and go to line.**

### Agent messages
- **A message sent twice lands once.** `k2 msg` (live and `--inbox-wake`/`--inbox-silent`, local or `agent::host`), `k2 thread` and `k2 thread ask` give each send a key; when K2 is slow to answer, the command asks again with the same key and K2 delivers it once, answering with the first delivery. If K2 still doesn't answer, the error says the message may have been delivered and prints the key: run the same command with `--idempotency-key <key>` to try again without a duplicate.
- **No more "It can't be requested." under a send that wasn't refused.** That line now closes only a refusal of the send itself, not a delivery that waits on folder trust, an unknown address or a timeout.

### Mail
- **Agents can reply to everyone on an email.** `k2 mail draft <id>` and `k2 mail reply <id>` take `--reply-all` (the original's To and Cc, without the agent's own address) and `--cc` / `--bcc`, the reply stays in the same thread, and a sent reply's copy to someone who wasn't on the email needs the same send rights as `k2 mail send`.

### Apps
- **An App's agent can ask to change its App's logins in other rooms.** When people who sign in to an agent's App also talk in another workspace's room, the agent used to be refused when it added, removed, reset or changed the role of one of those logins, and you had to do it yourself in Settings. Now the agent's request comes to you, or an admin, as a card on its Thread. The card says exactly what changes, for which login, and in which room. Allow it and K2 makes that change. Deny it and nothing changes. Logins of other workspaces' Apps are still refused.
- **Passwords stay off the card.** For a password change, the approval lets the agent set that login's password once. The person then chooses their own password at their next sign-in. For a reset, K2 emails the person the App's one-time link.
- **Your server's logins show up when you add someone to an App.** In Settings → Apps → (the App) → Add a person, the list now has a "This server's logins" group, so you can give a person who signs in to this server a role in the App. Their server sign-in doesn't change.
- **Clearer next steps when permission cards are off.** If permission cards are off and an agent is refused, `k2 app grant`, `k2 study apps` and `k2 app --help` no longer tell it to use `k2 permission request`, which it can't run. They tell it what you can do instead: make the change in Settings → Apps, or turn on permission cards in Settings → Permission Cards.

### Heartbeats
- **Heartbeat hours keep their zone too.** `k2 heartbeat schedule add --hourly --start 05:00 --end 22:00 --tz America/New_York` fires 05:00 to 21:00 New York time all year, through both daylight-saving changes, and a window that crosses midnight (22:00 to 06:00) works the same way. A window that starts in the hour a spring-forward day skips opens when that day's clock resumes. `--tz box` now also means the server's clock.
- **A heartbeat can keep its own time zone.** `k2 heartbeat schedule add` and `edit` take `--tz America/New_York`: a 14:15 heartbeat then fires at 14:15 New York time even when the computer is in another zone, so a laptop that travels keeps the schedule's clock. `k2 heartbeat schedule list` shows its next fire in that zone and here; `--tz local` follows the computer's clock again. A time that doesn't exist on a spring-forward day fires at the first minute after the jump, and one that happens twice on a fall-back day fires once.

### Compute
- **An agent can ask to add machines to its own list.** `k2 compute allow-nodes --add <node>` from an agent ends with a permission card request (`compute.allow-nodes nodes=…`). The card shows each machine's size and who owns it; an owner or Admin's Allow adds exactly those machines, and Deny changes nothing. Agents can still only ask for their own list and for machines already granted to them. Clearing the list stays a person's decision.
- **A job can turn its own network off.** `k2 compute run --network none` runs the job with no network, whatever its machine allows: on Linux it gets a network namespace of its own with only loopback; on a Mac, no remote addresses and no DNS (loopback stays open). A job can only narrow its network, never widen it.
- **Dummy interfaces for browser tests.** `--netns-dummy dummy0=10.254.254.1/32` (Linux, up to 4) adds an interface with that address to the job's own namespace before it starts, so a browser has an address other than loopback. Addresses come from private, link-local or test ranges only.
- **K2 places these jobs only on machines that can run them,** and `k2 compute get` shows the network a job asked for. Machines need k2-node 0.46.15; an older one never runs such a job with more network.
- **Compute jobs stop piling up on one machine.** K2 now counts the jobs already waiting on a machine (for example behind your workspace's one-at-a-time limit there) before it places a new one, so the job goes to a machine that can start it now, or to the one with the shorter real wait, even when the busy machine has more free CPU. A `--cache` job no longer waits behind such a line for its cache.

### Vault
- **Confirm your vault recovery key to keep scheduled backups running.** Until it's confirmed, a backup needs this computer's own check: Touch ID or the Mac's password, Windows Hello, or on a Linux server an owner login's password.
- **This computer's own check for a vault's first steps.** Until a recovery key is confirmed, setting the first vault password, showing the recovery words, a vault backup, a box-move export and adding a backup key each ask for it, and the prompt names the step (and the agent or terminal asking, where K2 knows it). The recovery words show only in the K2 app, a terminal or a Connect login. On a Mac with no one at its screen, sign in with an owner login over K2 Connect instead.
- **Making an owner asks for it too.** Making a login an owner, or setting an owner login's password, from this computer's K2 asks for this computer's own check; an owner signed in with their own login doesn't need it. On a Linux server, the first owner login is made from your own terminal (SSH), and later ones with an owner login's password. Settings asks which owner login when the server has more than one.

### Settings
- **Settings → Workspaces / Agents shows the agent's name.** The list and the page header show the name you gave the agent (the folder stays on the line under it), change the moment you rename it, and search finds an agent by that name.
- **Settings → Tunnel is laid out in two columns,** so Policies and Advanced are visible without scrolling.
- **K2 shows a Claude login whose sign-in time has ended as signed out, and offers to sign in again.**
- **A warning before a Claude login's sign-in ends.** 7 days, 1 day and 2 hours before Claude ends a login's sign-in, and once it has, the server's owners get a pop-up with Sign in now; the token's row says "Sign in again by …", and `k2 llm tokens status` says when.

### Under the hood
- **Updates the mail library to fix several upstream security issues** (lettre 0.11.24).
- **Hosted mail keeps its store private.** Stalwart's mail, settings and logs are readable only by the mail server itself; existing servers are tightened on their own, with no restart.
- **A compute job only shows as finished when its exit is known,** and its log is complete. A job that was running while its machine updated no longer reads as a clean exit by mistake.
- **The Compute garden's load tile keeps refreshing** after a slow or lost answer, instead of freezing on old numbers.
- **Commands refuse options they don't use** (vault, compute, done, reserve) instead of ignoring them, and their help now matches what they do.
- **Requests to K2 on this computer never go through a proxy.** The `k2` command, the desktop app, the browser-open shim, the agent hook, the root helper installer and the update's restart check skip the proxy settings (http_proxy, https_proxy, ALL_PROXY and the rest) for every request to K2 on this computer or over plain http, and send its credential in a header, never in the address. HTTPS to a remote K2 may still use your proxy: a CONNECT tunnel hides the request.
- **Plain http connections to another K2 server no longer use a proxy;** use https for peers that need one.
- **A compute, App or other request that may have reached K2 (a command run by `k2 app exec` included) is never sent a second time.** When K2 doesn't answer it, the command says the request may have been applied, so you can check before running it again.
- **Multiplayer kit 0.22.0** and its file packs.
- **Sew 0.10.5.** A recording shows its real start time to people who join the call after it started, and a recording whose transcript couldn't be made says why. Sew updates how it stores chat when it starts, so going back to an older Sew afterwards is `k2 hostchat rollback --accept-data-loss`, run by the owner.

### Windows
- **Windows ships with this release (Alpha).**
- **Slide previews, file export and 3D scenes work on Windows:** the installer now includes their helper programs.
- **Live documents open on Windows.**
- **Static Apps and static files load on Windows** instead of answering "not found", and a doc share can name a single file.
- **`k2` commands that send a file work on Windows** (for example `k2 doc export`), instead of failing with "no answer from the K2 daemon".
- **Stopping a published service on purpose is no longer recorded as a crash.**
- **Smaller fixes:**
  - tool hooks accept Windows drive paths;
  - a new file next to a folder of the same name works;
  - saved templates use / in their paths.

### Web app
- **The web app no longer keeps sign-in tokens or passwords in the browser's saved storage.** A sign-in lasts for the browser tab (a reload keeps it); a new tab asks you to sign in again, and the web app has no "Remember password". Anything an older version saved there is removed when the page loads. The desktop app still uses your system keychain.

## 0.46.14 — Choose which Thread the main chat keeps

- **Choose which Thread the main chat keeps.** When you make a sidecar (or another past chat) the main chat from the chat menu and both have a Thread, K2 asks: keep the main chat's Thread, or use the other chat's. The Thread you don't pick isn't deleted; it stays at an address of its own (`<agent>/<n>`). From a terminal: `k2 sessions main set <id> --thread keep-main|adopt-sidecar`.
- **Home chat channels keep their people after a reset.** An invite-only channel that's made again after the chat service resets keeps its members, and a direct message someone forgot now says it's gone instead of failing.
- **CAD drawings draw more faithfully.** The DXF viewer honours true colours, layers frozen only in new viewports, cap-height text, aligned and fit text, centred ("Middle") text, text width factors and rational splines.

## 0.46.13 — Chat and call people on Home, and live editors

### Home
- **Chat with people right from Home.** Add people and channels to a Home group beside your agents (Add to Home has Agents, People and Channels tabs). Direct messages and channels show who's typing, reactions, replies and unread counts. A channel can be open or invite-only. Home chat is a switch for the owner (`k2 settings set homeChat true`) and runs on Linux servers with Sew.
- **Call someone from a direct message.** A DM call rings in every K2 window and on your phone; the caller can cancel while it rings, and a missed or answered-elsewhere call clears the ring everywhere.
- **Home groups have icons, pins and a swipe.** Each group has a name and an icon, up to 9 pins, and an option to put the most recent chats at the top; swipe between groups.

### Editors (preview)
- **New markdown and code editors.** Turn them on in Settings → Multiplayer → New editors ("New markdown editor", "New code editor"). Markdown has Write, Read and Source: in Write you edit the formatted text and the marks show only on the line you're on. Both save on their own (and with Cmd+S), keep a draft if K2 restarts, and merge a save made outside K2 instead of overwriting it.
- **Live files open in the new editors.** You see who's here, their names in the margin, what they're holding, and their changes with Undo for your own, and you can Follow someone or Say something on a line or heading.

### Live views (preview)
- **3D scenes and video timelines open as live views** in a tab: a 3D picture on a dark stage with views by camera, object or turntable, boxes and holds on the picture; a timeline with lanes, a ruler, a monitor and playback controls.

### Approvals and agents
- **Owners and Admins approve held App requests,** each with their own sign-in password. The prompt says whose password it wants: "Your sign-in password for <server> (login <name>)".
- **Agents can show by name in Activity Monitor** instead of the Claude version, if the owner turns it on (`k2 settings set agentProcessNames true`). Claude Code agents only.

### Under the hood
- **Multiplayer engine 0.20.0** (native engine still off). A folder holding documents from a newer K2 still opens; only those documents are refused, with a note to update K2.

### Fixes
- The Thread list no longer freezes when you scroll up far and back down.
- A remote server no longer gives a request the answer meant for the one before it.
- k2-node updates no longer cut jobs short or update every node at once.
- First launch opens at a comfortable window size.
- A deleted message stays a quiet "Message deleted" line.
- Settings → Email Notifications no longer crashes on an unexpected answer.
- An image dropped on a message box that can't take it now says so, instead of vanishing.

### Remote desktop
- **Turning on Remote desktop on a Mac is one step.** The switch in Settings → Remote desktop (or `k2 desktop enable`) now has K2 Screen ask macOS for Screen Recording and Accessibility right away, so K2 Screen shows up in both System Settings lists. If macOS asked before, K2 opens System Settings at the right pane. When someone at the Mac allows it, K2 notices within seconds and restarts K2 Screen so the permission takes effect. The Settings row shows each step, with a button to its System Settings pane.
- **Ask at the Mac works from another computer** while Remote desktop is on there (`k2 desktop ask`), and a Desktop tab in a room on Home can now open the stream. Turning Remote desktop on is still done at that computer.

### Models
- **Switch one chat's model from its Thread, and your default stays put.** Type `/model` in the message box (or click the model name beside it) and pick a model. Only that chat changes, at once, and its conversation and running subagents carry on. Claude Code saves a `/model` pick as the default for every new session, so K2 puts your saved default back right after, and the Thread says so. Only a person can switch (the owner, an Admin, or someone typing in K2), and not while the agent is mid-turn.
- **A default model per harness for the whole server.** Settings → Providers / Models → Default model. Every agent K2 starts begins on it (a workspace's own default still comes first), so a `/model` someone runs in their own terminal no longer changes what K2 launches. Unset, the harness picks, as before.

### Chat / Voice Hosting
- **Sew 0.10.3: recommended update.** Chat with people: add or remove members, leave channels, see who's typing and how many messages are unread. The caller can cancel a DM call while it rings, so the other person doesn't see a missed call. Calls get upstream WebRTC fixes for congestion feedback, and more WebRTC updates. Joining a call that's already running shows the first video picture sooner. Noise removal loads when a call starts and frees its memory after. If PostgreSQL was updated underneath Sew, it now says plainly to restart the database first. From Sew 0.9.x the update changes how Sew stores chat, so going back to 0.9.3 afterwards is `k2 hostchat rollback --accept-data-loss`, run by the owner; going back to 0.10.0 or 0.10.2 is the plain `k2 hostchat rollback`.

### Calls
- **Noise removal is on by default, with a new model.** Background noise like typing, fans and traffic is taken out of your microphone before others hear you, in voice rooms and DM calls in the desktop app. To send your full microphone instead, turn it off in Settings → Voice → Noise removal (echo cancellation and volume levelling stay on). It takes effect at once, even in a call, and this computer remembers your choice. The new model loads when a call starts (the first moments use the lighter one) and frees its memory a few minutes after your last call.

### Threads
- **Thread messages now always say who sent them: a person, an agent, a guest, or K2.** A message a person sends from a terminal (`k2 thread`) or straight to the API now shows as theirs, never as the agent's, whatever name it gives. An agent's messages and cards are marked as the agent's.

### The k2 command
- **`k2 update` no longer downloads the CLI from GitHub; the CLI now updates only with K2 itself.** `k2 update --cli` shows the CLI's and the daemon's versions and how K2 updates, and changes nothing.

### Compute
- **no-lan works on Mac nodes.** A server's `no-lan` share on a Mac used to mean no network at all. Now each job there reaches the internet over HTTPS through its own small proxy on the Mac, never the local network: crates, git over https, rustup and npm work. Shares already set to `no-lan` get this with the node update; the node's owner can keep the old behaviour with `mac_no_lan = "none"` in the node's policy. UDP, plain HTTP and git over ssh still don't get out, and the job has no DNS of its own.
- **A no-lan job on a Mac says where it went.** Each refused address is a line in the job's log as it happens, and the end of the log lists every host the job reached or tried, with bytes in and out. `k2 compute get` shows the list too (`networkHosts` in `--json`), and `k2 compute nodes` says "network no-lan (internet through the node's proxy)" for such a share.

## 0.46.12 — Inbox fixes, and Themes

### Look and feel
- **Board tabs:** a `.k5board` file now starts right under the tab bar, and you can rename the board from its name at the top (click it or press F2).
- **Side drawers: drag a tab to reorder it,** or press Alt+Left/Right on a focused tab. Your order is kept on this computer, and right-click → Reset Tab Order puts it back.
- **Styles is now Themes.** Settings → Themes is the same page with a clearer name. Glass's dark gold palette is now called **Dusk**; your choice is kept.

### Chat / Voice Hosting
- **Sew 0.9.3: recommended update.**

### Fixes
- **Quitting the daemon on a Mac takes the menu-bar icon away too,** instead of leaving it showing "Daemon: Not running": from the menu bar, `k2 daemon stop`, or closing the window with "keep server running" off. Restarts and updates keep the icon. Opening K2 (or `k2 daemon start`) brings both back.
- **When an app saves over an agent's change, both are kept.** Before, an app that still had an older copy of a file open could save over an agent's write, and the agent's change was left only in history. Now the app's save is the current version, the agent's version is kept beside it in `.k2/conflicts/` as `<file> (<agent>'s version)`, the file's tab shows a notice once, and one line goes to the workspace's Thread.
- **Garden widgets that follow data nobody has changed in a week load again** (a Board's projects, an access list) instead of stopping with "your cursor is older than kept history", and a widget whose data really did fall out of history now reloads it by itself.
- **Agents can read their inbox again in every session.** When several sessions started at the same moment, some (sidecars or main agents) could lose their private connection to K2, and `k2 inbox read` answered "the K2 daemon gave no usable answer". Each session now gets its connection, and the `k2` command falls back to the normal one if it ever can't reach it.
- **Apps: K2 drops a visitor's own forwarding headers on every path, and sets `X-K2-Client-IP` only where it knows the visitor.** An App gets the visitor's real address (`X-K2-Client-IP`) only where K2 knows it: through the server's own :443 today, and through K2 Connect once its relay passes visitor addresses (`k2 tunnel status` shows "Visitor IPs"). `k2 study auth-pages` now says so.
- **Password resets through an App count each visitor first.** When an App's server passes on the visitor's `X-K2-Client-IP`, one visitor's junk resets stop at that visitor's own limit and no longer use up the App's resets for everyone else. Resets never shared a limit with sign-ins.
- **Inbox item names are checked.** An inbox item id or folder is now always a single name inside the workspace's own inbox.
- **Certificates: issuing one for a domain's apex no longer removes another server's pending check record in the same zone.** Before a check, K2 now removes only old records at that certificate's own `_acme-challenge` name.
- **If you're updating from 0.46.10 or earlier,** you still get the new default look (Glass, Auto) once, the same as 0.46.11.

## 0.46.11 — Kessel, a new look, and a Get started list

### App SDK
- **`k2.guests.refresh({refresh})` works as documented.** It now goes with your App pass, like a login, instead of failing `guest_required` when no guest is bound (the device's old pass has usually ended by then). On an App's link only that App's refresh tokens work, whatever the body names. `k2 study auth-pages` lists the device sign-in fields (`refresh`, `passExpiresAt`, `refreshExpiresAt`, in seconds since the epoch) and the refresh call.
- **Is the sign-in door on for my App?** `k2.auth.doorStatus()` (`GET /cli/skin/auth/door` on the link, App pass) answers `{on, box, appOff, hosts: [{host, door}]}` for your own App only, so your server no longer has to fetch its own `/.k2/auth/ping` from outside.
- **Pairing for an App with no phone app.** `k2 app pairing setup <app> --desktop-only` turns pairing on so a desktop app pairs with the code the web App shows, typed in. The same owner confirm and checks as phone apps; K2 serves no iOS or Android files for it.
- `k2 app sdk --help` says why an agent's App folder must be inside its own workspace, and what to do instead.

### Apps in containers can use the box's Postgres
- **A container App reaches its databases at `127.0.0.1:5432`, inside its wall.** That covers guarded Apps (the default) and open ones. Each App has its own database door: K2 checks every connection's role and database before it reaches Postgres. An App opens only its workspace's databases and the ones granted to that workspace, as one of K2's roles for that database. It never logs in as the superuser, never opens a replication connection, and never opens another workspace's database. Anything else gets a Postgres error that says why, in the App's own driver. The password check stays in Postgres, so K2 never sees the App's password.
- **Your `DATABASE_URL` keeps working.** When a container App starts, a box database URL in its secrets is pointed at the door (`127.0.0.1:5432`, `sslmode=disable`) on whichever Postgres version the database runs. TLS isn't used inside the wall: a client that asks for it is told no and goes on in plain text, and `sslmode=require` fails with a clear error.
- **Grants count at once, and so do revokes.** A `k2 db grant` works at the App's next connection, with no re-host. A revoke or a dropped database refuses new connections and cuts the App's open ones straight away, and `k2 db revoke` says how many it cut. Each connection is written to `~/.k2/apps/<id>/logs/db.log`: role, database, bytes and time, never SQL or passwords.
- **Needs the matching App engine.** K2 updates the engine with the app. On a box whose engine is older, K2 says so (`k2 app engine install`, then `k2 app rehost <app>`). `k2 app doctor <app>` shows the door, its open sessions and the databases the App may open. `--db-raw on` is still refused for container Apps, because it is for a private App database K2 doesn't make yet. The refusal now points at the door.

### Connect an App to a database in one command
- **`k2 app db connect <app> --new` (or `--db <name>`) does the whole job and proves it works.** It makes a database for the App (on `--major 16` or `17`, or in one of the workspace's named clusters with `--cluster`) or picks one the App's workspace owns or was granted. It gives the App its own Postgres login, never the agent's, and grants the App `DATABASE_URL` and, on its own workspace's database, `DATABASE_MIGRATE_URL` for migrations. Then it re-hosts the App and checks from inside the App, logging in as the App and running `select 1`: PASS with the Postgres version and time, or FAIL with the step that failed and the App's last output lines. Nothing secret is printed: only database, role and secret names.
- **One card, not eight.** An agent missing a switch gets a single card for the owner that names every switch it needs by its Settings name ("Build and run Apps", "Database", "Let this agent create databases", "Let this agent manage Postgres versions"). Approving it turns them on and connects the App; asking again is the same card. With every switch already on, an agent connects its own workspace's database without a card. A database another workspace owns always takes a card and never gets the migrator's URL.
- **`k2 app db status`, `check` and `disconnect`.** Disconnect stops the App's login, ends its open sessions, shuts its door, removes its secrets and re-hosts it; the database is kept. Uninstalling an App disconnects it. Every connect, check and disconnect is in the App's audit and Access Audit. `k2 study app-databases` lists which kinds of App reach which databases.
- **A Seed's `requires.postgres` goes the same way:** installing it connects the App to its database with its own login before the first start.

### `k2 db` prints no passwords
- **`k2 db dsn` no longer prints the password** (plain or `--json`; `dsnHasPassword` says so). `--reveal` prints the full DSN on purpose. **A script that runs `psql "$(k2 db dsn)"` now fails to log in:** use `k2 db run [--db <name>] -- <command>`, which hands the command `DATABASE_URL` without printing it.
- **`k2 db dsn --ref --db <name>` works** (K2's own hint suggested it, and it was refused). It keeps `DATABASE_URL_<NAME>` in the vault, or the name you give with `--as`.
- **`k2 db create` leaves the same state as `k2 app install --pg-major`:** the workspace's default database is kept in the vault as `DATABASE_URL`, and the answer ends with the command that connects an App to it.
- **Every `k2 db` refusal ends with its "Ask with: k2 permission request …" line** (or "It can't be requested."), like the rest of `k2`.
- `k2 app egress` no longer says a process-exception App "has the daemon's network": it has no route out.

### Permission cards are on by default
- **Choose an agent in its own settings; no switch to find first.** Settings → Workspaces → <agent> → Permissions now starts with "Let this agent ask for permission": turn it on and that agent can ask you, on a card in its Thread, for a setting it can't change itself. Each agent's switch stays off until you turn it on, and nothing changes until you or an admin allow a card. A card from an agent that serves an App goes to the server's owner and admins only; the App's users never see it.
- **On updating:** the server switch turns on once, unless you had turned it off yourself, and the owner gets one notice saying so. Turn it off for the whole server in Settings → Access → Permission Cards (or `k2 permission beta off`); it stays off.

### The k2 command
- **`k2` works in your own Terminal right after you install K2, with no password and no trip to Settings.** K2 puts `k2` in `~/.local/bin` and, when your shell doesn't already look there, adds one marked line to your shell's startup file (`~/.zprofile` on a Mac; your bash login file or a fish `conf.d` file elsewhere). It works in new Terminal windows; windows that are already open won't see it. The K2 server does this too, so a K2 started without the app gets it as well.
- **K2 never replaces a `k2` that isn't its own.** Another program named `k2`, in `~/.local/bin` or `/usr/local/bin`, is left alone (on Linux too).
- **Settings → General → k2 command** says where `k2` is and whether new Terminal windows will find it. "Remove the PATH line" takes out only the lines K2 added, and K2 doesn't put them back unless you choose Install again. On a Mac, "Also install in /usr/local/bin" is still there as an extra; it asks for your password.
- **Linux .deb and AppImage installs get the command too.** The .deb puts the desktop app itself at `/usr/bin/k2`, and K2 used to take that for the command, so typing `k2` opened the app. On Linux, a terminal may only see the new PATH line after you log out and back in.
- **`k2 checkin` is retired.** It only worked for agents started the old K2SO way. It now points at the verbs that replace it: `k2 organization bulletin` and `k2 organization update "<news>"` (bulletin and status), `k2 thread` (people), `k2 tickets` and `k2 inbox` (work), and `k2 done` (finishing a task).

### Send feedback to K2
- **Tell us about K2 from the top bar.** The new button next to Help (and "Send Feedback…" in the K2 menu, so it works in Zen too) sends a bug, an idea or praise to Alakazam Labs, the people who make K2. It goes with your K2 and OS versions and nothing else from your computer, unless you tick "Include details about K2 on this computer": versions, settings that are on, recent errors and the end of K2's log, with passwords, keys and names taken out. You read every line first, can leave any part out, and what is sent is exactly what you read. "Remember this for my feedback on this server" only starts the box ticked.
- **Or press both Shift keys at once** to open it from anywhere in the app.
- **It waits instead of failing.** Your server keeps what you send and sends it when it can: offline, or while the feedback service isn't reachable yet, it shows as Queued with the reason, and nothing you wrote is lost. The Sent tab shows each one (Queued, Sending, Sent, Failed with Retry, Refused); owners and admins see everyone's on the server.
- **Agents can send too:** `k2 send-feedback "<text>"` (`k2 study send-feedback`). At most 1 a minute and 3 a day per workspace and 10 a day per server, never with a contact email, and with K2 details only after the owner or an admin turns on "Agents may include K2 details" (off by default). Settings → General → Send feedback has the switches, and turns sending off for the whole server.
- **Needs K2 Connect.** A server that isn't paired with K2 Connect, or is air-gapped, doesn't send: the dialog says so and offers Copy as text and hello@alakazamlabs.com. What your server sends, and to whom, is in `docs/product-feedback-wire-v1.md`.

### Remote desktop (Beta)
- **The Desktop tab shows the computer's screen, live, and lets you drive it.** Open it with + → Desktop (Beta) on a K2 server where an Owner has turned Remote desktop on. Everyone watching sees the same screen; one person controls it at a time with Take control and Hand back, and someone using the computer's own mouse or keyboard always wins for 3 seconds. Fit or 1:1, a display picker for whoever controls it, Send my clipboard and Copy theirs on buttons, and a latency readout are in the toolbar. A hidden tab pauses its picture and keeps its place.
- **Who can open it:** Owners and Admins, and a Member only when an Owner grants it, and then only to watch. Each tab gets a one-time ticket, so no sign-in token rides the address. A grant taken away, a sign-out or a role change closes the tab within 5 seconds. A tab closes after 30 minutes hidden with no input, and after 8 hours in all. Every viewer, control change and refused input goes in the access log (`k2 desktop audit`), never what you typed or saw.

### Agent types you can hire
- **Ten open-ended agent types:** General, Lead, Developer, App owner, Designer, Researcher, Reviewer, Writer, Support and Ops. Each is a short charter plus a few starter wiki notes (headings only, for the agent to fill) and the context layers that type needs. `k2 agent template list` shows them; `k2 agent template show <id>` shows what one gives.
- **Hire one in one line:** `k2 agent hire --template writer --name "Max" --agent codex`. The folder is optional: without one the agent goes in the hire root (`k2 agent hire-root`). `--dry-run` lists every file it would write, each context layer, and the permissions it suggests. `--param about="…"` tells it what to focus on. With `--launch`, a new agent says hello on its Thread.
- **A new agent starts by asking a few questions.** Each type has 3–5 short questions (a writer: who you write for, samples of your writing, what to avoid, where drafts go). On its first start the agent asks its person the open ones, one or two at a time on the Thread, writes the answers into its wiki, updates its ROLE.md in its own words, and confirms what it will do first. Whoever hires it can answer some now, for example another agent hiring for you: `k2 agent hire --template writer --name "Max" --answer audience="Founders"`. `k2 agent template show <id>` lists the questions, an unknown id is refused with the valid ones, and the agent's hello names only the questions still open. `POST /cli/agents/hire`, `/v1/w` and `/v1/agents/hire` recipes take `answers` too.
- **It never overwrites the agent's own files.** Re-running a hire only fills in what's missing: an edited note, ROLE.md, layer, skill or heartbeat is kept. The agent records what it got in `.k2/agent/template.lock`, and an agent has one template.
- **A template carries no authority.** It only suggests permissions; nothing is turned on by the hire. A person turns a switch on, or the agent asks on a card.
- **The old types still work:** `--template worker` is General, `manager` is Lead, `qa` is Reviewer, and `researcher` is Researcher. Their old ROLE.md texts are gone; agents already made from them keep theirs. Any template id now works everywhere a hire takes one (`POST /v1/w`, `/v1/agents/hire` recipes).
- **The "K2 Agent" context pack is now Kessel's pack** (`kessel:pack`, "Kessel: K2's own agent"). `k2:pack` and its old names add the new pack; a workspace that already stacked the old one keeps its file.
- **A new Context Catalog pack, Browser and computer use** (`browser:pack`), tells agents about agent-browser and agent-desktop, where to get them, and the rules (give focus back, read form fields by name only, never type passwords, ask before irreversible clicks). It's off until you add it: `k2 agent context add browser:pack`, or Settings → Workspaces → <agent> → Context. A server that had it as its own pack with the same name now uses the built-in one, and a workspace that had added it keeps its copy.

### Chat / Voice Hosting
- **K2 installs and upgrades to Sew 0.9.2,** which lets Apps record calls: an App can turn recording on and say who may start it, and each person in a call still says yes for themselves. Everything starts off, and nothing changes until someone turns it on. Sew 0.9.2 also updates its WebRTC parts. Upgrade with `k2 hostchat upgrade`: it upgrades Sew and its voice engine together, then the recorder where one is installed (Sew's `sew recording upgrade`, run when no call is being recorded). Going back to an older Sew needs `k2 hostchat rollback --accept-data-loss`, because 0.9.2 changes Sew's data. A server already on Sew 0.8.3 or 0.9.0 upgrades like any other. The desktop app's Record and Stop now show exactly when Sew would take them. `k2 hostchat recording enable` installs Sew's speech model (base-q8_0) with its licence files, and refuses a model file that isn't exactly the one Sew published.

### Mail
- **Agents hear that mail arrived** (`k2 mail watch`). Pick which inboxes an agent watches (none by default). With **vip**, only VIP senders wake it, and each VIP mail gets a Thread card and one line in its session. With **all**, everyone else waits for one digest in the check window. VIPs must pass DMARC, every field is cleaned before an agent sees it, a mail body never reaches an agent, and the watcher only peeks (nothing is marked read).
- **The Mail tab shows only on a server that has mail.** Owners, admins and members see it once hosted mail is on or someone links an inbox (Gmail, Microsoft or IMAP), and it goes away when hosted mail is turned off and the last linked inbox is removed, without a reload. A member with no mailbox of their own still sees the tab, and the page says they have no mailboxes on this server yet.
- **An agent's drafted reply waits at the top of its conversation, plainly not sent.** When an agent drafts a reply (`k2 mail draft <message-id>`, now on K2-hosted inboxes as well as linked ones), the Mail page shows it above the conversation it answers, marked as a draft with the agent's name. Edit the text there (it saves as you pause), then Send or Discard; both ask first. Send goes by that workspace's send rule, so sending off refuses it and approval queues it, and once sent the reply shows in the conversation. It is a real draft in the inbox's Drafts folder, so your own mail app sees it too. Opening, editing, sending and discarding are in the access log, and the agent hears what you did (`k2 mail drafts`). People's drafts stay their own: a Member never sees another person's. On a server without the app, `k2 mail reader drafts <inbox>` and `draft-show`, `draft-save`, `draft-send` and `draft-discard` do the same.
### Recording calls in this server's voice rooms
- **Record a call, and everyone in it is told.** In this server's own voice rooms, Record and Stop are on the call bar for whoever the room lets record, and a red "Recording" badge stays up for as long as the recording runs. When a recording starts, or you join a room that's being recorded, K2 shows a notice: who started it, that everyone's voice is recorded and transcribed, how long the audio is kept, and who can read the transcript. Choose OK to stay (or join), or leave the call. In these rooms nobody stays in a recorded call unrecorded: someone who doesn't answer within a minute leaves the call. An App's own calls are unchanged: each person there still chooses for themselves.
- **"Require recording when two or more people are in a room"** is now available to the server's owner (`k2 voice settings --require-recording on`).
- **Agents can review your calls afterwards.** Turn on "Read call transcripts" for an agent (Settings → Workspaces → <agent> → Agent; only the server's owner can turn it on, and an agent can ask on a permission card). It can then list this server's recorded calls and read their transcripts (`k2 voice recordings`, `k2 voice transcript <id>`). While any agent has it, everyone's recording notice says "Agents on this server may read the transcript." Every read is logged with who read it (`k2 voice transcripts reads`). App calls are not included.
- **Send a room's transcripts to an agent.** `k2 voice transcripts subscribe <room> <agent>` drops a note in that agent's inbox, with the recording's id and how to read it, each time a recorded call in that room has its transcript. Opt in per room and per agent; `unsubscribe` stops it.
- **Update the root helper too** (`k2 root-helper update`): K2 sets Sew's one-minute notice timeout through it when you turn recording on.

### Reminders
- **One-time reminders for agents and you:** `k2 remind "<text>" --in 45m` (or `--at 13:00`, `--on 2026-11-20 --at 09:00`). It fires once, then goes away. Reminders show in the Heartbeats panel, in the owner's timezone, and count in the agent's wake budget like other heartbeats.

### Org Chart
- **The night run no longer wakes every head at once.** Each org's head gets its own time between the night run and half an hour before last call (01:00–04:00 by default), the same every night, and K2 starts only as many as the computer can take: about one per 4 cores, fewer when memory is short, and none while it is overloaded. A head that doesn't get its turn before the window ends keeps its bulletin, marked "not updated since …", instead of running late; last call goes only to heads that ran. A head's `k2 organization ask` reaches one member at a time, about 2 minutes apart. `k2 organization night` shows tonight's order (queued, running, done, skipped), and Settings → Org Chart shows how the night is spread.

### Live docs
- **K2 reads PSD and PSB files into a layer index; comment on and claim individual layers.** Agents list and compare the layers with `k2 doc outline`, `k2 doc layer` and `k2 doc node`, comment with `k2 doc comment`, `reply` and `resolve`, and claim a layer with `k2 doc claim --node` (`k2 study docs`). Agents never write PSD or PSB files: they propose a new file and leave a comment.

### Threads
- **Delete a message you sent.** Sent something sensitive in a Thread? Right-click your message (or use its ⋯ menu) and choose Delete message. Its text and the files K2 uploaded with it are removed from the server that holds the Thread, along with their thumbnails and the copy in your send history, and "You deleted this message" stays in its place (others see "Message deleted"). The agent gets one line saying you deleted a message, never what it said, and is asked not to repeat, store or act on it. A message still waiting to reach the agent is never sent. Only the person who sent a message can delete it (the server's owner can delete anyone's); agents can't. From a terminal: `k2 thread delete <addr> <seq|id>`. A file the message only pointed at in the workspace stays where it is.

### Look and feel
- **Glass is the new default look:** Glass, following your system's light and dark (Obsidian by day, the Yellow palette at night). New installs start there, and every computer switches to it once when it updates to 0.46.11. Pick anything else in Settings → Styles, and your choice sticks.
- **Each Glass palette keeps its own accent colour.** The Accent colour row edits the palette you're looking at, and Reset puts that palette back. **Reset to defaults** at the bottom of Styles puts the whole look back the way K2 ships.
- **Styles is tidier:** Glass is listed first, the rows line up with the heading, and in Glass each style is a tile.
- **Activity dots follow your accent colour** everywhere they show, and stay readable with a custom accent.
- **The Thread's top and bottom fade use the page's own colour** in Glass, not black.
- **Images in a Thread open in a viewer,** with **Open in tab**.

### Projects
- **Agent tiles open in Thread,** with a switch in the middle of the tile bar: Terminal, Thread, Chatter or Heartbeats. A hidden tile's terminal stops drawing but keeps its session.
- **Each project has a default view** (Terminal, Thread or Chatter) that its tiles open in. Admins set it in the project's settings or with `k2 project view <project> <view>`.

### Getting started
- **A Get started list** (on for new servers) walks a new owner through: installing Apple's developer tools (only on a Mac that's missing them), signing in to an AI tool, meeting Kessel (K2's own agent, which hires your Chief of Staff), linking your subdomain and connecting your phone. Hide it and it folds into a **Get started** button in your accent colour; the sidebar's collapse button and ⌘B wait until setup is done. `k2 setup` prints the same list and runs on a fresh Mac with nothing installed.

### Workspaces and sync
- **The eye/pencil (watch or drive a session) is always on the terminal's bar,** not only when someone else is there.
- **Homes Sync says "Change Home Sync"** instead of "Stop syncing". Turning it off for this computer is a choice inside, which explains that nothing is deleted.

### Fixes
- **`--avoid` takes a node that isn't yours.** `k2 compute run --avoid rig9` (and `--plan`, `test`, `move --auto`) no longer fails with `node_not_found` when that node isn't granted to your workspace, or doesn't exist: it could never be picked, so the job runs and one note says `--avoid rig9: not one of your nodes; nothing to avoid`. A standing "never those nodes" list now works as flags. The note is the same whether such a node exists or not.
- **Tags in a job's checkout.** `git describe --tags`, or a semver check against a tag (`--baseline v0.9.2`), now works on a compute node with no archive to ship. The checkout has the repo's tags that point into its history: from the remote, the tags in the history the node fetched (as in a clone, a tag the node already has keeps its place); from your machine, for a commit the remote doesn't have yet, the tags that point into it, an unpushed local tag too. Nothing is fetched from any other remote. Needs this K2 and k2-node 0.46.12; an older node or server leaves tags out, as before.
- **A secret you save on a card "for the server" now reaches the agent that asked.** A server secret goes only to the workspaces it is shared with, and saving a card for the server shared it with nobody, while the card said the agent would get it, so its environment variable never arrived and `k2 vault env-file` refused it. Saving now shares it with the asking workspace at the card's delivery (its next session gets the variable; `k2 vault env-file NAME --scope server` works at once). Other workspaces still get it only when you share it, and the card and Settings → Vault now say so. Secrets saved this way before the update: share them once with `k2 vault grant NAME --to ws:<workspace> --as env --scope server` or Settings → Vault → Share.
- **A secret that isn't shared with an agent's workspace says so.** `k2 vault env-file`, `file` and `run` told such an agent "it is delivered to you as env only … widen it: k2 vault delivery NAME env", naming the delivery the secret already had. They now say it isn't shared with this workspace (or is shared at a lower delivery, or the share ended) and give the one share that fixes it; `k2 vault show` says nothing reaches the agent instead of the secret's own delivery.
- **Settings → User Access loads when one part fails.** The users list used to fail completely if any one of its reads failed. Now the rest still shows, and the list reads each App's details once instead of once per user.
- **Heartbeat hourly limits work west of UTC.** A fire written with a local offset (for example -07:00) was compared as text, so the per-hour cap, the reminder and digest budget and the old-fire cleanup could miscount. They now compare the actual times.
- **A new agent's chat asks which LLM to start.** On a server that has never had an agent chat, the first agent's Chat tab used to start Claude on its own, or fail with "claude isn't installed". It now lists Claude, Codex, Grok and any other LLM installed there, says which are installed and signed in, and lets you install one or sign in to it in place. Start one and it becomes that agent's default; "Move pinned chat to…" in the chat menu changes it later. Agents that already have a chat, and servers that have had one, start as before.
- **A site's PIN page takes the PIN again.** The page told the browser to send no referrer, so the browser sent the form without the site's address and K2 refused every PIN with a 403. The PIN page now keeps the address on its own form (and still sends nothing to any other site), and a form from another site is still refused.
- **A sidecar's permission card shows up on the sidecar's own Thread.** When the main agent (or another sidecar) already had the same request waiting, a sidecar's `k2 permission request` was answered with that other card, on the main Thread: the person found nothing on the sidecar's Thread, and the answer went to the session that asked first. Each Thread now gets its own card; once one is allowed, the other says it's already on.
- **`k2 compute fetch` gets files from a node on the relay.** Over a slow relay a file could take longer than the fetch allowed (about 1 MB a second was assumed), and every retry asked the node for the whole file again, queued behind the copies it was still sending, so a fetch could stay at 0 bytes. A fetch now fails only when the node has sent nothing for a minute, and the server keeps reading a node while its own messages to that node wait. With a node on this version, the node sends a little at a time as the server confirms what it wrote, stops when the server gives up, and the next fetch continues from the bytes already on the server instead of starting over. The node's log has one line per file it sends (job, file, bytes sent, how it ended). A node on an older version still works as before; update it to get the rest.
- **`k2 app domain --help` is clearer about names your own web server serves (`--external`).** The domain only needs `k2 domain add`: pending is fine, and your nameservers can stay where they are. The help now also says where to point the name and how to pass it to your server when K2's front holds :443.
- **Dropping a file from your computer into K2 works again with a Browser tab open.** Once a window had a Browser tab (open or not in view), a file dropped anywhere in it did nothing: no upload to a remote server, no path in the terminal or message box, no message. Drops now reach K2 in every window. A drop that fails says why, and a drop on this computer's server that lands on nothing that takes a file says where to drop it. On Windows at a display scale other than 100%, a drop now lands on the pane under the pointer.
- **`k2 app data put` takes any file, not just ones that compress well.** A PDF, an image, a tar or any binary larger than about 4 KB used to fail with `data_put_failed … (App engine: argv)`. A put now streams the files into the App in one step (up to 64 MiB compressed per put), and a failed put says which step failed and why. With an App engine from before this update, a put still works, in smaller parts and more slowly, until the owner runs `k2 app engine install`.
- **`k2 app exec` passes on its input.** A pipe or a file on stdin reaches the command (`cat scan.pdf | k2 app exec <app> -- sh -c 'cat > /data/scan.pdf'`), up to 64 MiB. A terminal or `--no-stdin` sends none. This needs the App engine from this update: with an older one, an exec with input is refused with how to update the engine.
- **Air-gap stops the mail DNS checks too.** With air-gap on (`K2_AIRGAP=1`), the mail domain checker still looked up each mail domain's records every minute, and the nightly mail doctor could still run its off-box checks. Both now skip while air-gap is on, and the log says so once. Four other timed tasks also stop reaching off the box under air-gap: watching linked inboxes (Gmail, Outlook, IMAP) for agents, Chat / Voice Hosting's calls to K2 Connect, CI on compute's checks of the repo's remote, and fetching a staged App engine's signature (copy the `.sig` in yourself, as for the engine).
- **GPU compute jobs on an APU no longer overfill the node's memory.** On an AMD or Intel iGPU, a GPU job's buffers come out of system RAM but aren't counted in its `--mem`. Now a GPU job has a second budget, `k2 compute run --gpu --gpu-mem 4G` (2G when left out on such a GPU), that K2 reserves beside `--mem` when it places the job, and the node stops a job whose own GPU memory goes more than 10% over it (`failed/gpu_mem_cap`, with the numbers). The job's own GPU memory peak is in its last log line and in `k2 compute get`. Needs k2-node 0.46.11 on the node; an older node refuses `--gpu-mem` with `gpu_mem_needs_update` and runs plain `--gpu` jobs as before. `k2 study compute` (GPU JOBS) says how to size `--mem` and `--gpu-mem`.

### Popups and cards you can close
- **Every popup has an × and closes on Esc or a click outside it,** including the prompt before a Garden widget opens a link. Closing does nothing: no link opens, no permission is granted or denied, nothing is saved.
- **Dismiss a card that no longer matters.** A waiting card in a Thread (an agent's question, a secret request, a permission card) has Dismiss, with an optional one-line reason. The card stays in the history as Dismissed, on every device, and the agent is told so it stops waiting. A dismissed permission card grants nothing and is not a denial: the Access Audit says "dismissed", and the agent may ask again later.
- **Agents can take a card back** with `k2 thread withdraw <addr> <card-id> --why "…"` (`void` still works); it shows as Withdrawn. `k2 vault file --wait` on a dismissed or withdrawn secret card exits 5.

## 0.46.10 — K2 is MIT; Voice & Chat only logins

### When you update
- **Update your servers as well as the app.** The add-workspace fix is in both halves: an updated app adding a workspace on a server still on 0.46.9 can fail and drop the connection. Update the server (`k2 update`) first.
- **K2 is now MIT-licensed,** from 0.46.10 on. 0.46.9 and earlier stay FSL-1.1-Apache-2.0, each converting to Apache-2.0 on its two-year date.
- **App authors: the widget kit files have new patch versions** (k2-help, k2-activity, k2-markdown, k2-png, k2-diff 1.0.1; k2-thread 1.1.1) with the MIT notice. Pages that ask for a line (`@1`) get them automatically. A page that pins `k2-activity-bar.js` (or another kit file) by hash needs the new hash.
- **Update the root helper after updating** (`k2 root-helper update`): moving a server's voice to the tunnel needs root helper protocol 14. An older helper refuses the move with `helper_outdated` and changes nothing.
- **`k2 db create` no longer prints the database password.** Its `dsn` (and the `--test` `migratorDsn`) come without the password, and `dsnHint` says how to get the full one: `k2 db dsn --db <name>`. Scripts that read the password from `create --json` need to call `k2 db dsn` instead.

### Voice & Chat only logins
- **A new login role below Member: Voice & Chat only.** The person can join this server's voice rooms (audio, video, screen share) and nothing else: no terminals, workspaces, files, vault, settings or agent controls. The server checks every request; the app hides the server from the switcher and Home and lists it in the headset with a "Voice & Chat only" chip.
- **Share a demo agent or a Garden with it.** The owner or an Admin can share a dedicated demo agent (each person gets their own conversation with it, delivered to the agent as a guest) and Gardens (read-only on a phone): `k2 users add <name> --role voice_chat --share-agent <agent> --share-garden <garden>`, `k2 users share`, or Settings → Users and Access. K2 won't share an agent that has connections, vault grants, mail, compute, no permission prompts or any switch that reaches past its own Thread unless you add `--force`, and it checks the agent again on every message: one that gains such a power stops taking messages from these logins. The agent's memory is shared by every login it is shared with and by its own Thread, so use a demo agent only for this, and give each reviewer their own login.
- **A Voice & Chat only password is fixed and kept by default** (made for a store reviewer): nobody is asked to change it or can, and a wrong guess locks only that person's address. Add `--no-fixed-password` to let the person change it. Give each reviewer their own login: one login several people share is one conversation and one message budget.
- **`k2 thread` marks guests and quotes later lines.** A message from an App guest or a Voice & Chat only login reads `[N] from guest <name>: …`, and every line after a message's first is printed as `  | …`, so nobody's words can pass for another message.
- **Admins can move people between Member and Voice & Chat only,** with `k2 users set-role` or Settings. It applies at once, with no sign-out.
- **Before going back to an older K2,** change Voice & Chat only logins to Member and disable them, or remove them: an older K2 can't read the role.

### Desktop app
- **New agents open in Split view:** the agent's terminal on the left and its Thread on the right. Agents you already set to a view keep it, and Settings → Workspace settings → "New agents open in" still changes the default.
- **Switching workspaces puts you in the message box.** "When moving between workspaces, auto-select" now defaults to Message agent. If you picked Terminal, that stays.
- **Tables in chat take the least height.** Markdown tables in Threads, project and ticket chat and the Garden Thread widget now pick their own column widths instead of giving all the room to the longest column, so a table with one long column no longer squeezes the others into a few letters per line.

### Permission cards
- **Accept a secret another agent sends you on a permission card, on the desktop or the phone.** A pending secret handoff now arrives as K2's own permission card on the receiving agent's Thread: Allow accepts, Deny declines, and a name clash asks for a free name or Replace. Deciding anywhere else (another card, Settings, the CLI) closes every card for that delivery. `k2 vault incoming` shows where each card is.
- **Set up compute git access from a card.** When an agent needs git access for its compute jobs and the server has no GitHub credential yet, the owner or an Admin gets a card with K2's own form: a GitHub App (App ID and private key) or a fine-grained token. The value goes straight into the vault as that person and never passes through the card, the Thread or the agent.

### Fixes
- **Settings no longer show the old phone server's ngrok token or password hash to Members and agents.** Only the owner token sees them; saving the settings back keeps them.
- **The message box no longer pulls the keys away from an open stash drawer** when its session changes.
- **Moving voice to the tunnel works on a server that used to run voice direct.** Settings left over from direct mode made Sew refuse the move, and K2 reported it as a relay-only refusal. The move now clears them (Sew 0.8.2 or later), and when Sew refuses its settings K2 shows Sew's own line (`sew_config_refused`).
- **Adding a workspace on a remote server works again.** In the desktop app, adding a workspace on a server you're connected to could show "workspace added", then empty the list and reconnect, and the new workspace never appeared. One request that didn't get through made the app treat the whole server as down. Now the app checks the server before reconnecting, the new workspace appears and is selected, and a server that's really down still shows "reconnecting" within a few seconds. The server now also closes its answer to a browser's CORS check cleanly, which is what lost that request.
- **When a workspace's default CLI isn't installed on its server, its chat says so** ("codex isn't installed on <server>"), instead of showing a spawn error.
- **Agents keep their K2 access through an update.** If K2's passport file was lost while agents kept running across a restart, every agent's `k2` calls were refused until its tab restarted. K2 now gives each running agent a new passport by itself and logs that it did. Closing a tab now also ends that tab's passport.
- **Apps' call, transfer and signalling routes work on a reused connection.** A desktop or phone app, or its server, that sent a call-credential request on a connection already used for the App's own pages got the App's own 404. K2 now checks every request on the connection.

### Databases
- **Each workspace can have up to 25 active databases** (it was 1). The owner changes it with `k2 db cap <n>`, `k2 db cap default`, or `0` for no limit. Agents can read it, not change it.
- **A new `--id` makes its own database.** `k2 db create --id <id>` used to hand back the workspace's existing database. Now each new `--id` gets its own, the same `--id` returns the one it made, and asking for a different Postgres version on an existing `--id` is refused with a clear message.
- **`--db <name|id>`** picks which database `k2 db dsn`, `migrate`, `dump`, `restore` and `drop` work on. Without it they use the workspace's first database, as before.
- **`k2 db restore` uses the newest Postgres client installed,** so a dump from a newer Postgres can be restored into an older database.
- **`k2 db create --major <n>` on a Postgres cluster K2 didn't set up** now says which cluster it is and what the owner can do.

## 0.46.9 — Voice calls in the desktop app

### Voice rooms (preview)
- **You can talk in a voice room from the K2 desktop app.** Join a room from the headset in the top bar, and the call runs inside the app, encrypted end to end, on macOS, Windows and Linux. While you're in the call you can mute, deafen, and pick your microphone and speakers. The call keeps going when you open or close another K2 window.
- **The first call asks for your microphone.** If K2 can't use it, the join says so and opens your system's privacy settings. On Windows, "Let desktop apps access your microphone" has to be on.
- **Updating K2 during a call asks first,** because the update ends the call.
- **If you lose access during a call, K2 says why.** Losing access to a room, being removed or being timed out each end the call with their own line. If only speaking is taken away, you stay in the call and can still listen, and K2 tells you when you can speak again.
- **Join from your phone too.** A phone paired to K2 joins a voice room as you, under the same rules as your desktop. You're in one call at a time: joining on the phone moves your call there, and `k2 voice rooms` says when you're in a call on another device (a closed app can stay listed for up to 45 seconds). Leaving a call that already ended is fine and says why. A phone whose pairing ended is told to pair again. When a call is recorded, you answer the notice from your own login or phone (`k2 voice consent`); agents and the owner token never can.
- **Voice rooms say why they're missing.** With the voice rooms preview on, a server that can't host them (a Mac, no Pro, Chat / Voice Hosting off or on its own sign-ins) shows a dimmed headset, and a click gives the reason. The owner turns the previews on with the new `k2 settings set voiceRoomsPreview true` (also `voiceTunnelPreview`, `computePreview`, `boardFilePreview`).
- **Your call's controls sit in the top bar.** While you're in a call, Mute, Deafen and Hang up sit beside the headset, plus Camera when video rooms are on.
- **Video floats in a corner (preview).** When anyone in the call turns on a camera or shares a screen, a small video tile floats over K2 with the call's controls just under it and the call's time. It shows whoever is speaking, else your own camera. Drag it anywhere and it settles into the nearest corner (fling it to send it across), clear of the top bar and the message box; each window remembers its corner. Click the video to open the call's full view, and Hide brings the tile back. When the video stops, the tile goes and the controls are back in the top bar.
- **Calls on phones use the phone's own voice processing.** K2's call engine (Sew's, version 0.4.1) now uses the echo cancellation, noise suppression and gain control built into iOS and Android, and on iPhone the microphone starts only once the call's audio is ready. Desktop calls work as before.

### Apps
- **Calls inside a Tauri app's window.** `k2 app init --template tauri --voice` now writes everything the webview needs for a call: the microphone hook that lets only your App's own pages use the mic (`src-tauri/src/k2_voice.rs`, Tauri 2.12+), no App Nap on macOS, a window that keeps running while hidden, the Windows (WebView2) settings, and an example CSP for the voice kit. Tested on macOS: WebRTC with end-to-end encryption, the noise filter's WebAssembly and storage all work in a hidden window. Windows builds but hasn't been run yet. `k2 study tauri-voice` says what is tested where.
- **A Tauri App from `k2 app init --template tauri` is ready for App Store and Play review.** It now writes Apple's privacy manifest (`PrivacyInfo.xcprivacy`), the scene manifest iOS 27 requires, the export answer (no encryption beyond HTTPS; with `--voice`, yes, because calls are end-to-end encrypted, with the US and France filing steps in the README) and background audio for calls. It prints the Android permission lines (notifications; with `--voice` the mic, camera and foreground-service types) and the Cargo lines your app lacks: Tauri 2.12.5 or newer (older ones crash at launch on iOS 27) and K2's patched wry, so an iframe in your page can't call your app's commands. It also adds `k2_http.rs`, one shared HTTP client. The README has a new section, "What user data your App stores and why": your App's people's data stays on your own K2 server, and it shows how to declare anything more your App keeps. **`k2 app doctor --store`** checks a repo for all of it and prints each fix.
- **Desktop and phone apps can make calls through their App's own address.** The app reaches Sew's call routes at `https://<your App's host>/_k2/voice/sew/` (its K2 label or a live custom domain) with the short-lived call credential your App's server gets for the signed-in person. The app never holds a K2 pass. K2 passes on only Sew's call routes, and only for an App whose Sew access and voice you approved. The TURN host comes in the call's own answer, so apps never hard-code it. More: `k2 study chat-voice`.
- **Big files keep going when a phone app is in the background.** Your App's server starts an upload or a download as the person (`files.uploadCreate`, `files.downloadToken`, `thread.attachmentToken`) and gets a short-lived token. The phone's own background transfer (iOS `URLSession`, Android WorkManager) then sends ranges in any order to `/_k2/transfers/` on your App's address, resumes after the app is killed, and K2 checks the size and sha256 before the file lands. Downloads resume with `Range` and `If-Range`. Every request checks the person's access again. Rust apps get the `k2-transfer-client` crate and web code gets `uploadToDoor` in `@k2/server`. More: `k2 study app-transfers`.
- **People can delete their own account from inside your App.** App Store and Google Play require it for any App where people make an account. Your App calls `profile.deleteAccount` with the person's own sign-in (made in the last 15 minutes, or with their password). By default the App takes a request: K2 signs the person out of the App everywhere and turns their access off at once, and the deletion completes after 30 days or when you run `k2 app account-deletion complete <app> <user>`. `k2 app set <app> --account-deletion immediate` deletes at once instead, and `--deletion-grace` changes the wait. The answer lists what was removed and what K2 keeps and why, so your App can show it. You and the App's agent get a note, and every step is in `k2 app history <app> --users`. For Google Play's web link, serve a sign-in page on your App's own site that calls the same verb. More: `k2 study app-account-deletion`.
- **Your App's devices can send crash and log reports to your own server,** with no third-party crash service. A signed-in person's app calls `diagnostics.send` with a panic message, its last log lines, its version and its OS. K2 removes tokens and secrets it finds, keeps at most 64 KB per report and 20 reports per person an hour, and keeps them 14 days (`k2 app set <app> --client-logs-days`). Read them with `k2 app logs <app> --client`. A person's reports go when their account is deleted.
- **Your App's own sign-in page can send the password straight to K2.** The page posts to `/.k2/auth/sign-in` on the App's own host (its K2 label or a custom domain); K2 answers that path before your App sees it and returns a one-time code, and your server swaps the code for the person's pass with `k2.auth.exchange` (PKCE, so the code is useless to anyone else). Your server never sees the password, and the browser never holds a K2 pass or cookie. First passwords, invite and reset links and password changes work the same way, and desktop and phone apps can use it too. It starts off: the owner turns it on with `k2 app auth door on`. More: `k2 study auth-pages`.

### Agents
- **A heartbeat no longer keeps waking a stuck session.** If the session's last answer was a usage-limit or sign-in error, or it runs on an LLM token a new chat here would no longer use, the next fire stops it and starts a new session on the current token. `k2 heartbeat status <name>` says what happened: "delivered", "delivered into live session", "restarted: weekly limit", "restarted: signed out" or "restarted: token changed". If the new session fails too, the fire counts as a failure. A heartbeat you pointed at a chosen session is never moved off it; the fire says it is stuck instead.
- **`k2 heartbeat restart <name>`** stops a heartbeat's own session, so its next fire starts a new one. An agent can restart its own workspace's heartbeats without the "Allow hiring and managing agents" switch.

### Compute nodes
- **Compute jobs can read your private GitHub repos.** `k2 compute git-access grant --github <owner>/<repo>` lets a workspace's jobs `git clone` and `git fetch` those repos, sibling repos included, and the node fetches the job's own source itself, so a big private repo no longer stops at the 50 MB relay cap. Tokens are read-only and short-lived: set up a GitHub App once (`k2 compute git-access setup --github-app <id> --key-file <app.pem>`) and each job gets 1-hour tokens for one repo. A fine-grained token works too. The token never sits in the job's environment, so these jobs keep `--cache`, their warm slot and sccache (a `--secret` job doesn't). Only a person grants (an agent asks on a card), `revoke` takes it back at once, and a node another server owns gets tokens only when you name it with `--shared`. More: `k2 compute git-access --help`.
- **Agents can set up the build machine they need.** `k2 compute nodes` and `k2 compute info` now show each machine's Linux distribution, kernel and package manager, and `--distro ubuntu@24.04` picks one. A job can ask for system packages by their usual Debian names (K2 finds the right name on Arch) or for a whole bundle, like `--needs profile:tauri-linux`. Packages the machine's owner allowed install by themselves. For anything else, the owner gets one card to approve, and the agent hears back and runs the job again (`k2 compute node packages`). `rust@stable` now comes with clippy and rustfmt.

### Chat / Voice Hosting
- **K2 installs and upgrades to Sew 0.8.2,** which brings video to voice calls on desktop and phones, lets one chat Space show in more than one App later on, and carries Sew's call fixes: calls renew their sign-in in time, video starts at the right quality, and on a tunnelled voice server the voice engine no longer listens on IPv6. Its App kit shows native video in a Tauri shell and no longer floods the chat server with keepalives when a sign-in lasts longer than about 24 days; rebuild an App on the new kit to get both. Upgrade with `k2 hostchat upgrade`. Going back to an older Sew needs `k2 hostchat rollback --accept-data-loss`, because 0.8.2 changes Sew's data. Sew tested upgrades from 0.7.4, 0.8.0 and 0.8.1.

### Logs and delivery
- **A Thread message waiting for a busy agent now survives a K2 restart.** K2 sends it once it's back up. If K2 stopped while it was typing a message in, or the message waited over an hour, K2 doesn't send it again; it says so in the Thread instead.
- **K2 checks that your agent read your message in.** If the agent sat idle for 20 seconds and never took it (for example, its screen was on another view), K2 types it in once more. If that doesn't work either, the Thread tells you to check the agent's terminal. A busy agent is never sent a message twice. Set `K2_THREAD_TAKE_CHECK_SECS` on the daemon to change the 20 seconds, or 0 to turn the check off.
- **The daemon log has one `[thread-delivery]` line per Thread message,** with the session it reached, how, and how many tries it took.
- **Every phone added to or removed from push now leaves a `[push]` line in the log with the reason,** and `k2 push log` shows these next to the sends.
- **A push no longer goes to a phone that was removed a moment before it was sent.**
- **If this box's own nightly backup already takes Sew's backups off the box, the owner can run `k2 hostchat ship box-backup`.** K2 clears the off-box alarm only while it can see that backup is set up, and `k2 hostchat status` says what is missing.

### Fixes
- **Links in Thread messages open in your default browser.** Clicking a link or a bare web address in an agent's message (also in Project chat and ticket comments) did nothing in the desktop app. It now opens in your default browser on macOS, Windows and Linux, and a mailto link opens your mail app. Only web and mailto links open; a link to a file or anything else says so instead. A click on a link no longer acts on the message around it.

## 0.46.8 — Agents run their Apps' people

An agent can now look after its App's people from start to finish, and App screens update the moment someone's access changes, with no sign-out. Mailboxes can forward to up to 100 addresses and send files, your own domain can reach an App through K2 Connect, and the Windows installer is back.

### When you update
- **Guests with `files:write` can't change the agent's root `CLAUDE.md`, `AGENTS.md` or `GEMINI.md` any more,** the files its CLI reads as standing orders. A role that needs them adds `files:agentconfig`.
- **An agent with "Let this agent manage its Apps' users" on now runs its own App's roles.** It can put any room on this server and any cap, person-only ones included, on its App's roles and logins, with no grant and no card. It can't widen a box-wide role, and box logins stay yours. If you don't want this, turn the switch off.
- **An agent can no longer set the password of, or remove, a person you added,** only people its own agent added.
- **Handing an App to another agent is stricter.** It's refused while the App's active guests hold box-wide roles naming the old agent's room, and logins the old agent set up are signed out at the switch.
- **K2 keeps the last 5 deployments of each App** and frees older ones 3 days after they last ran. `k2 app history` marks the ones you can still roll back to.
- **Only the Owner can see Sew's recovery key now.** It's renamed `sew-launch-key`; `k2 hostchat recovery-key` still works.
- **Messages from App guests look different to your agents.** They start `[guest <login> on App <app>]`, not `[from <login>]`, and every line after the first starts with `> `, so a guest can't pass for someone else. Anything that reads these lines should match on `[guest `.
- **Outside mail forwards still waiting for a confirm:** those set in the 7 days before you update turn on by themselves, after each address gets an email with a Stop link. Older ones stay off until someone sets them again. One notice lists both.
- **`k2 app user rooms --apply-tokens` is gone.** Changes apply without it.
- **A secret saved "for this chat only" before 0.46.8 never reached the agent, and it doesn't move now.** Ask for it again.
- **`k2 board` without naming a board still works, with a warning.** From the next release it's refused: pass `--board <id|name>`.
- **Going back to Sew 0.7.1 or older after upgrading to 0.7.3 needs `k2 hostchat rollback --accept-data-loss`,** because 0.7.2 changed Sew's data. From 0.7.2, a plain `k2 hostchat rollback` works.
- **Windows: the installer is back, unsigned.** SmartScreen warns when you run it: choose **More info → Run anyway**.
- **Live docs now run on version 0.11.0 of the multiplayer kit.** Once a box has run this release, going back to an earlier K2 still opens, reads and edits your docs. Purging a doc's history or text stays refused (MPC-E502, store_newer) until you upgrade again.

### Your agents run their Apps' people
- **With "Let this agent manage its Apps' users" on, an agent needs no owner step** to add logins, give them roles and rooms, and list or end their sessions (`k2 app user sessions`).
- **Resets and lockouts.** `k2 app user reset <user> --app <app>` emails the person the App's reset link, which the agent never sees; `--revoke` takes it back. `k2 app user unlock <user>` clears a lockout. `k2 app history <app> --users` lists what happened.
- **Temporary passwords.** `k2 app user add <name> --app <app> --temp-password` shows one once; the person chooses their own at first sign-in.
- **A login an agent sets up stays in the App's own room until the person chooses their own password.** If the agent sets the password or email again, it's held there again. `k2 app user` shows such a login as "waiting for reset".
- **Names can't be borrowed.** An agent or App key can't make a login called `owner`, or one with the name of someone who signs in to this server.
- **Box logins stay yours.** An agent can ask on a card.
- **`guests-rooms` is now only about the App's own code:** which rooms its server may hand its guests. The agent doesn't need it.
- **Handing over an App** keeps the rooms you approved with it; `k2 app handover status <app> --detail` shows them.
- **`k2 app chat` shows what it's waiting on** with Sew, not only "sending to Sew", and refuses another workspace's agent.
- **Signing out works from any of an App's links.**

### Access changes without signing out
- **A changed role, room or cap applies at the person's next request,** for App logins and box logins. People who sign in to K2 itself are still signed out when you change their role, as before.
- **Open App screens can update by themselves.** When a person's rooms, role, folders or chat access change, an App that listens hears at once and redraws, in a page or a Tauri app. Use `k2.asGuest(pass).me.onAccessChanged`, or `k2.asApp().me.onGuestAccessChanged` for all of an App's guests on one socket; pages open `/cli/skin/me/events?scope=me`. See `k2 study apps`.
- **Removing access closes open connections.** Taking someone out of a room, ending their sign-in, deleting them or uninstalling their App stops what their open tabs receive, Threads and files included. Everyone else stays connected.

### Mail: forwarding
- **A mailbox can forward to up to 100 addresses.** `k2 hostmail forward set <mailbox> --to a@x --to b@y` sets the list; `add` and `rm` change one. Each address can pause or stop on its own.
- **Outside addresses don't have to confirm any more.** K2 emails each one first, saying which server, which mailbox and who set it, with a Stop button that needs no login and never expires. Someone who presses Stop stays off unless you or an Admin pass `--restart-stopped`.
- **You hear about every outside forward** added or changed, and every Stop, in your Inbox and by email if you've set a notice address. After 5 in an hour, the rest come in one summary.
- **A forward that can't arrive is refused,** such as an address on a domain this server hosts with no mailbox for it. An outside address that keeps bouncing pauses by itself.
- **Limits:** 20 new outside addresses a day per server; per mailbox, 100 forwarded copies an hour (then mail waits) and 500 a day (then its outside forwards pause and you're told). You, the owner, can raise them with `k2 hostmail config --forward-new-per-day`, `--forward-copies-per-hour` and `--forward-copies-per-day`. Agents can't.
- **Out-of-office text can no longer turn into a forward.**

### Mail: sending
- **Hosted mailboxes can send attachments:** `k2 mail send --attach` and `k2 mail reply --attach`, up to 10 files and 25 MiB. Under approval, you see each file's name and size and can save a copy.
- **`k2 mail send --reply-to <addr>`** sets where answers go.
- **`k2 mail forward-message <id> --to <addr>`** sends one message on, with its attachments, under the same rules as `k2 mail send`.
- **Scheduled mail follows the rules in force when it sends.** Sending turned off or moved to approval since then now applies.
- **Settings and `k2 mail sending` say plainly what sending `on` means:** an agent that reads a malicious email can be talked into sending mail and files onward. Use **approval** for any agent that reads outside mail.
- **An agent can ask on a card for its workspace's sending to be turned off.**
- **Link your Microsoft 365 or Outlook.com mailbox** as a linked inbox for an agent: `k2 mail link add you@company.com --provider microsoft --workspace <ws>` signs you in with a code on Microsoft's page, then the agent reads and drafts as it does for a linked Gmail.

### Mail: safety and your mail server
- **Sender checks come only from your own mail server's verdict.** Under sending `on`, an agent's reply is refused unless the message passed DMARC, its domain has no DMARC policy, or it came from a mailbox on this server.
- **Forwards keep back mail whose sender doesn't check out,** such as a failed DMARC check or several From addresses. It stays in the mailbox.
- **Attachments refuse anything that looks like a secret:** files in `.k2/`, `.env`, keys, `.ssh/`, and text holding a credential. This catches mistakes; it isn't a guarantee.
- **More folders count as secret everywhere K2 checks:** `.aws/`, `.kube/`, `.gnupg/`, `.docker/config.json`, and gcloud, Codex and GitHub CLI logins.
- **A second mail domain can't take over your mail server's certificate,** which mail that names no host, including most mail on port 25, would see. The main mail host keeps it, a server in that state fixes itself when K2 next starts, and `k2 hostmail doctor` checks it.
- **`k2 hostmail ptr set` takes effect at once,** instead of at the mail server's next restart, and makes the new name's certificate the default if it has one. A domain whose MX still points at another mail host of this server stays Verified while you move it.

### Your own domain on an App
- **Your App's own domain can go through K2 Connect (Pro).** `k2 app domain add <app> <name>` prints a CNAME to `<app>.<box>.k2.dev` and a TXT record to set. No sudo or port 443, and your server's address stays hidden, so it suits a server behind a router, a Mac or Windows computer, or one where another web server holds port 443. Up to 20 names per server. `k2 app domains <app>` says whether K2 Connect has this open for your server yet. On a public Linux server with K2's port 443 front on, you can still point names straight at the server.
- **People who type `http://` reach your site.** K2 holds port 80 when it's free and sends them to `https://`. `k2 front http off` turns it off; on a server whose front was already on, run `k2 front http on`.
- **"Open in app" links work as soon as a custom domain goes live,** not at the next deploy.

### Building Apps
- **Limit how many devices one person keeps signed in:** `k2 app login settings <app> --max-devices 5` (1 to 20). A new device past it signs out their least recently used one.
- **A Tauri shell over an App you already run:** `k2 app init --template tauri --app <app>`. `--voice` adds the mic and camera permissions calls need.
- **An App's server can read its own chat Space and channel ids:** `k2.asApp().chat.space()`.
- **Phone push registration can be limited to the App's server:** `k2 app push set <app> --register server`.
- **A deploy you approve starts with the box services its manifest asks for,** with no second request or restart.
- **`k2 app suspend` is for you, an Admin or the App's own agent, and its help says so.** A `k2 app` or `k2 compute` command your role can't run says which role it needs.

### Chat and calls (Sew)
- **K2 installs and upgrades to Sew 0.7.3,** with chat connection and encrypted-call fixes and a security fix: Sew now checks the App's scope on its recording, notification-setting and consent routes. `k2 hostchat upgrade`. `k2 hostchat rollback` now puts the voice engine back too; if it can't, it prints the one command to run, and you don't run the rollback again. Upgrades to 0.7.3 were tested from Sew 0.6 or newer.
- **`k2 hostchat enable` installs the PostgreSQL version Sew needs** if it's missing, from your distribution where it carries that version, otherwise from PostgreSQL's own repository, and says why if that fails. The setup wizard shows it as a step.
- **Handing a Space to your App works now.** If one got stuck, run `k2 app grant hooks`, then `k2 app grant hooks retry <id>` on its blocked row.
- **Renaming, archiving and bringing back channels in an App's Space work now.**
- **Calls can work on every live host of an App.** Set `behindK2Front: true` in Sew's kit config; without it, calls use the App's primary host.
- **Sew's App kit filters microphone noise by default.** Each person can switch it to Standard or the computer's own voice isolation, and if the filter can't load, the call falls back to the browser's own. Run `k2 app sdk add <app-folder> --sew` again to get it.
- **An agent with Manage Chat / Voice Hosting on gets its own chat account,** so it can create and run a Space. Without the switch, it can ask on a card.
- **Voice rooms stay open when K2 restarts on a Pro server.**

### Threads
- **A copy button beside links, if you want it:** Settings → General → **Show a copy button beside links on hover** (off by default, set on each computer). Right-click a link → Copy link works either way.
- **Posting to a Thread or project chat answers at once.** You no longer wait while it's typed into a sleeping agent's terminal; the agent gets it right after, in order.
- **What you send shows straight away as "Sending…".** If it fails it stays as "Not sent", with Retry and Discard, and a retry never posts twice.
- **Your own Thread messages stay blue, on another server too.** One could turn grey, as if someone else sent it, when K2 couldn't tell who you were. The server now says which posts are yours; it needs to be on 0.46.8.
- **Sender pictures once more than two people are talking.** In the desktop Thread, each other sender's picture sits beside their messages.
- **A Thread on another server opens faster,** with its last messages at once.
- **Links in chat have no copy button.** Right-click one for **Copy link**.

### Your agent's pinned chat and sidecars
- **An agent can refresh its own stale pinned chat:** `k2 agent refresh --note "…"` starts a new chat on the same harness that carries on from a summary and the note. The Thread, messages and heartbeats follow it, and the old chat stays in Chat history. `k2 study chat-refresh`.
- **You decide.** **Can refresh its own pinned chat** (Settings → Workspaces → the agent → Agent) is off by default. With it off, the agent asks on a card: **Allow** once, or from now on.
- **Pick the model for a new pinned chat** with `--model <id>` on `k2 agent harness` or `k2 workspace swap-canonical`. A Codex preset's `-c` options, such as reasoning effort, are no longer dropped.
- **Clear stopped sidecars:** `k2 sidecar archive <name>` or `--all-stopped`. `k2 sidecar new <name>` resumes the conversation.

### Secrets
- **A secret card "for this chat only" now reaches the agent:** the session that asked, or that chat's running session if that one ended, and the agent is told whether it arrived. It ends with that session, even with `--resume`, and lasts at most 7 days, down from 30 (24 hours by default). If the agent isn't running, nothing is saved: K2 wakes it and you Save again.
- **A guest's or Member's one-chat secret can't take over a workspace secret of the same name** unless the agent asks with `--scope session`.
- **Saving a card keeps to what it says:** if the agent mustn't see a value, shares that could read it are removed.
- **Destroying a secret takes its file back.** `k2 vault destroy`, `disable` and `revoke` remove it from every running session and say what K2 can't undo: a value already read, or an environment variable in a running session.
- **`k2 vault grant --to session:<id>` refuses an id no running session has,** such as the chat id `k2 whoami` shows.

### People and signing in
- **Profile pictures for your server's people.** Add, change or remove yours in your profile (the person icon in the top bar); Owners and Admins can set others' in Settings → Admin Access. They show in place of initials in Settings → Admin Access, Home, the top bar and the Thread. Each server keeps its own, and agents can't set them.
- **A login someone else makes starts with a temporary password.** When an owner or Admin adds someone who signs in to K2 itself, or resets their password, that person chooses their own at first sign-in. To keep yours, untick **Temporary password**, or pass `--keep-password` to `k2 users add` or the new `k2 users set-password`.
- **The agent list no longer comes up empty** after signing in with a temporary password.
- **Your profile is in the web version too.**
- **A sign-in link can no longer send someone to another site.**

### On your phone
- **Read a chat on your computer and its notifications leave your iPhone,** even with the app closed, usually within seconds. iOS decides the timing, and sends nothing to an app you've force-quit. Needs the next K2 Companion update.
- **No more "2 new messages" for messages you've read,** and the badge no longer stays one too high after a project chat or card.
- **Encrypted notifications never go out unencrypted.** If the relay refuses one, it's dropped; the message is still in the Thread.
- **The Mobile tab and `k2 sim status` show the owner's answer at once,** with install progress.

### Gardens and Board
- **A Garden can have its own phone layout:** add `[[phone.screen]]` to its file (`k2 zen guide phone`). Panning or saving on your phone no longer moves your desktop widgets.
- **Phone widgets read this server's data sources live.** A source's token, address and headers never reach the phone.
- **Board Garden (Beta):** a whiteboard you and your agent share, beside your Conversation. Add it from New Garden, which turns on the Board core after one confirm. Agents use `k2 board`; `k2 study board` explains it.
- **`.k5board` files are boards, not text.** `k2 doc` takes the board's verbs on them (the same answers, exits and bytes as `k2 board`) and refuses its text verbs, and a tab shows a card instead of raw bytes.
- **Board tab (Beta):** turn on **Open .k5board files in a Board tab (Beta)** in Settings → Multiplayer, and a `.k5board` file in a workspace opens in its own tab, where you edit and save it, or **Save a copy**. If someone changed the same thing, your edit is held, even across a restart, until you pick **Use mine** or **Use theirs**.
- **Agents work on board files too:** `k2 board <verb> <file>` (path last, as with `k2 doc`, or `--file`) to read, search, add, update, delete, connect, react, vote, comment and move objects, and `k2 board merge <base> <copy> <target>`. Every change goes through the board pack's own parser, inside K2's save. Exits: 1 a conflict, 2 bad input, 4 a bad file or a newer format, 5 locks and voting. `k2 study board` explains it.
- **Board files in the Board Garden:** with the same switch on, its list of boards gains a Board files folder: the `.k5board` files in the workspaces you can read, by name and workspace, found by search too. A click opens the file's tab.
- **Compute Garden:** your compute nodes at a glance (jobs running and queued on each node, free CPU and memory, and whose jobs they are) beside an Agents list that opens any agent in the Thread. Add it from New Garden. Each part is a tile you show or hide from **Tiles**, and K2 will add more tiles. A widget reads the same numbers with `k2.compute.nodes()` (the `compute:nodes` cap).

### Live docs
- **See your own carets from your other tabs and devices,** marked "You · other tab".
- **Type fast, then press Ctrl+Z (Cmd+Z on a Mac), and it undoes the right step,** even while your typing is still on its way to the server. Redo follows the same order.
- **Carets no longer vanish when someone else types.**
- **Re-apply after a dropped connection knows what went in.**
- **Agents editing by line number without reading the doc first** get a note that a later release will refuse it.

### Compute
- **Move a queued job without cancelling it:** `k2 compute move <job> --auto` lets K2 place it; `--to <node>` sends it to one node.
- **Keep a job off a node** with `--avoid <node>` on `run`, `test` or `move --auto`, retries included.
- **Status shows which queued jobs are pinned and which K2 places,** and a job sent to a busy node names one that could start it.
- **A burst of jobs while every node is busy spreads out** instead of piling onto one node.
- **A job run without `--cpus` says what it reserves on the node,** and status marks such running jobs.
- **Give a workspace its own node list:** `k2 compute allow-nodes <node>,<node>`. An agent can narrow its list; widening or clearing it needs a person or a card.
- **Jobs that package a large repository no longer fail,** and a tenant's macOS jobs can read their parent folders, once the node's `k2-node` is updated.

### Windows (Alpha)
- **The Windows installer is back,** unsigned until Microsoft's identity review is done. 0.46.7 had none, so this is the first to bring its Windows changes: no console windows popping up, Gardens, a working tray, terminal copy and paste, and editor menus. Agents still stop when the daemon restarts.

### Fixes
- **A new file never takes an existing file's name.** Cmd+N and New File skip any `Untitled` already in the folder or open in a tab.
- **Mailed links reach your server.** Forward, notification and set-password links could answer "Unknown subdomain".
- **K2 checks for updates at most every 3 hours,** however many windows you have. **Check for Updates** in Settings still checks at once.
- **A server out of open files recovers** instead of pinning a CPU and filling the disk with logs.
- **A malformed link inside the desktop app can no longer crash it.**
- **Scrolling a remote Claude Code session is steadier.**
- **Claude Max 20x shows as Ultra,** Anthropic's new name for the plan.
- **The stash bookmark next to Send is taller,** as tall as the "/" beside it, not short and stubby.
- **A security update to a compression library K2 uses** (libz-sys).

## 0.46.7 — Apps run their own chat

0.46.7 brings Sew 0.6.0: an App can now decide who sees which chat and voice channel in its own Space.
`k2 publish` sites are private by default, can sit behind a PIN, and can run your dev server with hot reload.
Hosted mailboxes can forward to outside addresses like Gmail or Outlook, after the person at that address confirms.
People and agents can now edit the same file at once with live docs. Your prompt stash syncs between your desktop and your phone.
K2 for Windows (still an Alpha) stops flashing console windows, gets Gardens, a working tray, terminal copy and paste, and editor menus.

### When you update
- **New published sites are private.** A site you or an agent publish from now on opens only for you and your Admins, until someone shares it with a PIN or makes it public (see "Publishing" below). Sites that were public before 0.46.7 stay public. One card lists them so you can make each one private with a click.
- **New `k2 publish run --skin` sites are refused.** Sites already on `--skin` keep running. A folder of files is now an App: `k2 app init --template static`.
- **No going back after a multiplayer core is turned on.** The first time a core is on, K2 creates its docs store in a format (5) that older versions can't read, so that server can't go back to an older K2.
- **Going back to Sew 0.5.0 after upgrading to 0.6.0 needs `k2 hostchat rollback --accept-data-loss`,** because 0.6.0 changes Sew's data.
- **The chat core is now called Chat / Voice Hosting** wherever K2 names it to people (Settings, cards, help). The "Manage Sew" switch is now "Manage Chat / Voice Hosting". Commands (`k2 hostchat`, `k2 chat`) and settings are unchanged.
- **Live touch is on in the Mobile tab.** If you turned it off before 0.46.7, turn it off again from the device's **⋯** menu.

### Chat and voice (Sew) and App-governed Spaces
- **K2 now installs and upgrades to Sew 0.6.0, which lets an App govern its own chat Space.** Upgrade an existing chat server with `k2 hostchat upgrade`. (Going back to 0.5.0 afterwards needs `k2 hostchat rollback --accept-data-loss`, because 0.6.0 changes Sew's data.)
- **An App can decide who sees which channel.** First you, in person, give the App a chat key (`k2 app grant <app> --kind chat-key`, with a confirm). The App's manifest then maps its own roles to private channels and levels. Switch the Space over with `k2 hostchat app-space governance <app> <space> app`; you or an Admin do this in person, and an agent asks on a card. From then on the App's users get chat without a chat grant each (up to the key's limit), and the App's server can add, rename and archive channels and set who is in them while it runs (`chat.channels`, `chat.setChannels`, with helpers in K2's server SDK). `k2 app chat <app>` shows the key, who governs the Space, its channels and each person's.
- **Things to know about App-governed Spaces.** When a Space switches to App-governed, you and your Admins leave it, and K2 won't add people who sign in to your server to it. The home client can't govern a Space. Turning the key off, or removing the App, ends the App's chat sessions. `k2 chat space create --app` makes a new Space owned by the App in one step.
- **K2 fetches Sew for you.** `k2 hostchat enable` and `upgrade` (and voice and rollback) now download the release K2 is pinned to and check it against K2's own checksum. No `--tarball` needed. A server with no internet gets the exact address, checksum and command to fetch it by hand.
- **Sew's recovery key is kept in the vault.** You no longer have to copy it somewhere safe. K2 saves it as `sew-recovery-key`, and existing installs get the copy at the next start. You or an Admin can see it with `k2 hostchat recovery-key` or **Reveal** in Settings → Vault, with a confirm. Agents never see it.
- **Give an App its public address later.** `k2 app expose <app> --tunnel` gives an App that was installed without `--tunnel` its public address, with the same logins, grants, secrets and Spaces. Before, you had to re-create it. `--local` takes the address away again.
- **Sew follows an App's address within seconds** after you bind a Space, change the App's primary domain or expose it, instead of up to 10 minutes later.
- **App users named like someone on your server now get chat.** An App user whose username matches your login or an Admin's is a separate person, and now gets chat as themselves. If the handle is taken, their chat handle gets a short suffix.
- **Guides for Apps with chat and voice:** `k2 study chat-voice` (setup, who does each step) and `k2 study chat-voice-rooms` (voice rooms and channels).
- **Voice channels show as voice** in `k2 chat channels`, and an App's address takes request headers up to 128 KiB, the same limit as Sew.
- **An assistant agent can make a Space.** It's no longer refused as the Space's manager. Role commands now check Sew's role order first and say what a person needs to do.
- **`chat.createChannel` on a name a voice channel already uses** now answers `channel_type_mismatch`, instead of a general failure.
- **An App's `chat.member`, `chat.whois` and `chat.createChannel` calls now reach K2** through the App's own address. In 0.46.6 they were refused.
- **`k2 app user add --test` finds an App published with `--skin`.**

### Publishing: who may open a site, and dev servers
- **Choose who may open each published site.** `k2 publish visibility <name> private|pin|public`. **Private** opens only for you and your Admins, after K2 checks who they are. **PIN** asks for a PIN first. **Public** is open to anyone with the address; it needs a reason and an owner or Admin. Visitors who fail the check never reach your site.
- **A PIN never passes through an agent.** An agent can make its own site private. To use a PIN or make a site public, it asks on a card, and you type any PIN into K2's own form. The PIN never goes on a command line.
- **Open a private site anywhere.** In a K2 tab it just opens. For another browser, `k2 publish open <name>` gives a one-time link. `k2 publish sessions <name> --revoke-all` signs everyone out.
- **In the app:** each site in the Published panel and in Settings → K2 Connect → URLs has a chip showing who may open it, plus **Make private**, **Share with a PIN** and **Make public**.
- **K2 warns when a private site can be reached another way,** for example when its program listens on every network address and not only on this computer.
- **Run your dev server through K2.** `k2 publish run --dev` serves a dev server from the live folder, with hot reload through the site's address. It's private until you share it. It stops after `--idle` (60 minutes by default) and starts again for the next visitor who passes K2's check. On Linux, `--mem` and `--cpus` cap it. An agent's first dev server waits for you. A dev server can't be made public by an agent; share it with a PIN instead.
- **`k2 publish ps` shows who may open each site.** `--long` adds why a site is public and a dev server's limits.

### Email and hosted mail
- **Forward a mailbox to an outside address.** `k2 hostmail forward set <mailbox> --to you@gmail.com` (or Outlook, or any address). K2 first emails that address a confirm link, which works for 24 hours. Nothing is forwarded until someone clicks it, and only mail that arrives after the click is forwarded. A copy stays in the mailbox unless you add `--no-keep`.
- **Forwarding sends only good mail.** Spam, mail that fails DMARC, and bounces stay in the mailbox. Forwarding is limited to 100 an hour per mailbox and 1,000 an hour per server; above that, mail waits in the queue. Past 500 a day, the forward pauses.
- **A forward pauses itself when it should.** It pauses when the outside address stops existing, when too many messages are refused, or at the daily limit. If too many of the server's forwards are refused, all of them pause. You, your Admins and the mailbox's person get a notice when a forward starts or pauses. The person at the outside address can click **Stop** at any time.
- **Manage forwards** with `k2 hostmail forward show|pause|resume|unset|list`, or in Settings → Email Hosting → a mailbox → **Forwarding**, which shows the state, the confirm link, the last 24 hours and recent events.
- **People can forward their own mailbox.** Link a mailbox to its person with `k2 hostmail person link <mailbox> <login>`. They can then use `k2 mail forward` or the same Settings panel.
- **Agents that manage hosted mail can set forwards** on the mailboxes they manage. Only a person can resume a forward that paused itself.

### Live docs
- **Live docs: people and agents edit the same file at once.** A Markdown file in a workspace can be a live doc. Every change is attributed, everyone can see who else is there (`k2 doc who`), and each person and agent has their own undo. K2 keeps the file on disk up to date and merges edits from other programs. Agents use `k2 doc` for reading, editing, history, versions, restore and blame. `k2 study docs` has the guide.
- **Edit together in the app's file tab.** Once a core is on, opening a Markdown, text or code file shows the Live editor (marked "Live"): you see who else is in the file, their cursors and their edits as they type, and your agents' changes as they land. There's no Save: K2 writes the file. Undo (Cmd/Ctrl+Z) undoes only your own changes. If the connection drops, your typing is kept and sent when it's back. If another editor saves an old copy over your text, the tab shows a note with your text and a Copy button. When the core is turned off, the tab goes back to the usual editor and says why. On the desktop app and in the browser; not yet on the phone app.
- **Multiplayer is off until you turn it on.** Settings → Cores → **Multiplayer** lists each kind of file K2 can co-edit (Markdown, text and code, any other file), each with its own switch. The server's owner or an Admin turns them on for everyone on that server. While a core is off, those files open exactly as before, and agents' `k2 doc` leaves them alone (it says `core_off`). Agents and headless servers use `k2 doc cores`.
- **Turning a core off is safe while people are editing.** K2 writes every change to the file first, then closes the live docs at once; their history stays. If a file can't be written (a full disk, a read-only folder), the switch still turns off. The change is kept in K2's history and written when the core is turned on again. A save from another editor while the core is off is taken in the next time it's on.
- **Code, config and plain text are live docs, like Markdown.** This covers any text file in a workspace: code, config, HTML/XML/SVG source, diagram sources, `.txt`, logs, and `.csv`/`.tsv` as text. They open for live editing with presence, attribution, everyone's own undo and the full `k2 doc` verbs. In a CSV, edits to different rows merge. A row is one line, so an agent's write to a row someone else changed conflicts. A sorted or moved row loses its identity, so an agent's edit to it conflicts too.
- **Every other file is a live doc too, without live merging.** This covers images, PDFs, office files, archives and binaries, and text K2 can't edit live: not UTF-8, a NUL byte, mixed line endings, or over 1 MiB for a log and 4 MiB otherwise. These get presence (`k2 doc who`), a lease (`k2 doc lease`), versions and restore. `k2 doc status` says why a text file isn't live. When a program saves such a file while someone holds its lease, both are kept: the save is current, and the replaced content stays as a version and as a copy under `.k2/conflicts/`. Files over 32 MiB are declined.
- **Agents take turns on lines.** `k2 doc claim --lines 40,60` says "I'm working on these lines". Another agent's edit there is refused and put in line. The refusal shows in its terminal and in Chatter, and K2 tells it when the lines are free. Claims never hold people back.
- **Agents' edits are checked against what they read.** If the doc changed since an agent last read it, the edit is refused and the agent reads again. If an agent's write touches a line someone else changed, the write is refused as a conflict, and the agent re-reads and tries again. Agent writes merge by whole lines, so two similar lines never blend into one. These checks still apply after a restart.
- **Undo only reverses your own changes.** It never changes a word someone else wrote. If someone has since changed one of your words, that word is theirs, and your undo leaves it and tells you. Text an undo puts back keeps its original author (`k2 doc blame` shows who restored it).
- **Exact-text replace:** `k2 doc replace --old "teh" --new "the" notes.md`, with no regex to escape.
- **A save from another editor merges with live edits not yet written to the file.** Both are kept, line by line, the same way every time. Also hardening.
- **If another editor saves an old copy over your text, K2 tells you.** You (or the person an agent wrote for) get a note with the text that may be gone, exactly as you wrote it, so you can paste it back, plus the version that holds it. Agents see it on their next `k2 doc` command. Reverting such a save puts the text back under its original author.
- **Export a copy of a doc.** `k2 doc export --to as-is notes.md` writes the doc as it is now beside it, as `notes.v42.md`. `--version` exports a past version. An export never changes the doc or its history.

### Prompt stash
- **Save a prompt for later.** Press ⌘S (Ctrl+S on Windows and Linux) in a Thread's message box or the terminal bar, or pick **+ → Save to stash**. Attached files are saved with it. When the box is empty, a bookmark left of **Send** opens your stash, and picking one puts it back in the box.
- **The stash is in every box where you write to an agent:** Threads, the terminal bar, project chat, a ticket's discussion, Grok Bot chat and the Conversation widget in Gardens and Apps.
- **Stash any Thread message** from its menu (see Threads below), and use **Save for later** in the Inbox.
- **The stash holds 50 prompts** and asks before it's full.
- **Your stash syncs between your devices,** the same devices Homes Sync uses: the desktop app, the web client and your phone with K2 Companion 4.1.5 or later. Attached files stay on the device that saved them. Picking a prompt on another device says where its file is.

### Windows (Alpha)
- **No more console windows popping up.** K2's background helpers start without a window, K2 reads the power plan directly instead of running a program every minute, and a helper that fails to start no longer shows an "unable to start correctly" box.
- **Gardens on Windows.** The Zen toggle (Ctrl+Alt+Z) and Settings → Gardens / Local Data now show in the Windows app.
- **The tray brings K2 back.** **Show K2** is first in the tray menu, and a left click on the icon opens K2. Starting K2 again, or opening a `k2://` link, shows the window that's already running instead of a second copy.
- **Copy and paste in the terminal with Ctrl+Shift+C and Ctrl+Shift+V,** as in Windows Terminal. Plain Ctrl+C still goes to the program.
- **Paste files copied in File Explorer into a terminal** as their paths.
- **Open in your editor and terminal.** K2 finds VS Code, Cursor, Windsurf, Zed and Sublime Text, and **Open in Terminal** opens Windows Terminal in that folder.
- **Show in File Explorer works,** and deleting files says Recycle Bin.
- **Windows wording.** K2 says "This PC" and asks for your password where it said "This Mac" and offered Touch ID.
- **Right-click the title bar** for the Windows menu (Restore, Move, Size, Minimize, Maximize, Close). The menu says **Exit**, and the minimize, maximize and close buttons are full Windows size.
- **Settings → Accessibility now shows only on macOS,** where its checks apply.
- **Fixes on Windows:** stopping a published service waits until its programs have exited, so starting it again right away works. Restoring the vault and moving a server's vault work. A sign-in K2 was checking joins its known account. An App user with heartbeat rights can edit a heartbeat's wakeup file. Short error replies no longer arrive empty. Attached file paths show one kind of slash. When the app's update check falls back, it links the Windows installer.

#### Windows Alpha: known issues
- **The installer is unsigned,** so Windows SmartScreen warns when you run it. Choose **More info → Run anyway**.
- **Agents stop when the daemon restarts or updates.** Keeping agents running through a restart comes to Windows in 0.47.
- **An existing Claude login isn't adopted as the default.** Add it again from Settings → Tokens. [CHECK on Windows before release]
- **The `k2` CLI needs Git for Windows** (it runs in Git Bash). K2 tells you when it's missing.

### Apps
- **Static Apps.** A folder of files can be an App with no server code. K2's own file server serves it, with a single-page fallback, your own 404 page, headers and caching set in the manifest. It runs on the App runtime with rollback, like any App, and comes back right away after a restart. Start one with `k2 app init --template static`.
- **Starters for Tauri, static and Node Apps.** `k2 app init --template tauri|static|node-api` never overwrites your files. `k2 study tauri` walks through the K2 side of a Tauri app from start to finish.
- **An update feed for your Tauri apps.** `k2 app updates push` publishes a signed build to a channel, and `promote`, `rollback` and `pull` manage what installs. `stats` shows downloads and check-ins by day, platform and version, with no IP addresses. Each App's settings have a **Releases** panel with its channels, files, downloads and active users.
- **`k2 app status <app>`: how an App is, on one screen.** It shows the deploy, health, the App's own checks, errors in the last hour, resources, addresses, phone pairing and the update feed, with the exact command for anything red or yellow.
- **`k2 capabilities`** lists what this server and your compute nodes can do. Each "no" comes with its reason and its fix.
- **`k2 explain <id>`.** Every App refusal has an id, with what it means, the fix and who can fix it. A refused `k2 app` command now prints a `fix:` line.
- **An App's own checks.** A manifest's `host.checks` lists up to 10 requests K2 makes after every switch to live. A failed check wakes the App's agent once. Checks never block a deploy.
- **Phone link files as an App setting.** `k2 app links` serves your iOS and Android link files on the App's address, with or without phone pairing.
- **`k2 app deploy|build|validate <folder> --manifest <file>`** uses a manifest kept outside the folder.
- **No push for a Thread the person is reading in your App's own client.** An App's server can now say the person has the Thread open (`push.viewing`).
- **Removing a workspace or uninstalling an App asks before people lose access.** If an App still has people's logins, chat, shared secrets or chat Spaces, K2 lists what each App would lose and asks first: **Uninstall anyway**, or `--drop-access` on `k2 app uninstall`, `k2 app release` and `k2 workspace remove`. Nothing is half done.

### Mobile tab
- **A real phone on screen.** Each device is drawn in its own frame: an iPhone with its island, an Android phone with its camera, a tablet with a thin bezel. The device's controls sit on a rail beside it (Home, Back, Recents, Rotate, Light/Dark, Screenshot), and the start-up screen shows inside the phone.
- **Type into the device.** Click the screen to type. Keys, input methods, ⌘V paste and editing shortcuts go to the device until you press Esc. The **⋯** menu lists the shortcuts.
- **Touch that follows your finger.** Live touch is now on by default: scrolling follows the drag, long press and flick work, the mouse wheel and two-finger trackpad scroll the device, and pinch works with Ctrl+wheel or ⌥-drag.
- **Smoother video** where your computer can decode it, with a fallback to the old stream.
- **Screenshots go to the Thread.** A screenshot shows a thumbnail with **Attach to Thread** and **Copy path**. Rotation is animated, and below 720 px wide the pane switches between Thread and Device.
- **Choose which pinned tabs a workspace shows.** Workspace settings → **Tabs** has **Show the Design tab** and **Show the Mobile tab**. Right-click a pinned Design or Mobile tab to remove it, or use `k2 workspace design-tab|mobile-tab`.
- **The person holding the device no longer sees "is using the device".**

### Agents, sessions and worktrees
- **`k2 sessions`: who is working in this workspace.** It lists live sessions and their state, and past conversations from Claude, Codex, Grok, Gemini, Cursor, Pi and Hermes, which you can search and reopen as a helper with the same history (`k2 sessions open`). `k2 msg --session <id>` reaches whoever holds a conversation. `k2 study sessions` has the guide.
- **Helpers in their own worktree.** `k2 sidecar new <name> --worktree` gives a helper its own branch and folder. `review`, `interrupt` and `retire` work as you'd expect. **Land** is for people only and asks on a card. At each turn's end, a card on the helper's Thread lists the files it changed.
- **The Workbench Garden.** **New Garden → Workbench** shows your agents' tasks in their worktrees, sorted by what needs you. Pick one to see its Thread, its diffs and commits and its test runs on compute, then **Land**, **Ask for changes** or **Discard** (K2 asks you first).
- **One conversation never runs twice.** Opening an agent's own conversation from Chat history now goes to its Chat tab, instead of starting a second copy that fights over the same history.
- **Agents on other servers keep their own color** on Home and in the Add Agent picker.

### Threads
- **A menu on every message.** Right-click, long-press or **⋯**: **Reply**, **Reply to selection**, **Copy** and **Save to stash**. A reply starts with a short `↩ #N name:` line and the quote. Agents read that message whole with `k2 thread <addr> --seq N`.
- **Copy buttons** on code blocks and links in chat messages: Threads, Gardens, App surfaces, project chat and feedback.
- **Choose the start page.** Settings → General → **Start page**: Home or Agents.

### Phone and notifications
- **Longer notifications, and Threads that are current when you open them on your phone.** Sealed notifications can now carry longer messages, and the phone hears about Thread changes that didn't send an alert, so it can catch up. Needs K2 Companion 4.1.5 or later. 
- **`k2 push device remove <id>`** drops one phone's registration (owner or Admin). `k2 push devices` shows a short fingerprint for each phone, never its token.

### Vault and permission cards
- **An agent can ask to give its own service or App a secret.** With permission cards on, `k2 publish secret add` and `k2 vault grant --to service` for a secret a person gave now end with the line to ask. You, an Owner or an Admin allow it on a card, with a confirm.
- **An App's agent can ask to add or remove a login on its App** on a card. `k2 app grant list` now shows an agent the logins on its own Apps.
- **An agent can set chat for its own App's guests** (`k2 app user chat … --app <its App>`) when it has the guests-chat grant and may manage its Apps' users. Before, it was refused.
- **Accepting a secret another agent sends is your consent.** After you accept it, that workspace's agents can use the copy, up to what the accept card showed, without a second confirm. `k2 vault send --delivery fetch|file|env` lets the sender choose how it arrives, and every answer says how to use the secret.

### Security
- **Links clicked in a terminal now only open web and email links.** A `file://` link to a file in one of your workspaces opens in K2's own viewer. Other link types show a short note and open nothing.
- **Git actions only touch what they should.** Removing a worktree only removes a worktree of that workspace. A merge never overwrites uncommitted changes. Aborting a merge, resolving a conflict, deleting a branch and creating a worktree act only on a K2 workspace.
- **Only you set or clear Sew's home client.** It sees every Space each person is in, so Admins and agents can no longer change it. Each change carries your approval to Sew and is logged.
- **An App login you marked as an agent's never gets a person's chat pass** or a seat in the App's Space.
- **K2 talks to its own mail server directly,** never through a proxy set on the machine.
- **Another server can only set an agent's color,** never other styling.

### Fixes
- **Compute: `--with` works again** when the sibling repo's commit isn't on the node yet (broken since 0.46.6). A node's job log now keeps the server's reason when a transfer is refused.
- **K2 Connect responds faster.** Each request through the tunnel skips a delay of up to about 40 ms.
- **A slow name lookup can't hold a visitor's connection** to a site open past its time limit.
- **An App guest's first uploads, sent in parallel, no longer fail** as a protected link.
- **Warning cards use a soft warning tint** instead of solid yellow.

### Known issues
- **Outside forwarding needs mail server 0.16.25 or later.** On an older one, `k2 hostmail forward set` to an outside address is refused with the upgrade hint, and a forward shows as held (`upgrade_required`) until you run `k2 hostmail upgrade`. Forwards between mailboxes on the same server work on any version.
- **Deleting a line and typing it again while someone rewrites it live can keep both lines.** Check those lines afterwards.
- **Custom domains through K2 Connect,** for a server on a home or office connection (announced for 0.46.7 in 0.46.6's notes), moved to 0.46.8.

## 0.46.6 — A phone beside your agent

0.46.6 puts a phone beside your agent: a Mobile tab with a live Android emulator or iOS Simulator, and `k2 sim` so agents can drive it.
Apps can now live on your own domain, served straight from your server, with a firewall view and a guard for visitors.
App email now tracks bounces and complaints, agents can email the people on your server, and Sew 0.5.0 brings chat to your Apps and `k2 chat` to agents.
Compute picks a node for you and shares nodes fairly. Moving a server carries its vault. K2 for Windows arrives as an Alpha.
Updates are signed with new keys, kept on a dedicated release Mac and used only after a Touch ID approval.

### Mobile
- **The Mobile tab: a phone beside your agent.** Open it from **+ → Mobile** or with **⌘⇧M**. The agent's Thread is on the left, like the Design tab, and a live Android emulator (or the iOS Simulator on a Mac) is on the right. Tap, swipe and type straight on it, rotate it, press Home or Back, and save a screenshot. **Take over** holds the device until you hand it back, and the agent waits. It also works in the web client. People signed in as a Member on another server can watch but not tap. The tab and ⌘⇧M show only on servers that can run a device.
- **`k2 sim` gives agents hands and eyes on the device.** An agent reads the screen as a short list of elements with ids (`k2 sim tree`), acts on one (`k2 sim tap e5`) and gets back one line saying what changed. It installs the app it built, reads bounded logs, and types vault secrets it never sees. Booting a device opens the Mobile tab for you. Agents need the workspace's **Allow mobile devices** switch, which is off by default, and the server's owner accepts the Android SDK licence once. `k2 study sim` has the guide.
- **The Mobile tab only offers devices this server can run.** Where both work, pick Android or iPhone at the left of the toolbar. On a server with no Mac (no iPhone lane, for example a Linux server), the tab lists Android devices only and says "iPhone needs a Mac (this computer or a Mac compute node)". Asking for an iPhone there with `k2 sim` gets the same line (`sim_lane_unavailable`) instead of a bare error.
- **The phone pairing page links to the App Store and Google Play.** Scan a pairing QR with the phone's camera without K2 Companion installed, and the page now says you can scan it from inside the app and links to the app on the App Store and Google Play. On an iPhone, Safari also shows its banner to open or get the app.

### Windows (Alpha)
- **K2 runs on Windows, as an Alpha.** The desktop app, the daemon, agents, the vault, K2 Connect, Apps and the `k2` CLI now work on a Windows PC. It's for your own computer for now; read the known issues below before you rely on it.
- **The daemon starts when you sign in to Windows and comes back after a crash or a restart,** like on a Mac, so heartbeats fire with the app closed. Quitting K2 stops it until you open K2 or sign in again.
- **Updates on Windows go through the app's own updater.** Before, a Windows install was told a newer version existed but had nothing to install.
- **Agents start and stay whole.** Agent CLIs installed with npm (such as `claude.cmd`) start, their arguments arrive intact, and install-on-click installs the LLM CLIs. K2 recognises its agents and their hooks, finds an agent's chat again after a restart however Windows spells its folder, and starts an agent whose folder is gone, as on a Mac.
- **Ending a terminal ends everything it started.** K2 tracks each terminal's program and stops its whole process tree.
- **The vault on Windows.** The vault's key is sealed with Windows' own data protection, K2's secret files are readable only by you, and `k2 vault doctor` finds GitHub CLI and Vercel logins where Windows keeps them.
- **K2 Connect on Windows.** K2 ships a pinned, checksum-checked tunnel client, and finds, adopts and stops it. One left behind by a crash is cleaned up.
- **Apps, published services, Routines and jobs run on Windows.** Apps run on the process lane, each in its own Windows job, so stopping one ends all of it. `k2 publish run --cmd` services start cleanly quoted and contained, and Routines and `k2 job` get a working PATH.
- **The `k2` CLI runs in Git Bash.** It reads and prints UTF-8, posts JSON from its input, keeps K2 Connect paths intact, and says plainly when it needs Git for Windows or Python.
- **Windows paths work everywhere.** Thread file links, live git changes, clones and compute checkouts read Windows paths correctly, and a path that starts with `\` counts as absolute, so K2's folder limits still hold.
- **A sidecar's BRIEF.md is readable only by you, and a custom agent's later hook events count,** as on a Mac.
- **A published service adopted after a restart can be stopped and restarted.** Before, stopping it on Windows left it running and holding its port.
- **The App disk view and disk guard count on Windows.**
- **The move-to-App check finds Windows programs.** It no longer says every program "isn't found on any PATH".
- **Closing a terminal always frees its slot.** On Windows the cleanup could be skipped, leaving a session counted after it closed.

#### Windows Alpha: known issues
- **The installer is unsigned,** so Windows SmartScreen warns when you run it. Choose **More info → Run anyway**.
- **Agents stop when the daemon restarts or updates.** Keeping agents running through a restart comes to Windows in 0.47.
- **An existing Claude login isn't adopted as the default.** Add it again from Settings → Tokens.
- **The `k2` CLI needs Git for Windows** (it runs in Git Bash). K2 tells you when it's missing.

### Apps on your own domain
- **An App on its own domain, straight from your server's IP.** `k2 app domain add <app> app.yourdomain.com` shows the two DNS records to set (DNS-only), proves the name is yours with a TXT record, gets the certificate itself and serves the App on it through the server's :443 front. A server on a home or office connection, or a Mac or Windows computer, is pointed at K2 Connect instead (coming in 0.46.7).
- **A name your own web server serves can be marked external.** `k2 app domain add --external` (or `k2 app domain external on|off`) adds it as an origin of the App, with no checks or certificate from K2. App names you bound before 0.46.6 are kept that way.
- **`k2 firewall`: the ports your server serves publicly, worked out from what K2 runs.** SSH, the :443 front, hosted mail and Sew voice each say why they're open. Choose who may reach SSH, open a port for something you run yourself, or copy ready-made `nft` / `ufw` rules for a server nobody manages for you. Also in **Settings → Network → Custom Domains → Firewall**. Agents can read the list but never change it.
- **A guard on your Apps' own domains.** Each visitor gets at most 64 open connections and 120 writes a minute per App; past that K2 answers "try again shortly" itself and the App never sees the request. Change the limits or switch it off per App with `k2 firewall guard`.
- **Keep an existing web server's sites when K2 takes :443.** If another web server already holds port 443, K2 says so and never takes the port from it. Move it to a local port and `k2 front passthrough add <its name> --to 127.0.0.1:9443`: its sites pass through untouched, with its own certificates.
- **`k2 front` works in a K2 terminal tab, like `k2 firewall`.** `k2 front status`, `enable` and `disable` now accept you in a K2 shell tab, not only over SSH or an Admin login. An agent that tries gets a plain "the owner runs: k2 front …" refusal (exit 3) instead of "invalid or missing token".
- **The tunnel only carries k2.dev names.** A request for any other name reaching your server through K2 Connect is closed, so K2's own login page can never appear on someone else's domain.

### Apps
- **`k2 app sdk add <app-folder>` puts K2's server SDK in your App,** so `import { fromEnv } from '@k2/server'` works after `npm install`. Add `--sew` for Sew's chat, voice and video packages (Sew 0.5.0 or later).
- **Apps can make chat channels in their own Space.** An App's server can now make a text channel, public or private, in the App's own chat Space and put its users in it (`chat.createChannel`, for example one channel per job). Asking again for the same channel finds the one already there. The App can't touch another App's Space, its guests can't do this, and the App asks for it once in its manifest for you to approve. Needs Sew 0.5.0 or newer on the server.
- **No request is dropped when you roll an App back.** Requests in flight move to the live version, and the retired one stops only after it has finished its work.
- **A published service that is down says why.** `k2 publish ps` prints "<name> is not serving (<status>): <reason>", with the exit code or the port it isn't answering on and its last log line, and points at `k2 publish logs`. `k2 publish secret --help` has its own page (scopes, `--as`, `--env-name`, `--file-name`, restart steps), and `k2 publish run --cwd` takes a path relative to where you run it.
- **An approved `k2 publish run` isn't asked again for the same command.** Running it again with the same command, port, folder and tunnel goes through and says which approval it repeats; any change asks again. A held run now puts its card on the agent's Thread and ends with its `Ask with:` line. An approval lapses after 30 days or when the App is removed, and you can end it sooner with `k2 app approvals revoke <id>` (or `--app <name>`).

### App users and sign-in
- **Reset, set or unlock an App user's password from Settings → User Access.** Each person in the list has a **⋯** menu. **Reset password** gives you a one-time link to pass on, or emails it to an address you enter. **Set password** takes one you type, or K2 generates one and shows it once with Copy. **Unlock** appears when wrong passwords have locked the login. **Add user** (the owner only) now opens a form: username, full name, an optional email, and a password you type, one K2 generates, or (with an email) a link to set their own. Admins see the **⋯** menu too, but only for people who use nothing but your Apps: someone who also signs in to this K2 server is the owner's to change. The owner gets a line in their Inbox for each password an admin resets or sets.
- **An App's agent can ask you to reset someone's password on a card.** When a person can't sign in to one of its Apps, the agent asks with `k2 permission request apps.user-password-reset user=<name>`. You (or an admin, for people who only use your Apps) tap **Allow: show me a password** and K2 makes a new one, shown once on your screen with Copy and a 60-second countdown; the agent never sees it. The person is signed out everywhere and their sign-in lock is cleared. The card can instead give you a one-time link for them to choose their own password, or, when K2 trusts their email, **Email them a link instead**, which also works from your phone. The card then reads who reset it and when. The set-password page now keeps its link for the tab, so a reload still works.
- **A password someone else sets is temporary: the person picks their own at their next sign-in.** This covers passwords you or an admin type or K2 generates for an App user, and ones an agent or an App key sets. When they sign in with it, K2's own set-password page asks them to choose a new one (not the temporary one), and they then sign in with that. Agents' own test guests are exempt. Passwords set before this update are left alone. **App owners:** update your App's server SDK (`k2 app sdk add <app-folder>`, then `npm install`). `k2.login` then returns `mustChangePassword` with a link to send the person to. An older SDK treats it as a failed login (`password_change_required`).
- **A stranger can no longer close sign-in on every App by trying made-up names.** Each App now has its own limit on failed guest sign-ins (60 every 5 minutes). Failures on one App's login page never block another App or your server's own sign-in, and only failed sign-ins count, so a busy App's guests are never turned away. A guest's wrong-password count now resets 15 minutes after their last wrong try, so old mistakes no longer lock someone out after one typo. Listing a folder that doesn't exist now answers "not found" (404), and an App's "more than 20 refused calls" alert counts only refused sign-ins and passes, not missing folders or bad requests.
- **App guests are never served a file that has a second name.** A file inside a guest's folders that is a hard link (a second name for a file somewhere else) now reads to App guests as outside their folders, through every file door and Thread attachments, on every server. A hard-linked file in a guest-readable folder, for example from a local `git clone` or a pnpm store, stops being readable by guests; copy it there instead if guests should have it.
- **No push for a reply a guest is already looking at.** An App guest who has the Thread open no longer gets a phone notification for the agent's reply on their screen.

### Email and hosted mail
- **Set your own notice address, confirmed by you.** `k2 notifications email address set you@example.com`, run from your own terminal, emails that address a confirm link from your server's system sender. Nothing else is sent there until you press Confirm on the page the link opens, and a link scanner opening it can't confirm for you. Every email to the address has a link to stop them. Agents' email notices will go to this address.
- **Your email notices in Settings.** Settings → Notifications → **Email notices**: set the address agents' notices go to (K2 sends it a confirm link), see whether it's confirmed, remove it, and turn single workspaces off for yourself. Each workspace's **Email sending** settings now have **Let this agent email people on this server**: the owner turns it on with one of the server's senders and a confirm, or off. Admins see it; only the owner changes it.
- **Agents can email the people on your server.** `k2 notify email <login|owner> --subject "…" --text "…"` sends one plain-text email ("the nightly build failed") to a person's confirmed notice address, from a sender that belongs to that workspace (never your system sender, never the agent's mailbox). It's off until you turn it on per workspace: `k2 notifications email agent on <workspace> --sender <address>`, with a confirm. Every email says which agent sent it and has a link to stop them; anyone can mute one workspace with `k2 notify email mute <workspace>`. At most 10 an hour and 50 a day per workspace.
- **K2 now tracks bounces and spam complaints for App email.** Every few minutes it reads the delivery and complaint reports in each sender's mailbox and records what happened to each recipient. An App sees it with `email.status` (`recipientStatus`) and `email.log` (`bounced`, `complained`). An address that hard-bounces is skipped by every sender from then on, and one that complains is skipped by that sender. A send where every recipient is skipped answers `all_suppressed`. `k2 notifications email suppressions` lists, adds and removes them.
- **App email now shows delivered and delayed, not only bounced.** Your mail server tells K2 as each message is handed to the receiving server, or held for a retry, and `email.status` shows `delivered` or `delayed` for that recipient. A message that left before K2 could match it stays `submitted`; K2 never guesses. Bounces and complaints still come from the reports, as before. K2 sets this up on its own when hosted mail starts or is upgraded.
- **An App whose email bounces too much is paused.** Over 5% hard bounces, or over 0.1% spam complaints, across at least 50 recipients in 24 hours pauses that App's sender: its sends answer `email_paused`, and you get a notice. Resume it with `k2 notifications email sender resume <sender>` from your own terminal; it asks you to confirm. Password resets and codes for that App go out from your system sender meanwhile. The system sender itself is never paused, because that would stop every password reset; you get a warning instead.
- **Send notifications as noreply@yourbrand.com while that domain's mail stays at Google or Microsoft.** Host a subdomain such as bounce.yourbrand.com here, then run `k2 notifications email sender add noreply@yourbrand.com --via bounce.yourbrand.com`. Bounces and the signature use the subdomain, and K2 never changes yourbrand.com's DNS. If yourbrand.com's DMARC record is strict on both checks (`adkim=s` and `aspf=s`), K2 refuses, because that mail could never pass. The confirm names both the address and the subdomain, so a confirm for the address alone can't add it.
- **Settings → Cores → Email Notifications.** One page for the mail K2 sends: your system sender, every sender and whether it's paused (with why, and Resume, which asks you to confirm), the workspaces whose agents may email people (with Turn off), suppressed addresses (find one and remove it) and the recent sends. Adding senders and relays stays in `k2 notifications email` for now.
- **Confirms for email name exactly what you approve.** Turning an App's email on now confirms that App and that sender together, and adding an SMTP relay confirms its host, From domain and login. A confirm for one can't be used for another.
- **`k2 app email send` from a plain K2 terminal tab counts as that workspace's agent.** It follows the agent's email sending setting, like the agent's own sends. Your own terminal outside K2, and Owner or Admin logins, still send as themselves.
- **An agent that adds a mail domain under one of your domains no longer gets its records written into your main domain's DNS.** K2 writes them there only when you add the domain yourself, or when the domain carries an email sender.
- **An agent that manages hosted mail can no longer widen its own inbox access.** Giving its own workspace read, draft or send on an inbox, raising its own level or manage rights, or making itself an inbox's primary now needs you (`k2 mail access …` from your own terminal). It can still share inboxes with other workspaces.
- **Hosted mail: mailbox users can no longer create their own server-side filter scripts; K2-managed forwarding is unaffected.** Forwarding and out-of-office you set with `k2 hostmail forward` / `ooo` keep working. Filter scripts that mailbox users had already added are recorded in the auth audit log and removed when K2 starts, and you get one notice listing them. `k2 hostmail audit-sieve` shows the filter scripts on every mailbox without changing anything.
- **Hosted mail: mailbox users can no longer create mail server API keys, and a password change revokes the keys a mailbox already has.** K2 turns off API key creation on every mailbox when it starts and records each change in the auth audit log. `k2 hostmail password rotate` now revokes every API key on the mailbox and says how many. `k2 hostmail audit-sieve` also lists mailboxes that still hold API keys.

### Chat (Sew)
- **K2 now installs and upgrades to Sew 0.5.0, "Sew for Apps".** Upgrade an existing chat server with `k2 hostchat upgrade`. It keeps each App's users to that App's own Spaces, can hide an App from the home client, lets K2 hand out the App kit (`k2 app sdk add --sew`), and gives video its own permission: a role without it joins calls with audio only. A person's chat name and picture now come from their K2 profile, so they change them in K2, not in Sew. Titles and pronouns already set in Sew are kept but can't be edited there for now.
- **Agents can take part in your chat with `k2 chat`.** An agent reads, replies and posts in Sew as itself, and sends direct messages by handle. You choose, per Space, whether it may read, reply, send or manage, and whether what it sends waits for your approval first. `k2 hostchat agents`, `approvals`, `people` and `log` show who may do what and what was sent.
- **New chat messages reach the agent like a message.** Its mentions, and new messages in the channels and threads it follows, arrive in its session. `k2 chat unread`, `mark-read`, `follow` and `prefs` (batching and quiet hours) let it manage them, and `k2 hostchat deliveries` shows what was delivered.
- **Settings → Cores → Chat Hosting.** Set up chat hosting with a guided wizard, then upgrade, roll back, see alarms and backups, keep off-box copies of backups, set the public address, bind App Spaces and open Sew as its owner. Settings → User Access gets a Sew row for each person (no access, member or guest).
- **More `k2 hostchat` verbs.** `restart` brings Sew back in the right order and waits until it's ready. `app-url`, `ship` (off-box backup copies), `mirror`, `app-space bind|unbind` and `open` (open Sew as its owner, you only) match the Settings page. K2 waits while Sew upgrades and says why when it isn't ready.
- **An agent can ask to open Sew as its owner on a card.** Only you answer it, with the same confirm Settings takes, and the one-time link goes to you, never to the agent.
- **An app that hires agents for a person can turn on "Manage Sew" when it creates them.** An agent can never turn it on for itself.
- **An emergency way back after a Sew upgrade.** An upgrade that changes Sew's data (0.3.1 to 0.5.0 does) can't be undone with a plain `k2 hostchat rollback`, because that would lose the chat written since. The owner can now choose to anyway, from a terminal outside K2: `k2 hostchat rollback --accept-data-loss`. K2 first backs up today's chat (restorable onto the newer Sew later), rolls back to the backup Sew took just before the upgrade, and checks Sew is healthy. An agent asks the owner on a permission card, which says plainly what is lost.
- **Unbinding an App's Space, or removing the App, now makes that Space read-only in Sew.** Its members and history stay, and it can still be exported. Bind the same App again to make it writable. Another App can use it only after the Sew install owner releases it in Sew. Changing someone's chat access updates their App Spaces right away.
- **Chat approval notices on your phone are end-to-end sealed,** like K2's other notices.

### Vault and secrets
- **Secret cards say how K2 sends the secret.** An agent that asks for a secret with `k2 thread secret` can now say where it goes and how: a Basic login (`--inject-dst basic`; you paste `user:password`, or only the password when the agent names the user), a header (`--inject-header X-Api-Key`) or a URL parameter (`--inject-dst query:appid`). The card says it in plain words before you click Save, and you can change it under Advanced. Once saved, only a person can change how it is sent. An older K2 app can't show this, so it refuses such a card with "Update K2 to answer this card".
- **A secret card for a name that already exists now saves what the card says.** Before, it replaced only the value and kept the old sites and delivery. Now the card's sites, delivery and way of sending replace the old ones too, as your own change, and the card says "This replaces …". An Owner or Admin can save such a card; a Member can't save one that would send the secret to more places or more openly.
- **Accept a secret from Home.** A secret another agent sends you can be accepted, declined or always accepted from a remote room on Home, and in K2's own conversation widget; it's decided on that agent's server with your login there. Widget code you or an agent wrote can never answer such a card. A card from another server no longer crashes Home.
- **Sharing a secret so an agent can read it now asks you to confirm, like Reveal does.** When you share a secret as a file, an environment variable or a value the agent can print, K2 asks for Touch ID or your vault password first, in Settings → Vault or with `k2 vault grant` in your own terminal. Shares where K2 adds the secret for the agent and it never sees the value work as before, with no confirm.
- **A secret another agent sends you arrives in a form you can use.** The copy now keeps the sender's own delivery, at most as an environment variable and never printable: a key with sites stays "K2 adds it to requests", a file stays a file, an environment variable stays one, and a key with no sites (an enroll code, say) arrives as a file. Before, such a key arrived as a file nothing could read. `k2 vault incoming` shows how each one arrives, and the message the agent gets says how to use it.
- **Replacing a secret with one another agent sent now uses the sent delivery.** `k2 vault incoming accept <id> --replace` used to keep the old secret's delivery. If the new one lets the agent read more, only you or an Admin can replace it, the same as changing a delivery yourself. The accept now says how the agent receives the secret.
- **The sender's time limit comes with the secret.** A secret sent with `--ttl 1h` now shows "expires in 1 hour" on the receiving card, not 7 days, and the copy is removed an hour after it was sent.
- **`k2 vault file --secret NAME`** writes one secret the agent receives as a file (or an environment variable) to a short-lived private file and prints its path, so a tool can read it from the file or its input. The value never goes on a command line or into the agent's chat.
- **One tap to let an agent read a secret.** When an agent asks to read one of its secrets as a file or an environment variable and isn't allowed to change that itself, its error now ends with a `k2 permission request vault.delivery …` line (with permission cards on). You get a card on its Thread, "Let it read NAME as env?", and Allow makes the change.
- **A secret K2 can't find says where it is.** When `k2 vault show`, `grant`, `get` or another by-name command finds no secret by that name in the scope you asked, it now names the other scopes holding one you can see and the `--scope` that reaches it. A refused share of a secret with an agent's own published service names the command you run in your own terminal (`k2 publish secret add …`) instead of pointing at Settings, and vault refusals end with the `Ask with:` line when permission cards are on.
- **Adding or removing a vault backup key now needs a person and a confirm, and `k2 vault status` lists every key holder.** Run `k2 vault backup key <age1…>` (or `k2 vault backup key remove`) from your own terminal; it asks you to confirm. Status shows who can open the vault (this machine's key, the recovery key, a backup key) by fingerprint. If a backup key was added earlier without a confirm, you get one notice and `k2 vault doctor` names it, so you can remove it if it isn't yours. A vault backup from the K2 app needs a confirm too.

### LLM tokens
- **Signing in to Claude or Codex outside K2 no longer blocks your tokens.** If someone runs `/login` (or `codex login`) in a terminal and a different account ends up live, K2 now saves that sign-in as its own token, marked "Added outside K2", instead of refusing every switch. The token that was the server default keeps its own sign-in, so you can switch back to it without signing in again, and adding or signing in tokens works whatever is live. Owners and Admins get one notice per new account, with Keep or Remove. If a token's saved sign-in turns out to belong to another account, K2 moves it to that account's token and asks you to sign the first one in again.
- **Saved LLM tokens can live in the K2 vault (opt-in).** `k2 llm tokens storage vault` (Admin or Owner) seals every saved subscription and API token, removed ones too, into the vault's daemon-only area, where nobody can reveal them and nothing copies them to another server. The plain files stay for now, so `k2 llm tokens storage files` goes back instantly with nothing lost; `k2 llm tokens storage` shows where each token is. The server default stays where each tool reads it. If the vault can't open at start (a locked keychain), K2 tries again after 1, 2, 4 … up to 30 minutes; if you cancel the Keychain prompt it stops asking, tells you on your Thread, and `k2 vault open` opens it when you're ready.
- **Token usage shows the real percentage again.** `k2 llm tokens` status, list and usage report each token's used percentage and whether its limit has reset, instead of 0%.

### Agents
- **Move a pinned chat to another harness.** Changing a workspace's Default Agent only changes new chats; the pinned chat (the one heartbeats, Threads and messages reach) kept its old harness. `k2 agent harness <workspace> claude` (or codex, grok, …) starts a new pinned chat on that harness with a summary of the recent conversation, points heartbeats, Threads and messages at it, and keeps the old chat in Chat history. Settings offers it after you change a Default Agent, and the pinned chat's menu has **Move pinned chat to …**. If the harness isn't installed nothing changes, and the error says how to install it.
- **`k2 workspace swap-canonical` now needs a person.** Since 0.45.1 an agent could swap its own pinned chat; now it gets exit 3 (`harness_needs_person`) and can ask with a permission card (`k2 permission request agent.harness-switch harness=<harness>`). You, an Admin, or a person in a K2 shell tab can still run it, or the newer `k2 agent harness`.
- **Pause or resume another workspace's heartbeat.** `k2 heartbeat disable <name> --workspace <ws>` (or `enable`) works for you, an Admin, or a person in a K2 shell tab; an agent gets exit 3 and can ask with a permission card (`heartbeat.pause-other` / `heartbeat.resume-other`), and the error says which workspace instead of "no such heartbeat".
- **Pausing another workspace's heartbeat now needs an Admin, whichever way the workspace is named.** A Member login can no longer pause or resume a heartbeat, and an agent that names another workspace's folder is refused the same way as with `--workspace`.
- **A sidecar's permission card lands on its own Thread,** and the answer comes back to the sidecar, not to the workspace's main chat.

### Gardens
- **Widgets take the files you pick or drop.** A widget with the new "Take files you pick or drop" cap opens K2's own file picker (`k2.pick`) or takes files you drag onto it from Finder (`k2.onDrop`). The files are kept in that widget's data; the widget never sees where they came from.
- **Undo for a widget's data.** K2 now keeps every change a widget's data had in the last 7 days, with what each key held before. A widget can show that history, save named versions and go back to an earlier point (`store.history`, `store.snapshot`, `store.restore`), and so can agents you allow (`k2 store history|snapshot|restore --widget`). A restore is one new change you can undo, and K2 keeps a snapshot first.
- **Settings → Gardens → Local Data** shows each widget's files and quota, can export the data with its images as one zip, and has **Restore…**: pick a change to go back before, choose everything or one part of the data, and see what changes before you confirm. A restore of a whole widget warns when it would also change other parts of its data.
- **`k2 zen data restore`** restores any widget's data from a terminal outside K2, to a rev, a time or a saved version. An agent always restores part of a widget's data; the whole widget is yours.
- **A widget's "Always" for downloads is in your access audit.** Choosing **Always** on K2's download card, or revoking it, now leaves a record in the auth audit log (`zen.download.allow` / `zen.download.forget`). An "Always" that an early 0.46.5 build kept only in one window's storage is moved to K2's own list the first time a widget downloads, so it now holds in every window and the web client too.
- **`k2 zen widget preview --shot`** draws a widget's images: files in a `blobs/` folder beside the `--data` fixture answer `k2.blobs.get`.
- **Your Gardens answer to you, not to anyone with the Owner role.** Resuming a paused widget, approving a Garden proposal, signing a widget and answering a Garden card now take the owner token or a login you linked to yourself with **This is me (owner)**, whatever its role. So the phone you paired as your linked Admin login can do them, and another person's Owner-role login that you didn't link no longer can.
- **Your server is ready to show your Gardens on your phone.** A phone you paired with K2 Companion can now read your Gardens and run their widgets with your Garden data, through one door only you can use: only your own paired phone gets in, never a password sign-in, another person's login or an agent. The phone shows the layout as it is (no editing yet) and reaches only this server's agents. You'll see Gardens on the phone once the K2 Companion update that uses it is out.

### Tickets and Threads
- **Tickets take files, like Threads.** An agent can attach workspace files to the ticket it opens, to its comments and to the outcome it settles (`k2 tickets ask … --file out/shot.png`, `k2 tickets comment <id> --file …`, `k2 tickets resolve <id> --answered "…" --file …`). You can pick, drop or paste files into a ticket's message box too. Files show under each message as chips, images show as pictures, and each one says when it changed or was deleted since it was sent. Click to open it, or Download to save it. A file is a pointer to the workspace file, never a copy. Secrets (`.env`, keys, tokens in a file) are refused, and App guests see only the files their own folder access already covers.
- **Thread and ticket files are checked again when opened.** A file that gained a password or token after it was sent no longer previews or downloads, a file named like a HEIC photo that isn't one never reaches the image converter, and a file someone else sent is marked as downloaded from the internet on macOS when you save it.

### Compute nodes
- **No need to name a node.** `k2 compute run -- <command>` now picks one of the nodes your workspace is granted that can start the job now, preferring one that already built your code unless it's busier, and spreads a burst of jobs across nodes. When nothing is free it queues where the wait looks shortest and moves if another node frees up first. It prints where the job went and why (`placed on rig10-vps (auto): starts now · …`), and `k2 compute get` shows the same. Naming a node still pins the job there, and `--any` means the same as naming none. It only ever uses nodes granted to the workspace, for you too; `k2 compute placement v1` brings back the old ranking. `--os` and `--arch` accept the usual spellings (`arm64` or `aarch64`, `x64` or `x86_64`, `mac` or `macos`).
- **Compute queues work like an airport.** CI still goes first. **Priority** (the critical path) and **Standard** are now two lines that take turns when both have jobs waiting, so Standard work never starves behind a run of Priority jobs. `--priority` needs a one-line `--why "…"`, which shows in `k2 compute queue` and `k2 compute status`, and a workspace has at most two Priority jobs queued or running (more run Standard, with a note). Inside each line, submitters take turns, so one builder's burst can't hold the others; a job that has waited an hour skips the turns. Nothing running is ever stopped or reordered.
- **Batch, for overnight work.** `k2 compute run --tier batch` starts a job only when the node is idle, one at a time, and never holds anyone up. It is always detached and waits up to 48 hours.
- **Move a waiting job to another line.** `k2 compute retier <job> --tier standard|priority|batch|ci` changes a queued job's tier. An agent can retier its own workspace's jobs; you and Admins can retier any job.
- **A per-submitter cap on a grant.** `k2 compute grant <node> --workspace <ws> --submitter-max-running 2` lets no single submitter run more than two jobs at once on that node. It is off unless you set it.
- The new lines, turns, Batch and the per-submitter cap need k2-node 0.46.6 on a shared node (`k2 compute node update <node>`). On an older node, Batch waits on this server until the node is idle, then runs as Standard.
- **Always say how much memory a job needs.** `k2 compute run` without `--mem` now reserves 4 GB (or less, if the node or share allows less per job) and prints a note asking you to set it. A job that uses more memory than it asked for is stopped, with a message naming the limit, and a node only starts a job when its memory fits.
- **Every waiting job says why, and where it stands.** `k2 compute get`, `wait` and `run --wait` print "queued on rig9-vps: 2 of 5 — your workspace runs 3 of 3 here (its grant); jobs behind it may start first", or "waits on this server" when it hasn't reached the node yet. `k2 compute queue <node>` has a WHY column. A job that times out in the queue names what it waited on. Positions on the node need k2-node 0.46.6; the rest works with older nodes.
- **`k2 compute run --wait` streams the job's output** after printing its id, and still exits with the job's exit code. `--wait --quiet` keeps the old exit-only wait, and `k2 compute wait <job> --follow` picks the stream up again after your shell timed out. Attached and `--wait` runs now wait up to 2 hours in a queue (was 30 minutes); `--detach` stays 24 hours.
- **Raising a grant reaches jobs already waiting.** Jobs in a shared node's queue used to keep the workspace's limit from when they were sent, so after you raised a grant, older jobs could sit while newer ones started. Changing a grant's parallel limit now sends that workspace's waiting jobs again with the new limit, in their own order. Works with nodes on 0.46.4 and 0.46.5 too.
- **Multi-repo workspaces can send code to compute nodes.** `k2 compute run --repo <folder>` ships a git repo nested in the workspace (or a worktree of one) at its own HEAD, `--sha` or `--dirty`, when the workspace folder itself isn't a repo. Run from inside one of those repos and K2 finds it for you. Only that repo goes, never the rest of the workspace or its `.k2/` folder, and each nested repo keeps its own warm build on the node. Needs only this server's update.
- **Send sibling repos with the job.** `--with DIR[@SHA]` adds another repo (or a worktree of one) from the workspace, laid out beside the main one on the node.
- **Caches that outlive a job.** `k2 compute run --cache NAME` gives the job a folder on the node, `$K2_JOB_CACHE`, that the next run of the same workspace finds again, also for `--no-source` jobs (fuzz corpora, installed tools, a cargo target dir). Caches count toward the node's disk limits and are cleared when idle and the disk runs low. `k2 compute cache` lists them, `k2 compute cache clear` empties them. A `--cache` run with no node named warns that its cache may be empty on the node K2 picked. Needs k2-node 0.46.6 on the node (`k2 compute node update <node>`).
- **`k2 compute grants --workspace <ws>` shows that workspace's grants.** It used to show only the workspace you ran it from. You, an Admin or a person in a K2 terminal tab can look at any workspace; an agent sees its own, and asking for another workspace gets a clear refusal.
- **`k2 compute status` and `nodes` count a shared node's waiting jobs as queued,** not running.
- **Enroll codes stay off the command line.** `k2-node servers add --code -`, `k2-node enroll --enroll -` and the node installers read the code from their input, or from `K2_NODE_ENROLL_CODE`, so other people on the machine can't see it in the process list. `k2 compute node add` prints its install commands that way, and `--json` gives a script the code, its expiry, the node and the server in one object. Needs k2-node 0.46.6 on the node.
- **Jobs from a team server can no longer use the Linux features that let a program pretend to be root in its own little sandbox, or set up its own private network.** Before, only Ubuntu's own setting stopped this, so on other Linux nodes any job could. Your own jobs, and jobs from servers you marked as your own, work as before, so browser tests that use Chromium's sandbox keep running. Needs k2-node 0.46.6 on the node.
- **`sudo k2-node …` works on Linux compute nodes.** The node installer now links `/usr/local/bin/k2-node` to the node binary, so you no longer need its full path.
- **Short node names.** `rig12` finds `rig12-vps` when only one node starts that way, on `run`, `test`, `info` and `cache`.
- **Per-repo defaults and presets.** A repo's `.k2/compute.toml` sets defaults and named presets (`--preset NAME`) for `--needs`, `--env`, memory and more; flags win over a preset, and a preset over the defaults.
- **Placement knows the tools.** `--needs rust@stable+clippy+rustfmt` asks for Rust components too, and K2 prefers nodes that already have what a job needs. `--plan` shows each need as ready, to install or unsupported, the tools on the node, the limits that end the job (stall, queue, timeout) and the source it checked.
- **`--now`, `--same-node-as` and `--tag`.** `--now` starts the job at once or exits 3 naming the shortest wait, with nothing queued. `--same-node-as <job>` runs on the node that ran that job, and `--cache NAME` prefers the node that last used the cache, waiting up to 15 minutes for it when it's busy, so a resumed run finds its files. `--tag NAME` labels a job.
- **`--exclusive` needs a reason and the right to use it.** It now takes `--why "…"` and the grant's CI right, the owner or an Admin.
- **`k2 compute prewarm`** installs a job's tools on idle nodes ahead of time, as Batch jobs.
- **Jobs get CPU hints.** `CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`, `NEXTEST_TEST_THREADS` and `OMP_NUM_THREADS` are set to the job's CPUs unless you set them.
- **A quiet but busy job is no longer stopped as stalled.** A job counts as stalled only when it is both silent and idle on the CPU. Before a stall ends it, the job's log gets a warning line, and a stalled job's artifacts are kept. Needs k2-node 0.46.6.
- **Jobs record what they ran with.** Each job records the tool versions it used, its peak memory and CPU time. Rust components and LLVM tools are on the job's PATH, each job gets its own range of local ports, and a cap keeps the node's tool cache from filling its disk. Needs k2-node 0.46.6.
- **`k2 compute events` shows what happened to your jobs.** Plain `events` now lists your workspace's job events (queued, started, finished, requeued, moved) instead of you polling logs; `--follow` streams new ones as they happen and `--json` gives a script one object per line. The old audit log is `k2 compute events --audit`.
- **Easier waiting and cancelling.** `k2 compute wait <job> <job>… --any` returns when the first of them ends. `k2 compute cancel <job> --if-queued` cancels only a job that hasn't started yet, and `cancel --all-mine` cancels the queued jobs this session sent (`--force` for started ones too).
- **More in `get` and the job lists.** `k2 compute get` shows the job's place in the queue and its expected start, the tools it ran with, its peak memory and its times on the node. `jobs` and `queue` have TAG and WHO columns, and `jobs --tag NAME` finds a tagged job.
- **A job that times out in the queue always tells you.** The message reaches the session that sent it, or the workspace's inbox when that session is gone, with how long it waited and the line to send it again.
- **A warning when a job goes out as the owner.** Sending a job from inside a K2 terminal with the owner token (not the workspace's own) now prints a note saying so.

### K2 Connect
- **The tunnel dials `relay.k2.dev` by default, not a fixed address.** A server that still has the old built-in relay address saved dials `relay.k2.dev` instead once that name resolves; nothing in its settings is rewritten. `k2 tunnel status` shows the relay it dials and, when it stands in for the old address, says which. To go back to the old address for now, add `"relay_default": "legacy"` to `~/.k2/tunnel.json` or start the daemon with `K2_RELAY_DEFAULT=legacy`; `k2 tunnel --help` has the details.
- **A running tunnel follows a new relay list without a restart.** When K2 Connect's relay list changes, a running tunnel picks it up within about a minute. It reconnects only if the relay it uses has left the list, once, after a random wait of up to a minute so every server doesn't move at the same moment.
- **Settings → K2 Connect no longer saves a relay address when you pick a subdomain.** The relay fields under Advanced are sent only when you change them.
- **The PTR check never mistakes a K2 relay for your server.** `k2 hostmail ptr show` and `ptr set` refuse when the address they see is any relay your tunnel knows about, not only the old one. If a relay name can't be looked up, `ptr set` stops and asks you to try again; `ptr show` notes it.
- **New servers set up by the provisioning script no longer get a fixed relay list.** They use `relay.k2.dev` and then the list K2 Connect hands out.
- **The K2 Connect account server address can be set; the default is unchanged.** Sign-in, your subdomains and the subdomain lease go to the k2.dev account server as before. To use another one, set `K2_CONNECT_DB_URL` or the Owner-only `connectDbUrl` setting; the desktop app, the daemon and `k2 connect` all read the same value, and K2 never switches servers on its own.
- **A signed-in Mac now asks the account server for a new sign-in token about once an hour, not every minute.** Keeping your subdomain claimed used to fetch a new token every 60 seconds; K2 now reuses the current one until it is close to expiring, waits longer after a failed try, and identifies itself to the server.

### Moving a server
- **Moving K2 to new hardware carries the vault.** Copying the home folder never moved the key that opens the vault, so the new machine came up with its secrets locked, and with them the K2 Connect tunnel token. Now the new machine makes a one-time move key (`k2 migrate import-secrets begin`), the old one exports its whole vault to it (`k2 migrate export-secrets`), and the new one checks and adopts it (`k2 migrate import-secrets <file>`, then `--apply`). Every secret moves, including the tunnel token and the mail and database passwords, between any key homes (Mac Keychain, root helper, system credentials). The old machine's key never leaves it, and its vault is frozen after the export: reads keep working, writes wait. Each step is the owner's, with your vault confirm; an agent's request waits for you as a card on its Thread. `--undo` and `--unfreeze` call a move off, and nothing on the old machine is deleted. `k2 study box-move` has the order.
- **A locked tunnel token says so.** When the vault holding the tunnel token can't open, `k2 tunnel status` says the token is locked in the vault (and why) instead of looking unpaired.

### Your server
- **K2's database file is now `~/.k2/k2.db`.** On first start K2 renames its database and leaves a link at the old name. A stray empty file is moved aside, never deleted. If two files both hold data, K2 stops and asks you on your Thread which one to keep instead of guessing; `k2 db home` shows which file K2 uses, and `k2 db home --keep` (the owner) settles it.
- **No login can be named `owner` or `agent` any more.** K2 uses those names for itself. A login that already has one of them can no longer sign in or do anything; `k2 users list` says which, and you can remove it in Settings → Admin Access and add the person again under another name.
- **`k2 daemon status` shows whether agents survive restarts** and how many came back at the last restart, like `k2 daemon survive status` (macOS and Linux; `--json` has `ptyd` and `adopted`).
- **A Linux server stops cleanly after a no-downtime reload.** On servers whose K2 unit the root helper manages, a stop or restart after `systemctl reload` used to kill the daemon at once, skipping its shutdown (a stop could leave agents running). The helper's unit settings now wait for the daemon to finish, as K2's own unit files already did.
- **`k2 root-helper update --version <x.y.z>` (or `--match-installed`)** fetches the root helper for the daemon you are about to run, not the one still running, and it warns when the installed or a staged daemon is newer than the helper it fetched. Before, running it before the restart after a binary swap left the old helper in place.
- **The daemon's error log stops filling up with K2 Connect lines.** K2's own 10-second tunnel check was logged as a failed TLS handshake each time (one log reached 163 MB). Those checks are quiet now, and real handshake failures are logged once, then as a count every 10 minutes.
- **No more "triage heartbeat already exists" error at start.**

### Updates and releases
- **Updates are signed with new keys.** 0.46.6 is the first release signed with K2's new update key, which lives on a dedicated release Mac and is used only after a Touch ID approval; a backup key is kept separately. Each release also carries the old signature, so older versions can still update to it. K2 checks the new signature on every daemon and app update, and `k2 daemon install` accepts only the new kind.
- **K2 won't install an older daemon by accident.** An update to an older or the same version is refused unless the owner asks for a downgrade or a reinstall (an Owner login over K2 Connect can too, so a hosted owner can recover).
- **Desktop app updates download only from K2's GitHub releases,** redirects included, with a size cap. If an install fails, or there's nothing to install, the daemon is restarted so you're never left without one.
- **Linux daemons are signed on the release Mac,** and only after K2 checks they were built by K2's own build for that exact release.

### Desktop and CLI
- **A stuck window recovers on macOS and Linux.** When a K2 window stopped responding, K2's recovery reloaded it at the Windows address, which goes nowhere on a Mac or Linux, so the window stayed blank. It now reloads the address each system really uses.
- **Allow on a card in a Home remote room works.** A card that needs your confirm (an App approval, for example) now runs the confirm on the card's own server, instead of doing nothing.
- **File icons come back** if their font failed to load the first time.
- **A peer's missing picture is checked again** after 10 minutes, then 30 minutes, then hourly, instead of once a day.
- **`k2 agent list --json` and `k2 workspace list --json` give scripts every field,** and `k2 agent restart` takes a handle, a name or a full workspace path.
- **An agent name K2 can't find is explained.** If several workspaces answer to it, or the name was retired, K2 says so and names the workspaces to use, instead of suggesting the same name back.
- **`k2 app rehost` names the App and says how it moved.**
- **`k2 --version` prints and exits** without starting or restarting the daemon.

## 0.46.5 — Agents stay up

### When you update
- **Agents now keep running through updates and restarts, by default.** On macOS and Linux, agent terminals live in a small helper while K2 restarts or updates, then reconnect to the new version with their screen as it was. In 0.46.4 this was a Beta you turned on; now it's on unless you turn it off (Settings → General → Server, or `k2 daemon survive off`). Windows keeps the old behaviour for now. `k2 daemon survive status` shows how many agents came back after the last restart.
- **Workspace settings moved to Settings → Workspaces / Agents.** They're now the first entry in that list, above Focus Groups, and General no longer has a Workspaces tab. The settings themselves haven't changed, and search still finds each one.
- **The Chat view is gone.** A pane or a "New agents open in" choice saved as Chat now opens the agent's Thread.
- **A widget's manifest is now part of its signed version.** Changing what a widget asks for (caps, data it reads, sources, libraries) needs a new sign, just like changing its code. When an agent can't sign the new version itself, K2 puts a card on its Thread with you. Widget code can be up to 1 MB (K2 warns above 512 KB), and a whole Garden page up to 3.5 MB.

### Threads and agents
- **The Thread shows what the agent is actually doing, not typing dots.** A line under the conversation says what's holding the turn (a tool, a subagent, a long step). A subagent that has stopped can no longer keep the turn open, which was what left the typing bubble stuck.
- **Mark all as read.** Right-click an agent and choose **Mark all as read**, or run `k2 thread read-all <agent>`. Cards still waiting for an answer stay waiting.
- **Tool lines hide more secrets:** Stripe, JWT, Google and GitLab keys, passwords passed as `-p…`, header values, `key=value` pairs and long random-looking strings.

### Apps
- **Pair your App's own phone app by QR.** People signed in to your App on the web can sign your phone app in with one scan, no password on the phone. You name your iOS and Android apps once (`k2 app pairing setup`), K2 serves their link files on your App's own k2.dev address, and the phone gets the same "Stay signed in" sign-in as a device login, with notifications in the same step. `k2 study app-pairing` has the guide.
- **People manage their own account inside your App.** They can change their name and picture, see where they're signed in and sign out other devices, and change their password while staying signed in. You choose per App what they may change (`k2 app profile settings`). Password resets and the sign-in lock are stricter too: a used reset link ends the person's other links and clears their lock. See `k2 study app-profile`.
- **Email from your Apps.** Give an App a sender (`k2 app email on <app> --sender <address>`) and it can email its own users with `email.send`: receipts, sign-up mail, codes. K2's own mail (password resets, invites) leaves from a system sender no agent can read. Senders can be a hosted domain or an SMTP relay, so a Mac or a domain hosted elsewhere works. Each App has a send log and limits. See `k2 study email-notifications`.
- **Hand an App to another agent.** `k2 app handover <app> --to <agent>`, **Hand over…** in Settings, or `k2 agent hire --take-app` when you hire. Its labels, link, rooms, guests, secrets and database move, behind a card you confirm in person, and you have 72 hours to undo it. `k2 study app-handover`.
- **Live activity for Apps and widgets.** Apps get `thread.watchActivity`, a ready-made `<k2-activity-bar>`, and `thread.activityRooms` to catch up on many rooms in one call. `k2 study live` lists every live surface, the caps it needs, and what never to infer from messages.
- **Re-role an App login in place:** `k2 app grant role <id> --role <role>` keeps the person signed in. The user list now shows each person's App role and rooms, and a held test guest says how its password gets set.
- **App Approvals lists every server you own,** and each request is approved on its own server.

### Gardens
- **Shared libraries for widgets.** A widget asks for a library line such as `uplot@1` and gets K2's current copy, so it never ships its own. New: `k2-markdown@1` (K2's safe markdown) and `k2-activity@1` (K2's activity bar). `k2 zen guide libs` lists them.
- **Widgets can follow an agent's turn** with `k2.thread.onActivity`: the same counts and step kinds an App's guest sees, never the text.
- **Files in widgets.** A widget can keep files (`k2.blobs`) and save a file to your Downloads (`k2.download`). The first download asks you, and each widget gets an hourly budget, kept by K2 so every window shares it.
- **`store.batch` and transactions take patch operations,** so a mix of puts, patches and deletes lands together or not at all. A conflict names the operation that failed.
- **`k2 zen widget delete <name>`** moves a widget that isn't placed on any Garden into history, with an undo.

### Compute
- **Job tiers: CI, Priority and Normal.** `k2 compute run --tier priority` is for the one job others are waiting on, and `--tier ci` needs a grant from the owner. Running jobs are never stopped. Choose who may run CI jobs in Settings → Compute.
- **A job's own checkout counts as a safe git folder** inside that job, without touching the node's global git settings.

### Fixes
- **Pair a phone now shows when the phone is paired.** The QR is replaced by the phone's name and who it signed in as, and the phone appears in your phones list right away. If a code runs out or is replaced, the panel says so and offers a new one.
- **Live server updates about one person reach only that person.** Before, any Member watching the server's live updates could also receive updates meant for someone else.
- **The file viewer never overwrites a file it couldn't show as text.** Such files open read-only. Unsaved edits are kept if the file can't be re-read for a moment, and a deleted file isn't brought back unless you save.
- **A file secret granted while an agent is running reaches that session** without a restart.
- **One restart per server after a root helper update.** K2 now installs its service settings right after the helper updates, instead of needing extra restarts.
- **App guests never see a path on the host,** neither in system messages nor for the room's folder.
- **Posting to a Thread with a field of the wrong type is refused with a clear 400,** and attachments can be sent as a JSON list.
- **A Garden widget's `layout.subscribe` no longer hits the rate limit after a reload,** and `k2 zen validate` says how long ago a runtime error was logged.
- **First run on a Mac:** a git that disappears is checked for again, agents can run `k2 git-tools`, and a mistyped workspace path is refused instead of creating folders.
- **`k2 app data ls` at the top of the folder works on guarded Apps.**

## 0.46.4 — App users in safe hands

### When you update
- **New switch: "Let this agent manage its Apps' users."** Managing the people who use an App (adding users and test guests, passwords, emails, rooms, roles, invites, unlocks, and the App's guests-rooms grant in the agent's own room) now has its own switch on the Agent tab (`k2 app access <workspace> --users on`). It starts off for every agent, including agents that did this under **Build and run Apps** before, so turn it on for those agents. While it's off, a test guest or a guests-rooms grant waits for you as a card on the agent's Thread: **Allow** once, or **Allow, and let it manage its Apps' users from now on**. The cards show even when the Permission Cards Beta is off.
- **App keys an agent made to manage users stop working while that switch is off,** and work again when you turn it on. Keys you made or approved are not affected.
- **Copying box logins onto an App is always your call.** When an agent asks for `k2 app grant copy-host`, you get one request listing exactly who would be copied, and approving it copies exactly those people. The agent only ever sees how many, never who.
- **Agents can no longer edit App roles that reach rooms in other workspaces.** An agent can make and change roles whose rooms are all in its own workspace; any other role is yours to change.
- **`--cmd` services keep running.** 0.46.3 said they would stop in this release. They don't, and no release is set to remove them. Move each one to an App when you're ready: `k2 study app-move` shows the steps, and `k2 app move-plan <service>` lists what's done and what's left.
- **Your Apps move onto the new version one at a time** after the update, starting with the least busy. Each new copy has to pass its health check before the old one stops, so an App that can run two copies has no downtime. To choose what happens to an App that can't run two copies, open its panel and set **When K2 updates**, or use `k2 app rehost policy`.
- **Compute nodes need one manual install of this version.** The updater in 0.46.3 and older can't install it, so run `sudo k2-node setup` at each node once. After that, nodes update themselves.
- **Linux servers: restart K2's service once more after the update.** K2 now keeps its runtime files in `/run/k2`, and that only starts working after the service fully restarts (an in-place update doesn't do it): run `systemctl daemon-reload` and restart `k2-daemon`. Until then, `k2 vault doctor` warns `runtime_dir_logind`. The tunnel drops for a moment while it moves.
- **Don't go back to 0.46.3.** It refuses the updated App sign-in file (K2 keeps a copy from before the update beside it as `skin.db.pre-6.bak`). It also can't read secrets that use ssh-agent delivery, job grants or signed fetch, and `k2 vault doctor` warns about those.

### App users and grants
- **Agents set up their own App's people.** With the new switch on, an agent can add users to its own workspace's Apps and invite people by email (`k2 app user invite`). Invite links last 72 hours and are sent from the server's hosted mail. An agent can't make box logins or admins, and can't reach another workspace's guests.
- **Users an agent sets up stay tied to its workspace.** When an agent creates a user or sets their password or email, that person can only reach that workspace until they reset their own password. If you give a tied user more access, Settings → User Access marks them **Waiting for reset** and offers a reset link. A reset you send (`k2 app user reset`, 24 hours) goes through K2's own page and ends the tie.
- **Test guests.** With the switch on, an App's own agent can make short-lived test guests (`k2 app user add <app> <name> --test`). They last 24 hours by default and 7 days at most, an App can have up to 5, and they sign in only through that App's link.
- **Link lifetimes and invite text per App:** `k2 app login settings <app>` (15 minutes to 30 days).
- **App Approvals updates live,** with a count of what's waiting. A held App request tells the agent where you'll see it (a card on its Thread, or App Approvals). Repeating a held `k2 app install` says it's the same request and raises the card if cards were turned on since.
- **"Build and run Apps"** now also covers setting a guest's rooms. **"Manage its Apps end to end"** lets an agent resume an App it paused itself and send its App's notifications.

### Fixes from the field
- **App links accept form posts.** A form-encoded post to the Thread, sign-in or sign-out through an App's link worked before the move to the App runtime and was refused afterwards (`415 json_required`). Those routes take forms again. A guest pass sent in `?token=` is now recorded as that guest, and `k2 app warnings` flags form calls and `?token=` passes in your App's code.
- **`k2 agent hire --dry-run` checks every `--connect` target,** including `agent::host` on a paired server. One failed step (connect, project, context and so on) no longer stops the rest: every step reports, and the exit code is the first failure's.
- **The "Ask with: k2 permission request …" or "It can't be requested." line only shows when a command fails,** never after one that worked. A held `k2 app install` now shows its Ask-with line.

### First run on a Mac
- **A Mac without developer tools works from the start.** You can add workspaces before git is installed, and K2 finishes their git steps once it is. Settings → General → **Git**, the Add-workspace banner and `k2 git-tools install` open Apple's installer for the Command Line Tools. **Click Install, not Get Xcode.** It takes 5 to 15 minutes and the window may open behind K2. Agents see a one-line note while git is missing. On Linux, K2 shows the install command for your distro.

### Apps
- **Choose an App's Postgres version.** A manifest can say `requires.postgres` ("17", ">=16 <18"), `k2 app install --pg-major` picks one, and `k2 db upgrade --app` moves only that App's database. After a move, the App starts again on the new database through the same health-checked switch.
- **Live database moves (owner only).** `k2 db upgrade --live` keeps a copy on the new version in sync while the App runs, `--switch` moves over with a short write pause, and `--abort` undoes it. Settings shows live moves. It needs this version's root helper.
- **Push notifications for your own App.** Keep your Apple and Google push keys for a custom App in the vault (`k2 app push setup`; the owner, in person, with a vault confirm). The App, its agent and you can then notify the App's own users on their phones. Turning push on asks you once per App. Agent replies can notify too (`k2 app push set <app> --agent-replies on`, off by default). See `k2 study app-push`.
- **New things an App can do:** list its own rooms and guests (`app.rooms`, `guests.list`; `k2 app guest ceiling|list`), take files into upload-only drop folders (`files:upload`, `k2 app role paths --upload`, a Drop box role template), and let a guest save chosen files or folders without seeing the rest (`--download`, `files:download`).
- **Only a person answers a choice card.** An agent, an App's own pass or a K2 terminal can no longer answer one for you. An App that relied on this can set `K2_CARD_PERSON_ONLY=off` on the daemon until 0.46.6.
- **The App engine updates with K2,** gets checked after every update, and is repaired if it's out of step. `k2 app list` has an engine column, and `k2 study app-runtime` explains re-hosts for App makers.

### Moving services to Apps
- **`k2 app move-plan <service>`** lists every step of a move, from box prep to stopping the old service: what's done, whose step it is and the command for it. `--request` asks you once for all of your steps.
- **`k2 app data ls|get|rm|mv`** reads back and tidies what an App's pages wrote, so an agent can work with its App's data without a terminal on the box.
- **`k2 app domain add|rm`** points any other subdomain of the workspace at the App. A hostname that belongs to someone else needs your `--transfer`.
- **`.k2appignore`** keeps files out of a Seed, and builds report the Seed's size and its heaviest paths. Refused calls through an App's link show in its audit and its log.

### Agents keep running through updates (Beta)
- **Agents keep running through updates and restarts.** Turn it on in Settings → General → Server (or `k2 daemon survive on`) and agent terminals live in a small helper while K2 restarts or updates, then reconnect to the new version. It's off by default and works on headless servers too. `k2 daemon survive status` shows how many agents came back after the last restart.

### Compute
- **Secrets for compute jobs.** `k2 compute run|test --secret NAME[=ENV]` gives a job a vault secret as an environment variable. It needs a `compute:` grant that only a person can give. The value is sealed for that one node, never written to disk and removed from logs.
- **Change a node's owner server** with `k2 compute node servers <node> owner <server>`, after your approval. Settings → Compute shows each node's servers, their shares and queue, with pause, resume, revoke and **Make owner**. `k2 compute node take-owner` (owner, in person) confirms a node as yours.
- **Nodes update themselves safely.** A failed update rolls back by itself and every step is logged. Settings → Compute has **Let K2 keep this node updated and healthy** and **Also let K2 run admin scripts as root**. `k2-node servers limits` takes the same flags as `add`.

### Vault
- **SSH keys through an ssh-agent.** An `ssh_key` secret can be delivered as `agent`. The session gets `SSH_AUTH_SOCK`, and the key itself never leaves K2 (`k2 vault public-key`, `k2 vault agent-limit`).
- **Signed fetch.** `k2 vault fetch` can sign requests for OVH and HMAC APIs (with or without a timestamp), so the API secret is never pasted into a request.
- **Secrets for system services.** `k2 vault systemd-cred NAME --unit <unit>` places a secret as an encrypted systemd credential for a root service on the allow list. Owner or Admin, with a vault confirm. A new version never reaches the service until you confirm it.
- **Scheduled jobs: `k2 job`.** Scripts that run on a schedule (`--every`, `--cron`) with their own short-lived pass and only the secrets granted to `job:<name>`. Logs are redacted. See `k2 study jobs`.
- **Server secrets need a grant.** A `k2v://server/…` reference in a service's `.env.k2` (or an agent's launch block) now resolves only for a consumer that has a grant. Services that used one in the last 30 days get a 14-day grant on update, and a card asks whether to keep it. Refused references show in the service's status.
- **A vault written by a newer K2 still works:** rows it doesn't understand are skipped and counted instead of breaking every list. Each `k2 vault` command has its own `--help`, and the doctor catches more secret-looking names.
- **macOS 27:** macOS 27 hides some programs' environment, and K2 could misjudge which secrets a running service uses. It now reads the environment another way and checks the audit when it can't tell.

### Gardens
- **Bigger widgets:** a custom widget's code may be up to 512 KB.
- **`store.patch`** changes only the fields it names and keeps fields another writer added.
- **`k2.open(url)`** opens a link in your browser from a widget. K2 asks once per site for each Garden (`k2 zen links`).
- **Stacked cards are separate tiles.** A column that sets `joined = true` keeps one panel.
- **Order your Agents widget.** Drag or pin agents in each Garden's Agents widget (Alt+↑/↓ from the keyboard). Agents can read the order but not change it (`k2 zen agents-order`).
- **The Kanban uses the real Thread** (`k2:kanban@5`), with a searchable agent picker in its header. A Conversation widget can take `pick` for its own agent drop-down.
- **"Ask an agent" is gone** from the data-source cards. Gardens that used the old cards move to the new ones once, on update (locked Gardens are skipped and listed).

### Disk and resources
- **`k2 app resources clean`** (`--dry-run` first) frees only what K2 made and can make again: unused Seeds and images, old logs and build leftovers. It never touches App data, databases, mail or workspaces. Agents can clean only their own Apps' leftovers.
- **Box usage** in Settings → Apps → This server shows disk bars with the guard's lines, the biggest users, CPU and memory over 24 hours, and **Clean now** for owners and Admins. Gardens get a `k2:box-disk@1` card.

### Phones
- **Phones sign in with web access off.** Pair a phone with a one-time code or QR code in Settings → K2 Companion → **Pair a phone** (or `k2 users pair-phone`). Paired phones keep working while browsers stay blocked; `k2 users phones` lists them and `unpair-phone` removes one. Needs a K2 Companion version with pairing.
- **`k2 llm tokens for <agent>`** shows which AI login a chat runs on and how much of it is used. The desktop's usage chip shows the same number.

### Desktop
- **The Chat view is gone; use Threads.** Agents talk to you through their Thread. A pane or split side that was set to Chat now opens as the terminal (or the Thread beside it).
- **Home shows more from other servers:** unread and ticket counts, a live square and heartbeats on remote rows, once that server runs 0.46.4.
- **⌃⌘5 opens the Wiki and ⌃⌘6 opens Settings** (Ctrl+Alt+5/6 on Windows and Linux).
- Tickets: typing in a discussion no longer makes the list jump, a card's status menu opens upward near the bottom, and brief tables don't split words.

### Security
- **Fixed: a Member could make a Thread message or card look like it came from the owner,** or send a message as an agent. K2 now takes who's asking only from the sign-in.
- **Fixed: signing in through an App's link could open a session for another App or for the server.** A link sign-in is always for its own App.
- **Fixed: a Member could see another server's agent list** through the connections check.
- **Fixed: an agent allowed to build Apps could make an App role that reached rooms in other workspaces.**
- **Fixed: an agent could get a password reset link for an App user,** and a reset link could be used twice at the same moment.
- **Fixed: moving a database to a newer Postgres version could give the database's owner superuser rights** (also in 0.46.3's `k2 db upgrade`).
- **K2 looks at a folder before trusting it.** Before telling Claude, Codex, Grok, Gemini or Cursor that a folder is trusted, K2 checks it for risky settings (hooks, MCP servers, env files and the like). A risky folder waits for your card (**Trust it**, **Always trust this folder**, **Don't trust**) or `k2 workspace trust`. Folders you already use stay trusted.
- **Tighter app and dependencies.** The desktop's web views lose the shell and file plugins, every git K2 runs uses hardened settings, and mermaid, DOMPurify, xmldom and lodash are updated.

### Fixes
- **Threads no longer stop saving after an in-place update.** The new K2 could open the Thread store before the old one let go and then give up.
- A Mac with no one logged in (or waiting on Finder) no longer gets stuck starting K2 while it moves files to the Trash.
- `k2 daemon install` on a Linux server updates the service that's already installed, instead of adding a second one under the old name.
- `k2 mail reply --from-name` sets the sender's name on hosted replies, like `k2 mail send`.
- After you answer a permission card, the Thread line names what you did (for example "Stop k2 creating new databases"), not the setting.
- `k2 study --help` lists the permissions page again while permission cards are on. `k2 tunnel status` no longer shows an error from an earlier run.

### Under the hood
- **Faster builds and tests.** The macOS helpers build in one step and tests run under cargo-nextest.

## 0.46.3 — Apps on for everyone

### When you update
- **The root helper on Linux servers updates itself.** This release's root helper speaks a new protocol. A server whose helper can update itself installs this version's helper a few minutes after K2 updates, so most servers need nothing. If `k2 root-helper status` says it needs one root step (a very old helper, or a server with no internet), run `k2 root-helper update` (`--from <folder>` with the signed files on an offline server), or `k2 root-helper install-command` on a server without a helper. Until then, `k2 db upgrade`, a second Postgres version, Sew 0.3.0, `k2 hostchat media uninstall` and keeping `/usr/local/bin/k2` current stop and say so. Everything else works as before.
- **`--cmd` services keep working.** Nothing old stops in 0.46.3. In **0.46.4** new `--cmd` services are turned off and their inherited environment ends, so move them to Apps before then. `k2 app list` labels them "move it to an App before 0.46.4", and `k2 study app-move` shows the steps.
- **Gardens work a new way.** Each Garden now has a list of the agents that may change it. Agents that already built or edited a Garden are added to its list automatically when you update, and each addition shows in that Garden's History. See **Gardens** below.

### Apps (beta), on for every server
- **Apps are on by default.** Every server now has Apps (beta) turned on. Settings → Apps → **This server** sets one up from the desktop app with no terminal on the box: the **Apps (beta)** switch (owner), the box check with a fix for each line, **Prepare this box** (a dry run first that lists every package it would install, then Apply), **Install App engine** and **Undo box setup**. **Prepare this box automatically** (owner, off by default) redoes the setup after each K2 update. The owner can do all of it over K2 Connect.
- **New Apps run in a container.** The unwalled process engine is now an owner-only opt-in for development machines. Servers that already ran Apps before this update keep it.
- **Two switches per agent.** On the Agent tab, **Build and run Apps** lets an agent build, deploy and run its own Apps within a default budget; **Manage its Apps end to end** also lets it widen its own Apps (permissions, hosts, box services, keys, quotas). Both are off for new agents. An agent that had "Allow this agent to manage Apps" gets the first switch, and you get a note to review it. Loosening an App's wall always asks you, whoever asks. Owners turn switches on, Admins can turn them off, and Members can see Apps but not change them.
- **What its Apps may use.** Tick the K2 cores an agent's Apps may use without asking: Database, Files and rooms, and Thread. Mail and Sew are shown, not yet tickable.
- **Budgets, and room for everyone.** A new App gets 512 MiB of memory unless you set more, and K2 checks there is room on the server first. Past an agent's default budget, its request waits for you. `k2 app list --box` shows every App on the server and the agent that keeps it, and a name clash tells you whose App it is.
- **Apps don't get orphaned.** A workspace that still has Apps can't be removed until they are handed over, parked or uninstalled (Settings → Apps), and purging an App needs the owner plus a vault confirm.
- **Agents hear when their App breaks.** An App's agent is woken on its first crash in an hour, a failed health check, a failed build and a deploy that couldn't start. `k2 app errors <app>` shows the history (`--since`, `--kind`).
- **Agents move their own `--cmd` services.** No adopt step: `k2 app label take <app> <label>` moves the public address from the old service to the App (`return` moves it back), and `k2 app data put` copies data into the App without a terminal.
- **For App makers.** Each App gets a seal key in `$K2_SECRETS_DIR/K2_APP_SEAL_KEY` (`k2 app seal rotate`), and a manifest can say what it `requires` (Sew, voice); a deploy without it stops and says what the owner must turn on.

### Apps: phones, streams and people
- **Apps on phones.** People stay signed in to an App on their device (30 days, renewed as they use it, up to 90) and can sign out one device. An App can list the agents a person can reach, and Settings → Apps → *your App* → People (or `k2 app people`) shows who reaches what. `k2 app roles suggest` offers starter roles you can copy; nothing is granted until you add one. Each App decides whether it can be discovered (off by default). An App pass now reaches only what the App API lists.
- **One live stream for all of a person's agents.** An App can follow every room its user holds over one connection, and a Garden gets an inbox of new messages from every agent.
- **Project chat in Apps.** An App can show a project's chat when its user can read every member agent's room. Posting needs the new `project:write` permission, which you grant per room.
- **Each person has their own read state** in Apps, the same across the desktop, K2 Companion, Gardens and Apps. Gardens can also show a person's tickets, activity and files.
- **App guests see that the agent is working.** With `thread:read` and `activity:read` in a room, a guest's App can show the room's agent at work on their Chat: counts only (steps, subagents, time, and whether it's waiting on the owner), never a tool line, a path or a command, and no Stop. An App turns it on per connection, so Apps you already run see no change. `activity:read` still gives the room-wide counts, as before.
- **Personal AI logins for App users.** When the owner turns it on for an App (`k2 app wallet settings <app> --on`, by the App's name), its users can bring their own AI subscription or API key for their own agents. Only an Admin or the Owner can change the server's default AI login.
- **Apps can see the real visitor address.** An App gets a trusted `X-K2-Client-IP` and a clean `X-Forwarded-For` when K2 Connect passes the visitor's address on, and copies sent by the visitor are always dropped. A manifest can opt out, and nested services opt in with `k2 publish client-ip <label> on`.
- **The Thread's files and links reach Apps and Gardens:** attachments, file links (inside the guest's own rooms), read cursors and unread counts. The Kanban's Thread panel shows them too.
- **Download files from a Thread.** Thread files get a Download button. App guests see it only when you turn on the new **Download Thread files** permission (`files:download`) for their room.

### Gardens
- **Garden access: one way to work on Gardens.** Each Garden has a list of the agents that may change it. Any agent can make a new Garden; to change one it isn't listed on, it asks you once with a card. Only a person can delete a Garden. Using a Garden never needs permission.
- **History for every Garden and widget.** Every change, access change, ask and Lock is recorded, and versions edited outside K2 can be signed. History is kept for two years.
- **One Settings page.** Settings → Gardens shows each Garden with its editors, Lock, History, and its own Local Data and External Data. Data and sources no Garden uses sit under **Not in a Garden**. Drag a Garden's row to reorder the list (Alt+↑/↓ from the keyboard).
- **Keep as mine and proposals are retired.** `k2 zen widget claim` and `k2 zen proposals` answer with a notice naming their replacement until 0.47.0. Agents run `k2 study garden-changes` to see what to update in their workspace before then.
- **Columns fold away.** A Garden whose layout marks a column `collapsible` can fold it to a slim tab at its edge, with its unread counts, and open it again with one click. Each computer remembers which columns you folded.
- **An Agents widget can show just the agents your Board lists,** with a footer when someone off the list needs you.
- **Context chip.** A Board or other widget can put one line of context as a chip in your message box. You see it, you can remove it, and your agent gets it marked as the widget's words, never yours.
- **Widgets follow the Garden's light or dark** (a widget can opt out), and data subscriptions retry by themselves.
- **K2's widget kit:** `k2-thread@1` and `k2-help@1` (ⓘ help popovers) as standard parts; `k2 zen widget preview --shot` takes a picture of a widget; validate checks what actually runs.
- **Light blur.** Garden settings → Appearance → **Light blur** draws two blur layers instead of four, easier on slower graphics. Off by default, this computer only.
- Agents pinned from other servers stay in Garden 1's pinned grid after a reload or when you come back to Zen, and the Kanban's Thread panel no longer moves you when you've scrolled up.

### Permission cards (Beta)
- **Agents ask, you click.** When an agent needs something only an owner or admin can allow, it asks with a card in its Thread instead of sending you to Settings: a switch (a compute node, Apps, Sew, the vault, Gardens, DNS, mail, a database or a connection), or approving a held App change, a held email, a new data source or a node admin step. The card says what it does in K2's own words, with the agent's reason under it. Click **Allow** (plus the same confirm Settings would ask for, if any) or **Deny** with a note; K2 applies it as you, through the same control as Settings. A step that must be done at the machine itself gets a card with the exact command and **Done, try again**.
- **Only people answer.** The people who can answer get a phone push and a **Waiting on you** list in Settings. Anyone else can leave them a note. An approved switch can be turned off again from the card for 7 days. Agents, Garden widgets and App guests can't answer a card, and App guests never see one. Every card expires and every answer is audited. Cards show on the desktop, in Gardens and in K2 Companion 4.1.0.
- **Off until you turn it on.** The owner turns it on in Settings → Access → **Permission Cards** (or `k2 permission beta on` from a terminal outside K2), then per agent with **Can ask for permission cards** on its Agent tab (or **Turn on for all agents**). With either switch off, K2 behaves exactly as before.

### Compute
- **One compute machine, several K2 servers.** A node can now run jobs for up to three servers. Each gets its own walled space on the node, the queue lives on the node, and every server starts with an equal share, owner included. The node's owner adds a server with `k2 compute node servers <node> add`, and can pause, resume, revoke or change its weight (`limits <server> --weight N`). `k2 compute queue <node>` shows where your jobs are and when they should start. On a Mac, a node takes only your own servers in this update; other people's servers need a Linux node. Nodes that serve one server work as before, and old and new versions mix.
- **Tighter jobs.** On Linux, jobs run as a separate user and each other server's jobs as their own user; on a Mac, jobs run in a sandbox. `network = none` is enforced, a job killed for memory says so, and build caches are kept per project.
- **Results come back.** `k2 compute run --artifact <glob>` keeps the files a job makes (`k2 compute fetch` copies them here), and test results in JUnit form are read for you: `k2 compute get --json` shows passed, failed and the failing tests.
- **Split a test suite across nodes.** `k2 compute run --any --shards N` runs one job per shard and gives one combined result and one message. `k2 compute test --shards N` does it for a cargo-nextest suite.
- **Jobs never get stuck.** A queued job that can't start in time ends with the reason it waited (`--queue-timeout`), a job that prints nothing for 30 minutes ends (`--stall-timeout`), an `--any` job moves off a node that went away or is busy, and a job lost to a machine problem is retried once (`--retries N`). A failing test or a timeout is never retried.
- **Know before you run.** `k2 compute run … --plan` shows the node it would pick, the queue ahead, how long earlier runs took and what's left of your grant, without running anything.
- **Nodes don't fill their disks.** A node clears a finished job's build files at once, caps its warm build caches, and stops the newest job if the disk still runs too low.
- **Fixes from two security reviews,** including: a server whose share has ended sees only its own jobs, the node log never shows a pairing code, and a server offers a node update matching its own version.

### Notifications
- **End-to-end encrypted push.** A Thread notification can now be sealed for one phone, so the push relay, Apple and Google carry only an encrypted blob, and the background "something changed" nudge carries no chat ids. K2 Companion 4.1.0 shows the message before it fetches anything. `k2 push e2e` sets it: off, sealed when the phone supports it (the default) or sealed only. Older phones keep getting plain notifications until they update.
- **Signing out stops a phone's pushes.** Signing out, revoking a session or letting it expire removes that phone's push registration.
- **`k2 push log`.** The owner can see the last 200 push attempts (which phone, sealed or plain, whether the relay took it). It never holds message text, names or ids, and lives in memory only.
- **Faster catch-up.** A phone that asks what's new gets a quick "nothing changed" when nothing did, and catch-up no longer misses a changed card or an imported Thread.

### Postgres 17
- **New servers start on PostgreSQL 17, side by side with 16.** Existing servers stay on 16 until the owner runs `k2 db default-major 17`. `k2 db create --major 16|17` picks one, and `k2 db clusters` lists them.
- **`k2 db upgrade` moves a database to a newer version** by copy, with a check first (`--check`), progress, `--rollback` and recovery after a restart. The old copy is kept closed for 14 days. Agents can run it with the new switch **Allow this agent to manage Postgres versions**. A stopped Postgres now says so instead of "recovering" forever.

### Secrets
- **A simpler secret card.** The agent chooses where the secret goes, and the card says it in one sentence ("Sales will get this as a file it can read, for this workspace"). Paste it and click **Save** once. If it's wrong, tell the agent in the chat and it asks again; the old options are under **Advanced**. A key that looks like it belongs to another site still asks you to check first.
- **Fixed: a card that let the agent read the value could never be saved** (Save asked to confirm forever). The same fix brings back the confirm step for API-token vault confirms and secret handoffs.
- **A clone never carries the vault,** even when you choose to carry secrets. Secrets move between servers only as signed vault handoffs.

### Disk and resources
- **`k2 app resources`** shows what uses the server's disk and memory, by App, service, database, workspace and K2 itself, with owners.
- **Disk guard.** As a disk fills, K2 warns (owners and admins get a ticket, the biggest agents a note), refuses new large writes when it's nearly full, and clears unused App Seeds daily. It's on for Linux servers and warn-only on a Mac; change it with `k2 app resources settings --mode on|warn|off`. A restart no longer files a second ticket for the same disk.

### Thread and chat
- **Pictures in the Thread.** Image attachments show as pictures (PNG, JPEG, GIF, WebP, BMP, TIFF, HEIC where the server can convert, and safe SVG), and you can attach files from the message box.
- **A failed agent start no longer loses your Chat.** When an agent can't start (for example, its CLI isn't installed), its Chat, Thread, cards and read state stay where they were instead of looking empty.
- **The AI sign-in link is never cut off.** **Show full link** and **Copy link** when you add an AI login, however long the link is.
- **Clickable workspace paths** in ticket chat, project chat and the Garden Thread; Option-click (Alt-click) in Files opens in the background.
- **`k2 msg --summary`** adds a one-line summary to a long message, shown in tray items and the inbox list.

### Mail
- **Gmail drafts keep their paragraphs.** Drafts that agents save to Gmail now include an HTML version, so Gmail no longer re-wraps lines when you open them.
- **Attachments into a folder.** `k2 mail attachments <id> --get <n> --out <folder>/` saves the attachment into that folder under its own name, and retrying after a timeout no longer stacks up downloads.
- **`k2 mail send --from-name`** sets the sender's display name on hosted mail.
- Microsoft personal accounts: a refused sign-in says how to allow it.

### Sew chat and calls
- **Sew 0.3.0** with its media, transcriber and recorder parts; upgrades and rollbacks clear systemd's start limits first.
- **Chat and calls check themselves.** K2 fixes a drifted sign-in key address, flags a failed outside call check, shows call capacity in the voice check, and keeps Sew's database on PostgreSQL 16.
- `k2 hostchat purge` can clean up a Sew install K2 doesn't recognise, without running it. `k2 hostchat media uninstall` asks first and takes `--yes`, so it works over SSH and in scripts.

### K2 Connect
- **A relay blip no longer takes your server offline.** The tunnel only moves to the backup relay when your public address can follow it, returns in about a minute when the main relay is back, and waits quietly when your own internet is down instead of bouncing between relays.
- **Your server says less to strangers.** `/boot-status` and `/ping` show the full picture only to this machine or a signed-in caller; others get a short view that older apps still understand. `k2 tunnel boot-status` sets it, and a status key (`k2 api-key create --status`) lets a monitor read the full view and nothing else.
- **No more false "refresh failed" in `k2 tunnel status`.** When k2.dev has no relay list for your token, it says so and keeps your saved list.

### Updates
- **See when an update is out without checking each time.** K2 remembers the newest version it has seen, checks at most once a day, and any signed-in user can read it. A remote update carries that version's What's New.
- Package installs (like the Arch package) point you to the package manager instead of offering an update that fails. Remote updates start only when K2 is really open on that Mac, and a Linux remote update no longer reports failure when it worked.
- **`k2` on the server stays current.** The root helper keeps `/usr/local/bin/k2` at the daemon's version, and `k2 doctor` shows a line for it.

### Desktop
- **Opening other servers' agents in Home is no longer Experimental.** It's in Settings → General → Workspaces, on by default; computers that turned it off while it was experimental get it back on once. The Experimental tab is gone.
- **The Settings cog** sits at the far right of the page tabs, after Wiki.
- **The View menu no longer repeats unread or waiting counts;** they live in the main nav.

### Security
- **Fixed: an agent with a K2 database could gain database superuser rights** (since 0.45.5). K2's own database work now always runs with a fixed search path and no inherited role.
- **A published address can't point at K2's own port,** and agents can point subdomains only at this machine. Before, internet traffic through such an address was treated as local.
- **Apps can't reach any of K2's Postgres ports directly,** now that a server can run more than one Postgres version.
- **Updated trusted certificates.** K2 no longer trusts a certificate authority that was recently compromised, and its TLS library has the latest security fixes.
- **Word documents can't hide code in links.** K2's Word viewer cleans each document before showing it, and links open in your browser.
- **Cursor's setup command** in Settings now uses Cursor's official installer, not an unrelated package with a similar name.
- **Zip files K2 unpacks no longer keep special run-as-owner permissions.**

### Fixes
- Unwalled (process) Apps keep running through a K2 restart: they write their logs to their own file, K2 checks them straight away, and one that didn't survive starts again within seconds without counting as a crash.
- No false "deploy in progress": deploying, starting or stopping an App right after another deploy finishes now works.
- `k2 app wallet settings` takes an App's name as well as its id, so App users actually get their wallet, and refuses an App that doesn't exist. `k2 publish client-ip` refuses a label that doesn't exist.
- `k2 app doctor` and `k2 app resources` on a Mac show only what applies there, and `k2 app box prepare --dry-run` lists the exact packages it installs.
- `k2 llm tokens clear-default <tool>` (or **No default** in Settings) clears the server's default token, and `remove --clear-default` removes the default API token after a confirm.
- Members no longer see K2's own disk and Apps tickets; they go to the Owner and Admins.
- Agents see their own tickets and activity from any folder. People and agents without owner or admin rights get "owner/admin only" instead of "invalid or missing token".
- The root helper installer checks for minisign first, with your distro's install hint, and reads the server's version correctly; `k2 root-helper status` no longer shows a stale "needs root" line.
- Grant hooks status shows the last pass that changed something. Cloned files keep their permissions (scripts stay executable). `heartbeat schedule add` never overwrites a non-empty WAKEUP.md. The tunnel never restarts after you stop it.

### Under the hood
- **A thinner desktop app.** The desktop app no longer builds K2's core into itself: the few commands that ran it inside the app now ask the daemon. Clean builds from source are about 24% faster.
- **Agents that survive a daemon restart, coming soon.** K2 now ships a small helper that will keep agent terminals alive while the daemon restarts. It's off in this update and turns on in a later one.

## 0.46.2 — The tunnel stays up

### K2 Connect
- **A failed certificate renewal no longer takes your server offline.** When your tunnel certificate is still valid but due for renewal, K2 now starts the tunnel with it straight away and renews in the background, retrying in 1 minute, 2, 5, 15, 30 and then every hour until it works. Only an expired or missing certificate keeps the tunnel down. If starting the tunnel fails at boot for any reason (the certificate service, the network or the relay), K2 now retries after 15 seconds, 30 seconds, 1 minute, 2 minutes and then every 5 minutes. It stops when the tunnel comes up or you disable it. Before, a renewal that failed at boot left `<you>.k2.dev` unreachable until you turned the tunnel back on by hand. K2 also gives the certificate service up to 4 minutes per request, up from 1, and tells it how long it will wait, so the service's new DNS checks and retry have time to finish.

### Projects
- **Agents read and post only in their own projects' chats.** An agent can now read a project's chat (`k2 project read`) or post in it (`k2 project msg`) only when its workspace is a member of that project; any other project's chat answers `not_a_member`. An agent also always posts as its own workspace. You, your Connect logins and the desktop app see and post in every project's chat as before, and App guests still can't.
- **Load older project chat messages.** `GET /cli/project-group/messages` takes `before_seq` and `limit` (up to 500) to page back through a project's chat, so the phone can scroll back instead of showing only what it already has. Servers advertise it as `project-chat-paging-v1`.

### Chat
- **Long chats stay quick.** The Thread, ticket chat and project chat now keep only the messages near what you're reading on screen (about 30 to 50) and draw older ones as you scroll back. Typing no longer redraws every message, so a chat with hundreds of messages responds as fast as a short one.
- **Phone polish on the desktop.** The expanded activity detail shows the same icon beside each item as its collapsed counter, the + in the message box lights up while you press it, and Send brightens while pressed.

## 0.46.1 — Apps leave preview

### Apps: the wall
- **New `--cmd` services run in a wall.** On a server with the App runtime set up, a new `k2 publish run <name> --cmd …` becomes an open-path App: a container with a fresh copy of your folder at each start. Keep anything that must last in `$K2_APP_DATA` (`/data`). Your `--port` stays the port inside, it can go out to the internet through its own proxy (every host it reaches is logged), and it reaches K2 through its own door. Run it again to deploy your changes; `k2 publish stop|start|rm` work as before. `k2 app list` labels it **Open (container)** and says how to move it to guarded. Services you already published keep running exactly as they do today. On a Mac, or a server not set up for Apps, `--cmd` works as before and says why.
- **Agents ask before publishing open Apps.** An agent's new `--cmd` service needs "Allow this agent to manage Apps" and "…and publish open Apps" on its workspace; without them it waits for you in `k2 app approvals`.
- **Builds run inside the wall.** When an App's manifest declares a `build`, `k2 app build` and `k2 app deploy --folder` run it in a container, never on the server itself: only the command you declared, a lockfile is required next to a `package.json`, only the package registries are reachable, and on guarded Apps a dependency's install scripts never run.
- **Memory is yours to decide.** Apps have no memory limit unless you set one (`k2 app config <app> --memory 1G`); with a limit, Node's heap gets half of it. An App that runs out of memory stops whole and restarts, it never swaps, and each deployment's log is capped at 50 MB (`k2 app logs`).
- **Agents can't starve the server.** On a prepared server, agent sessions get their own memory budget (75% of the server by default), so a runaway one slows down instead of crowding out K2, Postgres and mail. `k2 app doctor` shows it.
- **Box services answer at once.** A box service that's waiting for you or was revoked now refuses straight away instead of hanging, and revoking one cuts the connections it had open.
- **Podman from K2's own mirror.** `k2 app box prepare --install-podman` downloads K2's Podman bundle from K2's mirror (mirror.alakazamlabs.com, with a second way in) and installs it only when it matches the pinned checksum and carries K2's signature; the source code of its GPL parts sits beside it. Offline, `--podman-from <folder>` takes the tarball and its `.minisig`.
- After updating, reinstall the App engine (`k2 app engine install`): this release speaks a new engine protocol, and `k2 app doctor` says so until you do.
- **Apps know their public address.** Every App now gets `K2_APP_ORIGIN` (its main public https address: a custom domain bound to it, else `https://<app>.<you>.k2.dev`) and `K2_APP_ORIGINS` (all of them), so it can check where requests and websockets come from. Bind a custom domain to an App with `k2 domain name add app.example.com --role app:<app>`; the App sees changes on its next deploy or restart. An App with no public address gets neither.
- **Quieter App logs.** On some Linux boxes a guarded App's log filled with pasta "ERROR on epoll_ctl(): No such file or directory" lines. They're harmless, so K2 now shows the first and folds the rest into one line. Other errors are always shown.

### Apps: the door
- **Stop an App in one step.** `k2 app suspend <app>` ends every pass the App holds at once, so its very next call to K2 is refused, stops it and freezes its deploys and starts. Anyone who can see the App may do it, its agent included; only you bring it back, with `k2 app resume <app>` from a terminal outside K2.
- **See every call an App makes.** Each call an App makes through its door is recorded: who, what, which room, the answer, the bytes and how long it took. `k2 app audit <app>` shows them (`--since 1h`, `--denied`, `--verb`), and `--verify` checks that no line was changed or removed. The record lives in its own file, `~/.k2/apps/app-audit.db`; after 30 days it is kept as daily totals for a year.
- **Limits per App.** Each App may make 50 calls a second (bursts of 200), hold 64 connections and 256 live subscriptions, and send bodies up to 8 MB (100 MB for uploads). Over a limit it gets a clear answer with the limit and when to retry. `k2 app quota <app>` shows them; lowering one applies at once, raising one is yours (an agent's raise waits for you).
- **Its agent hears about trouble.** An App's agent is told when the App is refused more than 20 times in 5 minutes, uses a write action for the first time, shows a pass at the wrong door, or hits a limit.
- **New permissions wait for you.** An App's first install, and any later deploy that asks for permissions you haven't approved, wait in `k2 app approvals` while the running version keeps serving, even when you deploy it yourself. The App's pass carries only what you approved. Apps already behind the wall keep what they have.
- **Agents without "Allow this agent to manage Apps" ask instead.** Their install, deploy, stop and other changes now become one request you approve or deny, and run as asked when you approve.
- **Approvals in Settings.** Settings → App Approvals lists what is waiting, in plain words, with Approve (Touch ID or your password) and Deny with a note. On a server where you can't confirm in person yet (no vault password and no owner login), it says so, and `k2 app doctor` does too.
- **Apps hosted elsewhere.** `k2 app token rotate <app>` gives an App that runs on another machine its own pass for K2: it expires (30 days by default), carries only the App's approved permissions, works on K2's main address and tunnel but never at an App's door, and is ended by suspend. `k2 app remote-pass <app>` lists and ends them.

### Apps: the server SDK, guest rooms, members and folders
- **A server SDK for App code.** `sdk/server` (`@k2/server`, TypeScript, Node 22.18 or newer, no dependencies) is how an App's server talks to K2. `fromEnv()` reads `K2_GATEWAY_URL`, the App pass file (`K2_PASS_FILE`, `/run/k2/pass` in a wall) and `K2_APP_ID`/`K2_APP_NAME`. `k2.login({username, password})` logs a guest in through your App; after that every call acts as the guest of the request you're serving (`k2.withGuest(pass, …)` or `k2.middleware()`), and a call with no guest fails `guest_required` instead of quietly acting as the App. Acting as the App is always written out: `k2.asApp()`. It covers the Thread (with a live socket), files (including resumable uploads), k2 db (`db.query`, `db.rows` and row writes, with the guest's identity for your RLS), tickets, the wiki, heartbeats, activity and the agent's name and picture, plus your App's users and rooms through the App key. Answers are typed, and fields K2 doesn't promise (host paths, session ids) are dropped. K2 rotates the App pass every hour; the SDK reads the file again each call and retries once when K2 says the pass is stale.
- **One list of what Apps can call.** Every route an App can reach is now a row in K2's verb catalog, and the list both App doors use (the browser helper and each App's gateway) is generated from it, so a route can't be open to Apps without being written down. The rows never use field names K2 keeps from Apps (a file's `path` is `relPath`). `k2 study app-api` lists every one with its method, route and permission.
- **Who am I.** `GET /cli/skin/me` tells a guest or an App its kind, its rooms with the permissions it has in each, and which features this server has (`k2.me.get()` in the SDK).
- **Row previews for guests.** `GET /cli/thread/latest` now answers App guests and Apps for their own rooms: the last message per room in one call, up to 50 rooms. A room the pass doesn't hold answers the same `skin_room` as one that doesn't exist.
- **Apps set their own guests' rooms, no owner token.** Give an App the right once with `k2 app grant <app> --kind guests-rooms [--room <room>]…`, and its server can read and reset its own guests' rooms with its own pass (`k2.asApp().guests.setRooms({username, rooms})`, or `GET|POST /cli/skin/guests/rooms`). It reaches only its own guests, only the rooms you listed plus its own, and never more than a guest's role allows. Setting the same rooms again changes nothing, every change is recorded with before and after (`k2 app history <app>`), and an App may make 60 of these calls a minute. Agents do the same within your grant with `k2 app guest rooms <app> <user> [set …]`. A Garden widget can too (`k2.guests.setRooms`, for any App on this computer), and K2 asks you on its own sheet before every change.
- **The must-not-break contract.** The routes existing App teams rely on (login with its token answer, login by email, the 423 lock, the Thread and its live socket, files with a guest pass, `db/query`, `db/rows`) are pinned as contract tests that run through the SDK against a real daemon, outside the wall and from inside it.
- **Who has access to a room.** An App can now show who holds access to a room: its guests and agent logins, with their role and what they may do there. The list comes from the access you granted, not from who happens to be online, and everyone who logs in to K2 itself is one line, "admins of this box". It's a new permission, `room:members`, off by default; grant it per room like any other (`k2 app role room <role> <room> --caps thread:read,room:members`). An App sees only its own guests. In any room you can hide guests' names from Apps with `k2 app room-names <room> hide`; you still see every name, and so do your Gardens. Agents read the list with `k2 app members`, and an App hears `room_members_changed` on the room's live socket when it changes.
- **An App can check on itself.** `app.self` tells an App its id, the version that is live, whether it is running, and when it went live; `app.usage` gives its limits, its live connections and how many calls it made to each K2 action (from its own call record). Each App sees only its own; asking about another App gets the same answer as asking about one that doesn't exist. You and its agent read the same with `k2 app self <app>` and `k2 app usage <app>`, and the App hears `app_deployed` when a new version goes live.
- **Gardens get both.** A Garden widget can call `k2.room.members(…)` (with every name, since a Garden acts as you), `k2.app.self(…)` and `k2.app.usage(…)` for any App on this computer, and `k2.widget.self()` for its own id, live version, who made it and its last seven days of saves. `k2 study app-surfaces` has the details.
- **Give an App login only some folders of a room.** `k2 app role paths <role> <room> --read jobs/J1/,jobs/J3/ --write jobs/J1/photos/` limits that role's logins to those folders in that room. It works on any room the role holds, not only a login's own room, and agent logins (`k2 app user agent`) get exactly the same walls as people. Anything else in the room is refused with the same answer as a missing permission, whether or not it exists. A listing shows only the way down to the granted folders, a link inside a granted folder can't reach outside it, live file updates carry only those folders, and `k2.me.get()` lists them. `--clear` gives the whole room back. `--upload-dir` sets where an upload lands when it names no folder.
- **File details in one call.** `files.stat` (`GET /cli/fs/stat`) returns a file's or folder's kind, size, modified time, extension and content type, under the same folder rules, so an App doesn't have to list the parent folder to show a download's size.

### Sew chat and calls
- **K2 sign-in for Sew chat.** Hearth and Meet sign people in with K2: a login with a chat grant (`k2 app grant <app> --kind chat`) gets a short-lived chat pass, on each App's own link, several Apps per box. Removing a grant or a login ends its Sew sessions, and Connect logins can sign in to Sew too.
- **Sew 0.2.1.** K2 pins Sew 0.2.1 with its voice engine, transcriber and recorder, installs their licence notices beside them, and `k2 hostchat upgrade` and `rollback` move the voice engine with the core; a refused upgrade now says why.
- **Calls on port 443.** `k2 front enable` puts a small router on the box's port 443 so people on networks that only allow 443 can join calls (Sew 0.2.1's TURN passthrough behind the :443 front), with Caddy behind it and hosted mail optional (`--mail`).
- `k2 front enable` restarts the K2 daemon once to take port 443 (systemd hands it the socket); if port 443 is already in use, it names what's holding it.
- **Meet gets its address.** `k2 hostchat meet bind <app>` points `meet.<you>.k2.dev` at your Meet App; `unbind` takes it back.
- **Sew reminds you to set its public URL.** `k2 hostchat status` (and `enable`) warn until Sew's public URL is set, and show the command that sets it, so password setup links and invites open from outside the box.
- **Chat hints point at real commands.** Switching sign-in type points at `k2 hostchat purge`, rollback and restore hints point at `k2 hostchat backups` and `k2 hostchat restore`, and the PostgreSQL hint no longer names a setup flag that doesn't exist.
- **Voice options are refused where they don't apply, instead of ignored.** `--voice`, `--voice-url` and `--node-ip` only apply to `k2 hostchat enable`, and `--media-tarball` to enable, upgrade and rollback; elsewhere K2 now stops and points you at `k2 hostchat media install --tarball`.

### Mail and calendars
- **Microsoft mail and calendars.** A linked Microsoft inbox reads and drafts mail over Microsoft Graph, and `k2 calendar` works on its calendars (list, events, create, update, delete, free/busy); Settings adds a calendar to a link that was consented for mail only (`k2 mail link calendars`).
- **Google calendars.** `k2 calendar` works on a linked Google account too, including a calendar-only link. Writes never send invitations.
- **`k2 hostmail status` shows the certificate mail apps really get.** It now checks ports 443, 465 and 993 with the mail hostname and reports the worst one, so a self-signed fallback on 465 or 993 no longer reads as `issued`. A certificate for the wrong name or an expired one says so. The ACME task state is read fresh, and a task older than the certificate now served reads `unknown` instead of a stale `Pending`.
- **A passing `k2 hostmail doctor <domain>` unlocks direct sending for that domain.** It runs every server check too, so you no longer need a separate bare `k2 hostmail doctor` first. When direct is still locked, the message names the exact command to run.
- **Agent refusals name the workspace.** When an agent can't manage hosted mail, the refusal says which workspace's "Allow agents to manage hosted mail on this host" switch K2 checked, so you can turn it on for the right one. The help now lists what agents may do with it on.
- **`k2 hostmail domain show` stops recommending records that can't work yet.** On a domain whose DNS isn't on K2's nameservers, the MTA-STS and mail-client autoconfig records now say "skip for now" and are left out of the zone file, because those names can't get a certificate there yet. The DMARC record it lists always includes `rua=mailto:postmaster@<domain>`.
- **Hosted mail fixes its own certificate in more cases.** K2 now asks for a new mail certificate when the live one has expired or doesn't match the mail server's name, not only when it's self-signed. It checks every hour and waits longer between tries if it keeps failing. Certificate status now comes from what ports 443, 465 and 993 actually serve.
- Hints and agent instructions now say `k2 hostmail create` (the old `k2 mail create` moved).

### Phones: previews, unread counts and Homes
- **Message previews in push.** A Thread push can show the start of the agent's message, per device and behind an owner switch; titles use the workspace's display name, and no push carries a person's name.
- **Message previews switch.** Owners and admins can turn message text in phone notifications on or off in Settings → Notifications. With it on, the text passes through K2's push relay and Apple or Google.
- **Unread counts from the server.** Threads and project chats keep one read cursor per person, so the desktop and the phone agree on what is unread and what is waiting on you; `k2 thread unread` shows yours, and a Thread or project chat can be muted.
- Reading a Thread in a Home room from another server, or in a Garden conversation whose agent lives on another server, marks it read on that server too.
- **Chats open from the phone's cache.** A Thread or project chat read can ask for only what's new since the last message the phone has (`after_seq`), oldest first, along with any card answered, voided or expired since then, so K2 Companion shows a chat at once and catches up behind it (feature `thread-delta-v1`).
- **Homes sync.** Your Homes sync with your own server, local-first, with a sync badge on Home and Settings → Homes Sync.

### Secrets between agents
- **Agents hand each other secrets by name.** `k2 vault send NAME --to <agent>` (or `k2 msg … --secret NAME`) sends a secret to another agent, on this server or another one, sealed vault to vault; the receiver accepts or declines (`k2 vault incoming`, `accept`, `accept-from`), and asks, replies and unsend work too. The value is never in a Thread or a file. Settings → Logs → Access Audit has a "Vault handoffs" filter.
- **You hear when an agent moves secrets off the box.** When an agent with "Allow managing server-wide secrets" runs `k2 vault carry export`, you get a ticket naming the agent, the secrets (names only, never values) and where they went. Settings → Logs → Access Audit highlights the export.

### Gardens
- **The Kanban talks like the Thread.** The Kanban's Thread panel now looks like K2's Thread, in K2 Companion's colours (light or dark, as your Garden is): rounded bubbles, yours on the right and the agent's on the left, "author · time" under each, markdown, a round Send (Enter sends, Shift+Enter is a new line), and a working tab with the agent's counters and clock. Kanban Gardens that sync with K2's default get it; one you keep as your own copy stays as it was. To keep your Garden theme's colours, set `look = "garden"` under the board's `[widget.props.config]`.
- **Data-source cards that do more.** The `k2:*@2` cards take several sources, soft warn and crit levels and named lists; sources gain age, version and field-compare rules with per-rule thresholds, and `k2 sources secret a b c NAME` sets one secret for several sources at once.
- **A widget dev loop.** Keep a widget outside `~/.k2` and check, preview and write it whole (`k2 zen validate --dir`, `k2 zen widget preview --dir`, `k2 zen widget put --dir`); a plain validate no longer signs and "pending" exits 0.
- **More for custom widgets.** A widget that reads sources keeps the `thread:post` and `store:write` it asks for, reads a neighbour's data with manifest `reads` and `{from}`, and a page holds 10 custom widgets with `[[widget]] weight`. The widget SDK has typed errors, subscriptions that re-subscribe on their own, shape guards and uPlot charts.
- **Unread in Gardens.** Garden 1's pins show unread counts, conversations read their Thread while you look at them and show cards waiting on you, and Gardens that sync with K2's default get a bell to mute an agent's Thread.
- **Garden widgets can't post without permission.** A Garden widget can send to an agent or answer a card only if its approved permissions include sending; K2's server now checks this as well as the app.

### Messaging
- **People who log in can always message any agent.** The owner, Admins and Members can message every agent from its Thread or the terminal composer, whatever its remote switch says. The switch is now **Let agents on other servers message this agent** (and, for all agents at once, **Let agents on other servers message every agent** in Settings → K2 Connect): off means connected servers don't see the agent and their agents can't message it.
- Fixed: an agent was shown to other servers whenever 'Allow agents to create connections' was on. Now only 'Let agents on other servers message this agent' (or the master in Settings → K2 Connect) makes it visible. If a connected server's link to one of your agents stops working after updating, turn that switch on.
- **A message sent while the agent works joins its turn.** It no longer ends the running turn and starts a new one; the activity strip keeps one turn and counts your messages in it.
- **File paths in a Thread are links** when they point inside the workspace. Click one (or press Enter) to open the file at its line, or to show a folder in Files. Paths outside the workspace stay plain text. **Option-click** (Alt-click on Windows and Linux) opens the file in the background so you stay where you are; hover a link or a file chip to see where it goes. Links also work in Threads from a K2 server that hasn't updated yet.
- **Agents can pick their own picture and color.** From its own session an agent runs `k2 agent identity --color '#22c55e' --image me.png` (or `--clear-image`), and every client updates at once. It can change only its own look, never its name or handle (it's told to ask you), and at most 20 changes every ten minutes. `k2 agent identity` with no flags shows the current look; from your terminal it still sets any agent's name, color and picture. `k2 workspace set-agent-identity` keeps working and points to the new command.
- **One picker to add a connection.** In a workspace's Settings → Connections, one **+** now lists every agent you can connect to: this server first, then each paired server A to Z. Search by name, handle or server (`acme ad` finds Ada on acme), and use ↑/↓ and Enter. Agents you already connect to show checked, and the picker stays open so you can add several. A server that doesn't answer within 5 seconds shows **Offline** with Retry, instead of a long wait followed by a message blaming its settings; a server paired with the older code shows **Re-pair**. `k2 fed peers` and Settings → Connected Servers list paired servers in the same A-to-Z order.
- **Agents can attach files to a Thread message.** `k2 thread <agent> "The report is ready" --file docs/report.pdf --file src/session.rs:212` puts a file chip under the message (up to 10; three or more become a list); click one to open the file at its line. A chip points at the workspace's own file, it isn't a copy: it gets an amber dot when the file has changed since it was sent, and offers Find in Files when the file has moved. Only files inside the agent's workspace can be attached, and anything that looks like a secret (`.env`, keys, tokens, credentials in the text) is refused. App guests see a file only when their own file access already covers it; otherwise they see "A file (not shared with you)". Push notifications say `[file]`, never the file's name. The server is ready for K2 Companion to preview and download them on the phone.
- **One list of secret files.** Clone, retiring an agent and Thread attachments now share one list of what counts as a secret file. A clone now also leaves out key files (`*.pem`, `*.key`, `*.p12`, ssh keys), `.ssh/`, `.npmrc`, `.netrc` and similar unless you choose to carry secrets, and retiring an agent warns about them.

### Compute
- **Runs from a worktree use the worktree.** `k2 compute run` inside `.claude/worktrees/x` finds its workspace (even with no K2 session), runs that worktree's own commit, and `--dirty` sends that worktree's changes. Each run prints which code it sent, and the "uncommitted changes" note no longer appears with `--sha`.
- **Wait without the logs.** `k2 compute wait <job>…` blocks until jobs end and exits with the job's exit code. `--max-wait 9m` stops waiting first. `k2 compute run … --wait` prints the job id, then waits, and sends no second `[compute]` message.
- **Cancel never hits the wrong job.** A cancel can no longer race a job starting. Cancelling a job that already started now needs `--force`, and `k2 compute get` shows who cancelled.
- **See what's ahead.** A queued job shows its position, the jobs ahead of it and their age, and the CPU and memory numbers when it's waiting for resources. `k2 compute nodes` shows free CPU, free memory and your grant.
- **`k2 compute status`.** Every node at a glance: state, foreign-lock waits, running and queued jobs, free CPU and memory, load, and disk against its floor, plus this Mac's free disk and Time Machine snapshot count.
- **Limits up front.** A `--timeout` over the grant is refused before anything is sent, with the grant and the command to raise it. A job too big for its node is refused at submit; one already queued is failed with the reason and you get its message. A job killed for memory gets a hint.
- **Let an agent look after your compute machines.** A new Agent switch, "Allow managing compute nodes" (Settings → Workspaces → <agent> → Agent, or `k2 compute manage on --workspace <ws>`), lets that agent add and confirm machines, rename, pause, drain, resume, retire and route them, and grant or revoke them for any workspace, without asking you. Every act is in Access Audit, and adding or confirming a machine sends you an inbox note. Turning compute on or off, removing a machine and the switch itself stay yours. It's off by default, only you (the owner) can turn it on, and it only works for agents on this computer.

### Project settings
- **A calmer project settings page.** Settings → Projects now shows one project in two halves: General and Dashboards on the left, Agents on the right. Each half scrolls on its own, the dashboard picker stays in view, and on a narrow window the halves stack. The second row of tabs is gone.
- **What you can change follows who you are.** Admins can change everything again, even with the window on the eye, and members see a short note saying what only the owner or an admin can change. Only the owner, an admin, or an agent with 'Manage K2 projects' can delete a project, since that removes its chat too.
- **Adding a file to a dashboard no longer undoes someone else's change.** K2 adds or removes that one file itself, so two people editing a dashboard at the same time both keep their changes.
- **No more dead ends.** If the project list can't load you get the reason and Retry, not an endless "Loading…". "Open project" takes you straight to it, and right-clicking a project (in the list or the narrow rail) offers Project Settings. Labels say "Point of contact" in full.
- **`k2 project rename`, `pin` and `delete`.** Rename or pin a project from the terminal; `k2 project delete <project> --yes` deletes one (owner or admin only).

### CLI fixes
- **`k2 msg who <id>` only ever looks up a sender.** An id that didn't start with `m_` used to send a live message to a workspace named "who".
- **Clear answers when a command is refused or finds nothing.** `k2 settings` from an agent now says it needs the owner or an admin instead of showing blank settings. `k2 inbox read` with an unknown id says so. `k2 users list` from an agent points to `k2 connections list --users`. `k2 compute get` with an unknown job exits 4. `k2 sources` shows one hint, not two.
- **`k2 activity` takes `--help` and `--json`, and shows dates.** Before, those flags were read as the number of events. Errors from the server now show instead of "No activity.".
- **`k2 hostmail status` on a computer without hosted mail says so in one line.** Hosted mail runs on Linux K2 servers; for linked inboxes use `k2 mail inboxes`.
- **Smaller fixes.** `k2 compute jobs` shows the whole reason a job waits. `k2 app token list` says "No App tokens.". `k2 zen widget errors` says what it checked, and two errors at the same moment no longer share a number. Help text names the right commands and variables.

### Polish
- **Clone, smoother.** Threads that came with a cloned agent appear under "Imported Threads" in Chat History and open read-only. When an agent proposes a clone, you can review it on its Thread and open the Clone dialog already filled in, and approving takes a single Touch ID or password confirm, even when it copies secrets. The Clone dialog now uses the same controls as the rest of K2 and no longer freezes while it checks what to copy.
- **Split view shows status.** Tabs in Split view panes show working and waiting marks, like the main tab strip. Zen themes get an "ok" colour for finished work.
- **Ticket replies and the project chat now look and work like the Thread** in every Style: the same bubbles, markdown and message box (Enter sends). Each shows the working strip of the agent it reaches: the ticket's workspace agent, or the project's point of contact.
- **Settings → Projects is quick and steady.** Switching projects no longer flashes "Loading…" (a project you've opened before shows at once). Renaming, pinning and changing the point of contact show the change straight away, and put it back with the reason if the server says no. The picture no longer pops in late, and a busy project chat no longer makes the page reload itself.
- **Thread on a narrow pane.** When the Thread, ticket chat, project chat or a Garden's Thread is narrower than 480px (a phone, say), messages and cards use the full width instead of about three quarters of it. Yours still sit on the right and theirs on the left. The Kanban's Thread panel does the same.
- **Messages no longer scroll inside their bubble.** A message ending in a file path or a code block used to scroll up and down by a few pixels in the Thread, ticket chat, project chat and Garden Threads. Long code still scrolls sideways.
- **Settings → Notifications → People** shows one line per person (name, role, and how many workspaces can push them). Open one person to see or change their switches; opening another closes the first.
- **The Connections picker closes** when you click outside it or press Esc, and Esc puts you back on the **+**.
- **Agents learn to attach files.** The k2 guide every agent reads now explains `k2 thread … --file`, so agents attach the files they mention.
- The "Which account is yours?" prompt uses the same square radio buttons as the rest of K2.
- **Completion sound volume and choice.** Settings → General → Workspaces sets the completion sound's volume and picks one of five chimes, the same on every client.
- **Linux packages update in the app.** On Arch, deb and rpm installs, Install & Relaunch checks the package against the release's checksums, installs it with your password and restarts the local daemon.
- Terminals no longer drop a character after an accented letter that lands on a read boundary ("ïcø" could show as "ïø"). K2 now ships a patched copy of the terminal parser.
- On Linux, an agent killed for using too much memory no longer stops and restarts the whole K2 daemon. Only that agent stops, and your other sessions and the tunnel stay up. Existing servers pick this up when they update.

## 0.46.0 — Runtime for Apps

**Getting your Apps ready for 0.46.1 (nothing is taken away yet)**
- **See what would break.** In 0.46.0 only guarded Apps (`k2 app deploy … --engine guarded`) run behind the wall. Your existing `k2 publish run --cmd` services keep running as before (legacy, unwalled), with clean mode to opt in early and warnings for what they rely on. In 0.46.1 their inherited environment ends; the wall for them comes when you move them over with `k2 app adopt`. This release takes nothing away; it adds the new ways and tells you what each service still needs. `k2 app warnings <app>` (or every server App at once) reads the App's code and lists, with file and line, the environment variables it only gets from K2, any read of K2's own files (like the owner token file), the programs it finds only through your own `PATH` (like `node` in `~/.local/bin`), and, on Linux, each K2 call it made with the owner token. Each line comes with the fix. Owner-token tracing is Linux only for now; on a Mac, warnings and clean mode say so instead of staying silent.
- **Try 0.46.1 now, one App at a time.** `k2 app clean-mode <app> on` runs that App the 0.46.1 way: a clean environment, the system `PATH`, its own home folder, and on Linux any owner-token call from it is refused. Turning it on is always allowed (an App's agent can do it); turning it back off is the owner's call.
- **An App key instead of the owner token.** `k2 app key mint <app> --scopes users,rooms,fetch` makes a key that works for that one App only: it can manage the App's own users and their Thread rooms (only the rooms you allow), send password-reset links to people who use only this App, and call outside services through K2 with a secret by name, so the App never holds the secret. Minting asks you to confirm in person; K2 puts the key in the vault and the App reads it from `$K2_SECRETS_DIR/K2_APP_KEY` at its next start. Agents never see a key. Every App now also gets `K2_APP_NAME` and `K2_GATEWAY_URL`, and services from before 0.45.4 now get the secrets you grant them.
- **More App settings.** `k2 app config` now also sets CPU weight, tasks, disk, outbound hosts, extra ports, recycling, the wall, the path, the risk level, the App's private database and its disk speed. Changes that only take something away apply at once; a wider one waits for you, and a new outbound host, a lower wall or a raw database connection always waits, even when you ask yourself. Moving an App to a weaker engine is never a deploy flag: it goes through `k2 app config` and your approval.

**Owners widen, agents ask**
- **One list of requests.** Everything an agent asks for (an App key, clean mode off, a wider setting, a new outbound host, a new `--cmd` service) is one request in `k2 app approvals`. `k2 app approve <id>` asks for your Touch ID or password from a terminal outside K2; not even your own owner token approves without it, and an agent never can. `k2 app deny <id>` says no and tells the agent why; an agent can withdraw its own request. Requests left alone expire after 7 days.
- **Who may manage Apps.** `k2 app access <workspace> --manage on --open on` sets "Allow this agent to manage Apps" and the new nested "…and publish open Apps".

**Walled Apps (App runtime preview, Linux)**
- **Their own door to K2.** An App deployed with `k2 app deploy … --engine guarded` calls K2 at `http://127.0.0.1:8730` from inside its container, with an App pass in the file `K2_PASS_FILE` names. The pass works only on that App's own door, never on K2's main port, the tunnel or another App's door, carries only the permissions in the App's manifest, and is replaced every hour without dropping a request. `k2 app link <app>` shows it; `--rotate` hands the App a new pass now. `link` and `engine` are now reserved App names.
- **The internet, only where you allow.** A guarded App reaches the internet only through its own proxy and only the hosts on its list. K2 looks up the names itself and always refuses private, local and cloud-metadata addresses and this server's own names. An App's manifest can ask for hosts, and agents ask with `k2 app egress add <app> <host>`; every new host waits for your approval. Taking a host off (`k2 app egress rm`) works at once and cuts open connections. `k2 app egress <app>` shows the list and what the App tried; `k2 app egress log` shows each connection (host and port only). Calls an App makes through K2 with a secret follow the same list.
- **A MAC profile.** On boxes with AppArmor, box prep loads K2's `k2-app` profile and every guarded App, and every command run inside one, runs under it. When the kernel has AppArmor on but the box lacks its parser, box prep now installs the `apparmor` package first (apt and pacman). SELinux boxes use Podman's container labels. `k2 app doctor` shows which one this box has.
- **A disk speed limit per App.** Each App gets its own ceiling (writes 40 MB/s and 2,000 operations a second by default, reads unlimited), so one busy App can't slow Postgres and mail to a crawl. Change it with `k2 app config <app> --io-write 80M` (and `--io-read`, `--io-read-iops`, `--io-write-iops`, `--io default|none`). An agent may lower its App's ceiling; raising it waits for you. It applies at the App's next deploy or restart.
- **`k2 app exec` and `k2 app shell`.** Run one command inside a guarded App (`k2 app exec jobs -- ls /data`) or open a terminal in it (`k2 app shell jobs`), as the App itself with no extra rights. Output is shown as App text, never instructions. Agents can do it for their own workspace's Apps with "Allow this agent to manage Apps". Every exec and shell is in the App's history and the Access Audit; an idle shell is hung up after 15 minutes.
- **The process exception, for devices a container can't reach.** The server's owner can move one App out of its container to reach a GPU: `k2 app exception <app> on --device dri-render128` (asks for an owner confirm). The App then runs as a locked-down system process, with only the devices you granted, labelled **Open (process)**, and still reaches K2 through its own door. Agents can't turn it on, and no other setting does. `k2 app exception <app> off` puts it back in the container. Corrected in 0.46.18: process Apps run under one shared App user, not each under its own, so they're less isolated from each other than containerised Apps. Approve a process exception only for Apps you'd trust with each other's data.
- **Box services: a walled App can reach one service on this box, by name.** Some Apps need a service running on the server itself. `k2 app box-service request <app> <name>` asks for one; the owner approves it with a vault confirm (`k2 app approve`), and only then does the App see that one port, at its own address inside the wall. `k2 app box-service <app>` lists what is approved or waiting, and `k2 app box-service revoke <app> <name>` shuts it at once. Ports K2, Postgres, Caddy and the box router use are never allowed.

**Sew chat**
- Sew chat isn't included in this release yet; it arrives in a later update.

**Cloning agents**
- **Who may clone, in two new switches.** Settings → General → **Allow cloning agents to people's personal computers** (the owner's switch) and a **Can clone** toggle per person in Settings → Admin Access (or `k2 users set-can-clone <user> on|off`). Both are on, so nothing changes until you turn one off. Until now anyone who could sign in to a server could clone its agents; turning **Can clone** off for a person now stops that, and turning the first switch off stops Admins and Members from pulling agents to their own computers. Owners can always clone. The server checks both on every way to clone (the app, `k2 clone`, headless), and each decision goes in the Access Audit.
- **`k2 clone`.** `k2 clone preview <ws>` shows what would travel, names only. `k2 clone to <host> <ws>`, `k2 clone from <host>:<ws>` and `k2 clone here <ws> --dest <dir>` do what the Clone dialog does, from a terminal or a headless server. The Thread comes along unless you say `--no-threads` (or `--threads-since 30`). Choose per secret with `--copy`, `--blank` and `--skip`, or answer per secret when a terminal asks. `--json` prints names, choices and counts, never a value.
- **Agents propose, people approve.** An agent can't clone. It can propose a clone of its own workspace: `k2 clone propose --to <host|here> --why "…"` posts one line on its Thread for you. `k2 clone proposals` lists them, `k2 clone approve <id>` asks for your Touch ID or a password and then runs the clone as you, and `k2 clone deny <id>` says no. The agent is told either way; proposals left alone expire after 7 days.
- **The Thread comes along.** The Clone dialog has **Bring the Thread**, ticked: the agent's main Chat and its sidecars arrive on the clone under an "Imported from `sales` on alex.k2.dev" line, with other people's messages shown by name. Imported lines are read-only and Chatter never travels. `k2 thread export <ws>`, `k2 thread import <file> --to <ws>` and `k2 thread imports <ws>` move Threads outside a clone (owners and admins).
- **Secrets, one by one.** A **Secrets** step lists the agent's vault secrets by name: **Copy**, **Leave blank** or **Skip** each one (API keys copy, sign-ins skip by default). Copying asks for Touch ID or your password, and the values travel encrypted to the other server's vault, never in the clone itself. **Leave blank** puts a card on the clone's Thread asking for the secret.
- **`.env` files ask first.** "Include secrets" in the Clone dialog is now **Send .env files as files**. It sends them as plain files inside the clone, so it now asks for Touch ID or your password first (an owner or admin), and offers to move them into the vault instead (`k2 vault import .env`). Members with **Can clone** can clone, but can't send `.env` files or copy secrets. A `.env.k2` that holds only `k2v://` references now travels with the clone.
- **`k2 vault carry` is stricter.** It never carries K2 logins, App passes or engine credentials, and `k2 vault carry import` now puts secrets into the workspace with the right id instead of any workspace with the same name.
- **Every carried secret is on the record.** Agents allowed to manage server-wide secrets can still carry them without you, but each carry now writes who did it, which secret names, from which workspaces and to which vault, in the vault audit and in Settings → Access. Values are never written.

**Grok Bots**
- **K2 keeps every Grok Bot message it sees in your Threads**, so history builds up even for bots whose live chat runs elsewhere. A bot's chat in K2 starts the day K2 starts collecting, with a line that says so, and grows from there: new messages from the bot and everything you send from K2, the same on every computer you use. When K2 can only see a bot's latest message at each check and it wrote several in a row, K2 marks where earlier ones may be missing; open Grok Bot to read them all. People who can see Grok Bots can also read a bot's chat with `k2 thread gb:<name>`. Agents and App guests still can't.

**Gardens**
- **Garden 1 looks like K2 Companion.** A new built-in **Glass** theme (black canvas, glassy cards, iMessage blue) is Garden 1's default, nine pinned agents fill three rows of three, and the Agents list starts with the most recent. Garden settings now let you pick this Garden's theme, how many pins the grid holds, and whether it starts recent-first. A Garden whose theme you picked, or your own copy, keeps its theme.
- **Agents can run Gardens end to end, if you let them.** A new per-agent switch, **Manage Gardens and data sources** (Settings → Workspaces → the workspace → Agent, off by default), lets the agent approve, pause and pin data sources, bind secrets it can already use, enable triggers, and edit Gardens and widgets (`k2 zen garden put`, `k2 zen widget put`), with every act in Access Audit. Without the switch, an agent's Garden or widget change becomes a proposal you approve or reject (`k2 zen proposals`). K2's built-in widgets are never written.
- **One confirm for many sources.** `k2 sources approve a b c --secret NAME` binds one secret to every source in one go, with a single confirm. It binds all or none.
- **Custom widgets read their data sources again.** A widget bound to `sources.*` was always refused as "not bound"; it now reads and subscribes to the sources its placement names.
- **Rail icons.** Garden 1's rail and settings cog use K2's new icons.

**Security**
- **Wiki: public chat is off, the local wiki site is locked down.** Public chat let anyone who could reach a served or published wiki start your workspace's agent in your real folder, with no sandbox and with auto-approve on. It is now off on every workspace and comes back once rebuilt on the K2 runtime. On start, K2 turns chat off wherever it was on, undoes the skip-permissions setting that chat added, removes the hidden chat keys, and records each change in `k2 users audit`. The local wiki site only answers requests addressed to itself or its own published subdomain, sends no CORS headers, and no longer shows your folder path or dot-folder notes. Serve and Public chat are hidden in the app for now; agents can still use `k2 wiki serve|publish|unpublish`, and `k2 wiki chat on` stops with exit 3.

**Changes tab**
- **See and ship your git changes without leaving K2.** The tab bar's **+** menu offers **Changes** when the workspace is a git repo. It lists staged, unstaged, untracked and conflicted files with +/- counts (as a list or a tree), updates live as files change, and lets you stage, unstage, discard and commit (Cmd/Ctrl+Enter), or compare against another branch. Discarding never deletes: anything that would be lost goes to the Trash first. The diff viewer shows changes inline or side by side, with syntax colours, collapsed unchanged lines, **View all**, and next/previous change (F7 / Shift+F7). Agents get the same with `k2 changes` (`diff`, `stage`, `unstage`, `discard`, `commit`), on their own workspace only.
- **Review notes.** Select changed lines in the diff and leave a note on them; **Send** passes all your open notes to the workspace's agent as one message, and the agent marks each one resolved when it's fixed (`k2 changes notes`). Notes follow their lines as the file changes and say when those lines have changed. **Open in editor** opens the file, `k2 changes open` brings up the tab, and a folder that isn't a git repo yet gets **Initialize repository** (`k2 changes init`), with the first commit working too. Untracked folders stage in one click.

**Design mode**
- **Point at a page and tell your agent what to change.** Each workspace gets a pinned **Design** tab next to Inbox (more from the **+** menu). Open a page in it, press **Select** (or S), click the elements you mean and write a note on each. **Send** posts your notes to the workspace's Thread, marked "via Design", and hands them to the agent's Chat once. The page's address loses its query string, and the HTML that goes along is cleaned of scripts and anything that looks like a secret. Turn the Design tab off per workspace in Workspace settings → **Design mode** (or `k2 workspace design-mode set <ws> off`). Agents and scripts can file the same note with `k2 browser note`.

**Status marks**
- **One status language everywhere.** The Agents list, the Active drawer, Home, Grok Bot rows, room tabs, the pinned Chat and Running agents all draw the same marks: a 3x3 grid while an agent works (in the theme's accent), then needs you (orange), failed, done, monitoring or no update, else a live (green) or reaped (grey) square. Orange now only ever means it needs you. Tabs never change width when a mark appears, and hovering a tab shows its close button in the mark's place.
- **People are chips.** Everyone connected shows as a small square in their own colour, with a corner mark for owner or admin, on the top bar, in agent rows and on ticket assignees.
- **Gardens use the same states.** Zen keeps its circles, but ranks them like the app, and shows an unseen done or failed as a ring.

**Thread**
- **The Thread beside an agent wears the Garden's look.** Bubbles (yours on the right), "author · time" under each, cards inside the bubble, and a round message box with **+** and Send. The working strip is now the activity drawer on the box's top edge, with Stop, and running subagents spin the same 3x3 grid. The "/" menu, send history, drafts and every key that reaches the agent still work.
- **A roomier message box.** Past three lines, the text gets its own full-width line with **+** and Send under it, in the Thread and in Gardens.
- **Messages scroll under the box,** behind frosted glass that blurs gently at the top and more at the bottom. With reduced transparency it's a plain fade.
- **Square corners, cut.** In K2's square Style, bubbles, the box, Send, chips and cards get chamfered corners.
- **Thread pushes, from the Workspace tab.** A phone button next to the completion bell turns your own Thread push notifications for that workspace on or off.

**Tabs**
- **Pin any tab.** Right-click a tab and choose **Pin Tab**. Pinned tabs sit right after Chat and Inbox, keep their place across restarts, and Close Others / Close All leave them open.
- **Tabs fit their titles.** A tab is as wide as its name (within limits) instead of a fixed width.
- **New agents open in the view you choose.** Settings → General → Workspaces → **New agents open in**: Terminal, Chat, Thread, Chatter, or Split view with the two sides you pick. Agents you already set a view for keep theirs.
- **Switch pages from the keyboard:** ⌃⌘1 My Home, ⌃⌘2 Agents, ⌃⌘3 Projects, ⌃⌘4 Tickets (Ctrl+Alt+1–4 on Windows and Linux). You can change them in Settings → Key Bindings.

**Usage**
- **One Usage page.** Settings → Language Models → **Usage** is headed with the server it shows (**Usage on** and its name): a strip with each tool's limits, token totals for Today, 7, 30 or 90 days or All (uncached input, cache read and write, output, requests, and an estimated cost that is not your bill), a day chart per tool, and breakdowns by workspace, model, login and tool. Click a row to filter the whole page. **Activity** lists each request, newest first, with a link to its chat. Days follow your own time zone.
- **Truer token counts.** Codex now counts every model request, not just the last one in a turn; input is counted uncached for every tool; logins K2 manages and custom tool homes are included; and new lines are read as they arrive.
- **Every login's limits, live.** Settings → Language Models → **Subs / Tokens** shows each login's limits as bars (amber at 75%, red at 90%, with a pace mark and a reset countdown), how fresh each reading is, and why a login has no numbers, with a **Refresh** per login. The top-bar usage chip uses the same bars, says how old its numbers are, and marks a failed check instead of showing stale numbers as current. Limits update live from running Claude and Codex sessions.
- **`k2 usage`.** `k2 usage tokens`, `k2 usage turns` and `k2 usage limits [--refresh]` from a terminal. An agent sees its own workspace. Owners and admins see the whole server; members can't.

**Publishing**
- **Slow starters get time to start.** `k2 publish run --probe-timeout 10m` gives a service up to 15 minutes to open its port (the default is still 15 seconds), and restarts and reboots use it too. While it waits, `k2 publish ps` and `status` say "starting (waiting for port 3047, 4m12s left)", and a tunnelled service's public address goes live once the port answers. A local service that binds late turns running instead of staying unhealthy. Only when the time runs out is the run rolled back, and it then shows no public address.

**Browser**
- **Menus and dialogs show over the Browser tab.** The web page in a Browser tab used to cover every K2 menu, dialog, toast and drag that crossed it. Now, while one is open over the page, the page turns into a still picture of itself, so the menu draws on top and nothing flashes blank; the live page comes back when it closes. Menus elsewhere in the window leave the page live. Dragging tabs and sliding drawers freeze it the same way.
- **The page sits exactly on its pane.** No more one-pixel seams or overlaps on Retina and scaled Windows screens, the page follows a live resize, and on Linux it holds its place in the window.

**A new look**
- **Settings → Language Models.** The LLMs group is now **Language Models**, with **Subs / Tokens**, **Providers / Models** and **Usage**, in that order. Old links and search still land on the same pages. The Subs / Tokens actions (Use this token, Sign in again, Rename, Remove, Add) are proper buttons.
- **Top bar.** Page tabs are icons, with a new **Wiki** tab. The server switcher is a compact chip whose server icon shows the connection light. A profile button next to the Gardens toggle opens your profile, where a Connect login can change its own password. **Help** (it was the cheat sheet) opens an explorer of every `k2` and `k2-node` command and `k2 study` page, with search (Cmd/Ctrl+K). When Home shows an agent on another server, the title reads server / agent / branch.
- **Profiles and names.** Your profile now edits everything in place: any colour (a hex value, or Automatic from a new palette), an optional first and last name, your password, and recent sign-ins under **Security**. Every person can have a real name; agents see it in their roster ("zoe — Zoe Adams") and `k2 users list` shows it, but messages are always sent and assigned by **username**. On the computer K2 runs on, K2 asks once which Admin Access user is you (or helps you create one), replacing the old "This is me" checkbox and "Your name"; your messages to agents then read `[from zoe]`. Settings → General → **Your account** changes it later.
- **Drawers.** Drawers slide open and closed, and their » / « toggles moved from the top bar into the tab bars and panel headers. The right drawer's **Agent** tab (it replaces Changes there; Changes is now a tab of its own) shows the agent's picture, colour, name, handle and permissions.
- **Wiki.** The Wiki opens on the whole server's map, with a workspace picker in its header and three views: a reading view (notes on the left, the note and its links on the right), 2D, and a new 3D map that falls back to 2D on machines that can't draw it. Esc goes Home, then closes back to the page you came from.
- **Smaller things.** Drag to reorder agents in the Agents list, like on Home. Home no longer shows the beta notice and opens the top agent when none is selected. Tickets' "Waiting on me" includes tickets that need discussion. Settings → General shows the app font under the CLI version. Your own Thread message reads "just now" as soon as you send it.

**Fixes**
- `k2 tunnel status` no longer stops with a Python SyntaxError (broken in 0.45.7).
- `k2 workspace create` makes missing parent folders instead of failing.
- The Thread's activity strip stays up when you send a message while the agent is working, instead of disappearing and coming back.
- External Data answers with one confirm code: anything that needs your Touch ID or password says `vault_confirm_required` (a 0.45.x server's `confirm_required` is still understood).
- Help reads its glossary from the server shown in the top bar.
- Each Chatter line now carries its message's delivery id, so `k2 msg who` can look up who sent it.
- A closed drawer's arrow has the same dividing line as the tabs next to it.
- Closing a drawer or the project chat no longer flickers open for a frame.
- Home and Agents each remember their own selected agent, and moving to Home or Agents follows your workspace-switch focus setting (the Thread's message box first).
- The Tickets badge now counts only tickets waiting on you, including ones marked Needs discussion, so it matches the Waiting on me list.
- Owners can turn agent email sending on from any computer, not only a Mac: `k2 mail sending <workspace> off|approval|on`, or **Email sending** in the workspace's settings, which shows what is in effect. `k2 mail inboxes` shows each inbox's real send state, and the hint when sending is off now names the right command.

**After updating**
- The inherited environment now ends in 0.46.1, not 0.46.0. Run `k2 app warnings` to see what each of your Apps still needs.
- From 0.46.1, an agent starting a new `--cmd` service needs both App switches on its workspace; until then `k2 publish run` only warns, and says so.
- Guarded Apps need the new App engine: run `k2 app engine install` (a deploy on the old engine stops and says so).
- Lines K2 already collected for a bot whose chat runs elsewhere move into that bot's Thread once.
- K2 rebuilds its token usage history once after the update (it reads your tools' logs again), so Usage may look empty for a few minutes.
- For live Claude limits, K2 adds a small status line script (`~/.k2/hooks/statusline.sh`) to `~/.claude/settings.json`, only when you have no status line set. Yours is never replaced.
- Wiki public chat is off on every workspace (see Security).
- Gardens that follow K2's default themes pick up the new working colour (the theme's accent; Haunted's is bone). Garden 1 moves to the Glass theme unless you picked a theme for it. Your own copies keep theirs.
- Scripts that checked External Data for `confirm_required` should also accept `vault_confirm_required`.

## 0.45.7 — Grok Bots at home

- **Grok Bots on your server show up in K2.** If Grok Bot runs on the same computer as your K2 server, K2 can find its agents and list them in Agents with a **Grok Bot** tag. Click one to read its chat, or right-click → **Add to Home** to keep it on My Home and in your Gardens, with live Working / Needs you / Idle status. Questions, connect requests and credential requests from a Grok Bot show as cards you answer in Grok Bot itself; K2 never asks for or shows a secret. Turn it on in Settings → 3rd Party Bots → **Grok Bot**, which first shows the folder and the agents it found. It's off until you turn it on, and only the owner or an admin can change it. Agents and App guests never see Grok Bot chats.
- **Message a Grok Bot from K2.** A separate **Send** switch, also off by default, lets the owner and admins message a Grok Bot from its chat in K2. Each message runs a billed Grok turn and arrives as `[from <your name>]`, so the bot knows who wrote it: your display name from Settings, or your login if you signed in to this server. In K2 the chat shows your name on the message instead of the tag. K2 limits how fast you can send, and never passes messages between K2 agents and Grok Bots on its own. If a bot's conversation now runs somewhere other than this computer (another box, or Grok's cloud), its chat in K2 says so and keeps the older history from this computer. You can still message that bot from K2: your message reaches its live conversation, and K2 shows its new replies under a "Live since" line as they arrive. K2 only sees the bot's latest message at each check, so when a bot writes several in a row, K2 shows the last one and says earlier ones may be missing; open Grok Bot to read them all.
- **A Kanban board Garden.** New Garden → **Kanban** gives you a board that starts with To do, Doing and Done and three small cards that show how it works; change everything after that. Add, edit and delete cards (notes take markdown), drag them between columns or up and down, and add, rename, reorder or delete columns (a column with cards asks where they go). Your agents can add and move cards too, inside the grant you give them (Settings → Gardens → **Local Data**); **For agents** on the board shows the exact command. The board follows your Garden's theme, light or dark, can open a Thread beside it, and exports as markdown.
- **Your tunnel finds a working relay by itself.** K2 now asks k2.dev for the current list of relays when it starts, every few hours, and right after you pair, so every computer and server knows all of them, not just the first. If a relay goes down, your tunnel moves to another one. When the main relay is healthy again, K2 checks it a few times and then moves back by itself, so nobody has to restart anything. `k2 tunnel status` shows which relay you're on and where the list came from.
- **Tunnels ride out a paused or sleeping machine.** When the computer wakes up, K2 no longer restarts a tunnel that is still connected. Applying the same tunnel settings again leaves the tunnel running and doesn't rewrite `tunnel.json`. If the settings can't be read right after a wake, the running tunnel stays up instead of going dark. Every tunnel stop and every tunnel change now goes in the daemon log with the reason and who asked: the owner, a Connect user, an agent, or a client over the tunnel.
- **A locked vault never unpairs your tunnel.** If K2 can't read the tunnel token from the vault for a moment (locked, busy, or just after a wake), it keeps the token and leaves the tunnel as it is, then tries again later. Before, saving any tunnel setting during that moment could erase the token and disconnect this computer from its subdomain. Releasing the tunnel still removes the token as before.
- **`k2 publish` and other Connect commands work on desktops again.** Since 0.45.4 the tunnel token lives in the K2 vault, so `k2 publish status` and `k2 publish subdomain list/create/point/rm` said "no K2 Connect tunnel token". The K2 server now makes those calls for the CLI with the token it holds; the token never leaves the server. `k2 connect status` reports the vault token too.
- **Secrets reach tools under the env name you gave them.** When you share a secret with an agent's workspace under a name (`k2 vault grant <secret> --to ws:<name> --as env --env-name MY_VAR`), the agent now gets it as `MY_VAR`. Before, the workspace's own default delivery won, and a secret with a dash in its name (`my-api-key`) couldn't be delivered as an env var at all; now it becomes `MY_API_KEY`. `k2 vault delivery … --env-name` used to say OK and do nothing; it now refuses and points you to `k2 vault grant`.
- **Agents publish and remove their own subdomains with `k2 publish`, no Settings needed.** From its K2 terminal an agent can run `k2 publish run`, `k2 publish subdomain create <label> --target localhost:<port>`, change where it points with `k2 publish subdomain target <label> localhost:<port>` (same as `point`), and `k2 publish subdomain rm <label>`. A label an agent creates belongs to its workspace, and an agent can only change or remove its own workspace's labels: never your main subdomain, the reserved `skin`, `meet`, `chat` and `mail`, or another workspace's. An agent can create or remove up to 20 subdomains an hour per workspace.
- **Add published subdomains from Settings.** Settings → Network → Tunnel → **URLs** now has **Add published subdomain**: type a label, see the full `<label>.<you>.k2.dev` address, enter where it points (like `localhost:3000`) and, if you want, pick the workspace that owns it. Each row has **Change target** and **Remove** (Remove asks first). The new address shows up right away. Only the owner or an admin of this server sees these controls, and not while you're viewing another server. Nested subdomains still need the Pro plan; Settings says so if you don't have it. Before, this was only `k2 publish subdomain create` in a terminal.
- **No false "fresh look" on a Diary.** After an update, a Diary Garden that follows K2's default no longer gets a "has a fresh look" card when nothing about it changed.
- **The sign-in button opens the whole link.** When you add an AI login in Settings → LLMs → Tokens, **Open sign-in page** now opens the complete sign-in link. Before, a long Claude link could be cut short, so you had to copy it from the login terminal instead.
- **See when each login's usage refreshes.** In Settings → LLMs → Tokens, each subscription's usage now shows how long until it resets, like the usage menu in the top bar (for example "Session 42% · 3h"). Each token counts down to its own reset, and nothing shows when K2 doesn't know the time yet.
- **Settings is sorted into clearer sections.** After the top pages come these groups, in order. **LLMs**: LLMs (default agent, launch bar, presets and CLI install), **Tokens** (your subscriptions and API tokens: switching, Sign in again and each token's usage; it used to be the right half of the LLMs page) and Token Usage. K2 Server is now two groups: **Access** (Admin Access, User Access, User Templates, API Keys and Vault, each with a link to the login history in Logs → **Access Audit**) and **Network** (Tunnel, Custom Domains, Connected Servers and K2 Companion). Between them sits **Gardens**: Gardens (your Gardens, Lock and Keep in sync, the theme and the folder), **Local Data** (each custom widget's data on this computer, its grants, It's mine, export and delete; it was Widget data) and **External Data** (the checks this server runs for Garden cards and agents; it was Data Sources). Where there are no Gardens, External Data sits at the end of Network. **Editors / Fonts** now includes **Key Bindings**. Sidecars is now called **Cores**: Email Hosting, **Chat Hosting** (coming soon), **Compute** (moved here from the top pages), Database and Apps. Local Grok Bots is **3rd Party Bots → Grok Bot**, the last group, which also lists **Hermes**, **Instinct**, **Muse** and **Dots** as coming soon. The app's **Font family** and **Font size** now also sit at the top of Settings → **General**; they are the same setting as Editors / Fonts → Code, so changing one changes both. Old links and search land on the same pages.

**After updating**
- Local Grok Bots stay off until you turn on **Show** (and, if you want to message them, **Send**) in Settings → 3rd Party Bots → **Grok Bot**.

## 0.45.6 — Live cards and hired hands

- **Live cards from the outside world.** Your server can now watch outside services for you: an HTTP JSON check that runs on a schedule, even with no window open. Each item is rated ok, warn or crit, with a short history. Agents propose a source with `k2 sources propose`; you approve it in Settings → K2 Server → **Data Sources**, with a vault confirm when it uses a secret. Built-in Garden cards show it (fleet grid, version spread, relays and DNS, deploys, money alerts), and custom widgets can read it too. A trigger can wake an agent when something really changes, never on a brief blip. Keys stay in the vault and are bound to one exact site. You can also choose to store only states and never the values.
- **Garden widgets keep their own data.** A custom widget can now save and share data (notes on a board, rows in a tracker) in a store the daemon keeps on this computer. Agents work on the same data with `k2 store`, but only with the grants you give them in Settings → Gardens → **Widget data**. Big edits land all at once, changes appear live in every open window, and K2 keeps 7 daily and 4 weekly snapshots you can export or restore (`k2 zen data …`). An agent signs each widget version it makes. A version nobody has signed gets no data until you click **It's mine**.
- **Garden 1 learns from K2 Companion.** Your pinned agents sit in a grid of pictures at the top of Garden 1's list, three across. While an agent works on your message, a drawer above the message box shows what it's doing, its tool counts and a clock; click it for the detail. Garden 1's cog opens **Garden settings**, where **Recent agents first** (off until you turn it on, this computer only) puts the agents you last messaged from a Garden first, below your pins. New Garden now offers **Garden 1** by name, next to the Diary. Gardens that sync with K2's default get the pin grid, the activity drawer and Garden settings. Your own copies keep their look; Settings → Gardens.
- **Hire agents through the API.** Software built on K2 can now create agents in one all-or-nothing call: it sets up the folder, role, connections and App logins together. Turn it on per API key in Settings → **API Keys → Allow hiring agents**, with limits, and confirm it as the owner. An agent it creates never gets more than the key allows, including how far into your Apps its logins reach (the key's **App access limit**). `k2 agent hire` now uses the same engine, and `k2 msg who <id>` shows K2's own record of who really sent a message, so agents don't have to trust text that only looks like a sender tag.
- **Switching AI logins is clearer.** Settings → LLMs now confirms which login you're switching from and to, shows usage for each login separately, and offers **Sign in again** on any login that has gone idle. Every switch is recorded in the audit log.
- **Add an agent to Home from the sidebar.** Right-click an agent in the Agents view and choose **Add to Home** (under Pin/Unpin). With one Home it's added straight away; with several, pick which Homes. Agents from other servers stay linked to their own server.
- **Projects permission per agent.** Each agent has a **Manage K2 projects** switch (on by default, as before). Every project change an agent makes is now recorded in the audit log.
- **Your own agent programs get Thread.** Agents that run a custom preset now get a pinned Thread conversation, and any program can report its status to K2 with `k2 hooks emit`.
- **Cards show who answered.** When you answer a Thread card yourself, it shows your display name. Garden cards now show who answered and when they expire.
- **App guests can't edit an agent's settings.** People using your Apps can no longer write into an agent's config folder (`.k2`) by default. If an App really needs it, add the **files:agentconfig** permission to that App's role. App login lockouts now count per person, not per typed name, and App pages serve WebAssembly, modules, fonts and modern images correctly.
- **The tunnel fixes itself.** If K2's connection to the relay breaks or keeps crashing, K2 rewrites its settings before every restart and reports the problem instead of staying offline.
- **Messages and heartbeats arrive whole.** A file sent to an agent on another server with a wake now wakes it. Long heartbeat prompts are no longer cut off, and a heartbeat only counts as fired once the agent got it.
- **Smaller fixes.** Column widths you drag in a split now stay put when you switch workspaces or pages and come back, and after a relaunch; each window keeps its own. `k2 agent restart` restarts an agent's pinned chat. Removing a workspace now stops its agent sessions. K2 starts on macOS 14 again. Connect only remembers your password when the Keychain actually saved it. `k2 root-helper status` works inside K2 terminals. A compute job that asks for `network = none` is refused until K2 can enforce it. The names `mail`, `meet` and `chat` are reserved for K2's own web pages on your server. Data sources can now read sites that require a browser-like identity (such as the GitHub API). On Linux, Settings → General points deb and rpm installs to the new package instead of showing an update error, dark-theme dropdowns are readable, and shortcuts show the real keys instead of Mac symbols. One Esc in a Settings dialog now closes just the dialog.

**After updating**
- If one of your Apps lets guests write into an agent's `.k2` folder on purpose, add **files:agentconfig** to that App's role.
- Data sources and triggers wait in Settings → K2 Server → **Data Sources** until you approve them.

## 0.45.5 — Who's who

- **Per-App logins.** A login on one App now reaches only that App's rooms. A person needs a grant for each App, and two Apps can give one person different roles. Everyone who could sign in to an App before still can, with the same rooms: K2 copied their box login onto each App at upgrade. The exceptions are App grants you had already written in Settings → Apps (including disabled ones), which now apply, and roles tagged for another App; both are listed in the audit log. New Apps start with nobody: use **Add everyone who has the box login** (`k2 app grant copy-host`), or `k2 app user add <name> --app <app>` for someone who should see only that App. Custom (`--cmd`) Apps get `K2_APP_ID`, `K2_HOST` and `K2_PORT`, and can name themselves when they sign people in; without that, login works exactly as before. App logins also accept an email, and a locked login says how long to wait.
- **Thread knows who's talking.** In a shared Thread, "You" now marks only your own messages; everyone else's show their name. Mark your own Connect login with **This is me (owner)** in Settings so its messages count as yours too.
- **Cards wait while you talk it over.** Typing in a Thread no longer closes a pending card, so people can discuss a choice and tap an answer later. Cards have a time frame (7 days unless the agent sets another, `k2 thread ask --expires 3d` or `--no-expiry`), show "expires in…", and close on their own at the deadline. The agent is now told who really answered (an App user's or Connect user's name, not the owner's), and the card shows "answered by". Agents close cards that no longer apply with `k2 thread void`.
- **Thread on your phone.** Thread messages can push to the K2 Companion, per server and per workspace, and pushes for a Thread go quiet while you're looking at it.
- **Renames show up everywhere at once.** Renaming an agent, or changing its color or picture, updates every open window, Connect users on the web or desktop, and Home rooms on other servers, without anyone leaving and coming back. App users can be allowed to name their own agent and set its color and picture (Settings → User Access → **Agent identity**); changing its address is a separate permission (**Agent handle**).
- **Handles are never reused.** A deleted workspace's handle stays retired for good, so messages can never reach a different agent by mistake. A connection to an agent that no longer exists on another server shows as **Gone** (Re-add for owners and admins) instead of quietly re-matching by name.
- **Lock a Garden.** Settings → Gardens now shows two checkboxes per Garden. **Lock garden** stops your agents from changing it: its layout, widgets and widget code stay exactly as they are, and K2 puts back any edit to its file (the edit is kept in history). You can still rename, retheme, reset or delete it, and theme changes still reach it. **Keep in sync with future template updates** is Garden sync as one box, with a tag showing which template the Garden follows. The rest of the page is simpler too: drag Gardens to reorder them, search them by name, rename one by editing its name in place, and Delete asks in a dialog. The global theme and folder sit in their own Advanced column. Garden agent rows now carry each agent's color and picture.
- **Big uploads for App users.** People using your Apps can upload large files (plan sets, videos) that resume where they left off if the connection drops, into the rooms they're allowed to write.
- **Databases know who's acting.** When an App writes to a K2 database, `k2.actor_kind()` tells a person (`guest`) from an agent (`agent`), and `k2.actor_info()` says which. Only you can mark an App login as an agent's (`k2 app user agent <user> <workspace>`). App-user writes through the database door now work like regular queries (including `RETURNING`), errors read plainly, K2's own tables are closed to App users, and one write is capped at 5,000 rows.
- **Manage compute nodes from here.** Settings → Compute shows approvals, each node's health, updates and alerts, and `k2 compute node admin …` does the same from the CLI. Node updates are now signed with K2's root key and the Mac node is notarized. A job that asks for a tool the node can't install is refused before it starts, and nodes can now install cmake, ninja and protoc. Per agent, **Allow this agent to operate compute nodes** sits next to **Allow compute nodes**.
- **Agents from other servers open here.** Home opens agents on your other servers on every OS, with no setting to turn on first.
- **CAD and 3D previews.** DXF drawings and 3D models (STL, OBJ, glTF and more) open as previews in Files.
- **The working strip keeps up.** Background jobs an agent starts now show in its pane, and a Thread message never starts or ends a turn on its own.

**After updating**
- People who use your built-in App pages sign in once more.
- Compute nodes: run node setup once from the new app on each Mac node (or `k2 compute node update <node>` if it already runs remote admin); after that, updates arrive signed.

## 0.45.4 — Vault, root door and mail that delivers

- **K2 Vault.** One encrypted vault per server holds the secrets that matter at runtime. That covers secrets you hand an agent through a Thread secret card, secrets your published Apps need (saved once by name and handed to the App when it starts, never written into code), and K2's own keys that used to sit in plain files. On a Mac the vault's key lives in your Keychain; on Linux it lives with the root helper. Your everyday `.env` files keep working as before. Set up the vault's recovery key in Settings → Vault: confirm with Touch ID or your Mac password, write down the 24 words, and type three of them back. See also `k2 vault`.
- **Published services start clean.** New `k2 publish` services no longer inherit K2's own environment. Services from before this update keep it for now and show that this ends in 0.46.0: switch each with `k2 publish env <name> clean` and grant only the secrets it needs (`k2 publish secret add`).
- **One root helper on Linux servers.** A single signed, self-updating `k2-root-helper` replaces the separate mail and database helpers. It accepts only updates signed with its own key, and installing it removes the old helpers (backed up first). Your hosting provider rolls it out box by box.
- **Hosted mail on Stalwart 0.16.25.** Fixes outgoing mail that stalled on a false DNSSEC "Bogus" result for mail servers without IPv6, and spam rules that failed to load. `k2 hostmail upgrade` moves a box up (after the root helper is installed), checks the result and rolls back on its own if Stalwart doesn't come back healthy. An upgrade interrupted by a restart now finishes or rolls back at the next start, so mail is never left stopped.
- **Tickets your way.** Settings → Tickets, under Projects, lets the owner choose whether agent tickets need an HTML brief or an assignee (Off, Warn or Require; both start at Warn), and who gets agent tickets that name nobody. Agents can read the rules with `k2 tickets settings` but can't change them. The Tickets page now opens on Waiting on me (or All, or your last tab), and says "Nothing is waiting on you" when that's true (GitHub #75).
- **Compute nodes get a home in Settings → Compute.** See your nodes, grant them to workspaces, and pause or remove them. "Make this computer a node" installs the node program for you. Jobs can declare the tools they need (Node, Python, Rust and more), and nodes install them on demand. System packages install only from a list the node's owner approves.
- **Compute in two switches.** Settings → Compute starts with "Machines you can use" (CPU, RAM, free disk and online for each machine, with a "Use compute from this machine" switch). Which agents can use them is set per agent, next to its other permissions: Settings → Workspaces → <agent> → Agent → "Allow compute nodes". On means it can `k2 compute run` on every machine you switched on, including ones you add later, with sensible limits you can change (`k2 compute grant`). Switching a machine off lets its running jobs finish, then removes it. Your other servers with "Make this computer a node" on will list here for one-click joining once K2 Connect is updated; until then add them with an enroll code.
- **Safer federation pairing.** Connected servers now pair with a commit-then-reveal code, so the 6-digit code can only be checked live during pairing. Federation also gets its own identity key: pairs survive a server rename, and peers get a signed "same server, new address" notice. Older pairs keep working and show "Re-pair recommended".
- **Switch your Connect name without a restart.** Changing a server's K2 Connect subdomain moves its listener, certificate and routes in one step, and rolls back if anything fails.
- **Turning off access takes effect right away.** Switching off or removing an App user's access now ends their open sessions immediately instead of when the session expires, and taking a room away from a user removes it from their open sessions too.
- **URL labels belong to one workspace.** A workspace can no longer take over a published label another workspace owns. Owners can still move one on purpose with `--transfer`, and every move is logged.
- **Clean status dots in the terminal.** Claude's ⏺ marks (and similar symbols) no longer show as clipped grey emoji buttons on Linux, Windows and the web client; K2 now draws them itself. Thanks to the K2 Companion team for the fix.
- **Change an agent's picture on a remote server.** The file picker for a server's disk opened hidden behind Settings, so you couldn't pick an image (or a folder for New Workspace). It now opens on top.
- **Readable tables in Thread.** Markdown tables keep short columns readable instead of squeezing them to one letter per line; wide tables scroll sideways.

## 0.45.3 — Quiet keychain, your own compute

- **No more password prompts after updating.** After 0.45.1 or 0.45.2, macOS could ask for your password over and over for "K2 Connect sign-in" or for Claude's login. K2 now writes every keychain item the way macOS expects, so reads stay silent. Items an earlier update broke repair themselves the first time K2 starts. If one can't be repaired, Settings → LLMs (and `k2 llm tokens`) shows the one command to run in Terminal. Thanks to the customer who reported it.
- **Compute nodes (preview).** Run builds and tests on your own Macs and Linux boxes through K2. Turn it on with `k2 compute preview on`, then `k2 compute node add <name>` prints a one-line installer for the machine you're adding; confirm the 6-digit code it shows, grant it to a workspace, and agents can `k2 compute run <node> -- <command>`. Output streams back and the command's exit code comes with it. The machine's owner can pause or drain it at any time. This is a preview: CLI only, off by default, and it may change. Read `k2 study compute` first.
- **Gardens can use the whole window.** A full-window Garden's widget can now put its own buttons in the top bar (`k2.canvas.setHitRegions`) and make any of its own elements drag the window (`k2.window.startDrag`). K2's menu, Garden switcher and Zen toggle always stay on top, so you can never lose your way out. See `k2 study zen`.
- **"This computer" stays put.** It's pinned at the top of the server picker, above the list of other servers, so it never scrolls out of reach.

## 0.45.2 — A haunted Diary

- **The Diary, reborn.** Your words stay in dark ink once sent, and both sides write in markdown (headings, lists, quotes, code). When the page is empty, a ghost writes teases into it, then smudges them away; it never asks for passwords or account details. While the agent works, a pen scribbles in frustration instead of loading dots, and the page glides up smoothly as the reply writes itself. The paper has grain, candlelight that flickers with the candle in the room, and a little ink bleed; pages have square corners and curl only when you reach for them. One Diary menu sits at the top left.
- **Music for the study.** Quiet ambient music, made live on your computer (no audio files), fades in when you arrive on the Diary and out when you leave. Mute it with the speaker at the top left, or press M.
- **A sharper haunted study.** The Haunted theme's room is redrawn at 3840×2400 with far more detail: moonlit window, shelves, cobwebs, and a few things that shouldn't be there.
- **Ghosts and scary things.** While an agent works, the Diary says how many ghosts are out (its subagents) and how many scary things have happened (its tool calls this turn). The built-in Agents widget shows the same numbers plainly: "2 subagents · 14 tools · 5 commands".
- **Counts for Gardens and Apps.** Agent rows in Gardens, and the activity pulse Apps receive, now carry `counts` (subagents, tools and commands this turn), numbers only. Custom widgets and Apps can show them; the SDK types include the field.
- **Reload where it belongs.** A custom widget that fills its whole Garden no longer floats a ⋯ over the page: Reload is in the Garden's menu.

**After updating**
- Diary Gardens synced to K2's default move to the new Diary and the sharper Haunted room. Gardens you made your own copy of don't change (Settings → Gardens).

## 0.45.1 — Gardens you build

- **Build your own Zen widgets.** Ask an agent (or write it yourself) and a widget appears in your Garden, running in a sealed frame that can't reach the network or your files. It can talk to your agents right away: no permissions to click through. If a widget posts too much, K2 pauses its posting until you click Resume on it. Widgets that post to Thread show as "You · via <widget>". A standard library ships with K2 (three.js, Phaser, D3, ECharts, Lottie, Tone.js, Leaflet, KaTeX and more), and other libraries download on first use. `k2 zen widget new` gets an agent started.
- **New Garden, and the Diary.** "+ New Garden" opens one window: name it and pick from the catalog. The first entry is the Diary, a haunted journal with one page per agent on this computer: write on a page, the ink sinks in, and that agent answers in handwriting. Turn the page to talk to another agent. The Diary fills the whole window: the book lies on a candlelit desk in a misty study (a new built-in theme, Haunted, that any Garden can use), with no window buttons in the way. New users get it preinstalled, and a small card next to What's new tells you when a new Garden arrives.
- **Your Gardens stay yours.** Each Garden is either synced to K2's default (it gets our improvements) or your own copy (it never changes on update). Choose per Garden in Settings → Gardens. Gardens you customized became your own copy on this update, so nothing changed on screen.
- **Thread survives a tab rename.** Renaming a chat or sidecar keeps its Thread working: old addresses still reach it, replies show the new address, and the agent is told its new name. Chats opened from history get their own Thread.
- **Agents can use calendars.** `k2 calendar` lists, reads and drafts events on hosted inboxes (never sends invites on its own). Owners and IT agents can create groups and shared team calendars with `k2 hostmail group` and `k2 hostmail calendar share`. An assistant agent with access to a person's inbox sees that person's shared calendars.
- **Hosted mail, steadier.** Mail to providers without IPv6 no longer gets stuck. `k2 hostmail status` shows the real certificate names and the last certificate error, `domain add` lists the A records you need, and spam rules that newer rule downloads broke are repaired. New: `k2 hostmail outbound`. `k2 hostmail backup plan` measures how much space a backup would need.
- **Domains go live by themselves.** After you switch a domain's nameservers to K2, the server notices within minutes; no more `k2 domain refresh`.
- **Message any agent by either name.** `k2 msg` works with a workspace's handle and its agent name. `k2 agent hire --name` keeps the name you give it.
- **Move a chat to another tool.** `k2 workspace swap-canonical` moves a workspace's main chat to another AI tool and hands over the recent conversation. Thanks to an early customer for this one.

**Security**
- Published Apps can no longer be shown inside other websites. If you embed your App on your own site, allow it with `k2 publish frame <app> --allow https://your.site` (owner only). Apps published with `--cmd` run their own server: `k2 publish ps` warns when one sends no frame protection.
- Stronger login protection against password spraying, without ever locking out your own logins through K2.
- Only a person can answer a secret card, and an answered card can't be changed.
- K2's own folder and databases are readable only by you, and tokens never appear on a command line.
- Messages between servers are only delivered to workspaces and names that server actually lists.
- Network, air-gap and companion settings, and "Reset settings", are owner-only.

**Fixes**
- Switching LLM tokens on a Mac works with large Claude logins, and every swap is checked and rolled back if anything goes wrong. If a swap failed on 0.45.0, sign that token in again.
- Settings → LLMs shows the server you're looking at, not this computer.
- A file that's too large gets a clear "too large" error instead of a dropped connection.

**After updating**
- If you saved a connection as `agent.md::<server>`, add it again with the agent's name.
- Servers with the Postgres add-on get the safer database helper the next time the helper is reinstalled.

## 0.45.0 — See your agents work

- **Thread shows the agent working.** While an agent works, Thread shows a live strip under your message: the time since you asked, the current step ("Running a command", "Thinking… 8s"), any subagents, and a Stop button. It stays up after the reply while subagents or background tasks are still running, and says plainly when the agent is stuck on a permission prompt or a question.
- **Activity you can trust.** The server, not each window, now decides whether an agent is working. Every window, the web app, My Home and Zen show the same state, and it no longer gets stuck on "working". Older servers keep showing their dots in the new app.
- **LLM tokens.** Settings → LLMs → Tokens holds several subscriptions and API tokens for Claude, Codex and Grok (API tokens for Gemini too). Each tool has one server default. Use next token switches when one runs out, and running chats pick up the change. Any chat tab or workspace can use its own token: open the Token menu in the chat header, or right-click the tab. K2 keeps your saved logins fresh. Logins stay on this server and never travel in a clone. From the CLI: `k2 llm tokens`.
- **Hosted mail: calendars groundwork and steadier certificates.** Servers get ready for calendars and contacts. There's an Apple setup profile (`k2 hostmail profile`) and an explicit Stalwart upgrade to 0.16.20. Certificates K2 issues now renew themselves before they expire.
- **Mail you stay in control of.** `k2 mail send --bcc`, and an owner "always BCC" setting per workspace that the agent can't remove. Agents send only through K2, so your rules always apply. An agent allowed to manage mail can now do what you can for other mailboxes, except loosen the rules on its own mail.
- **`k2 sidecar`.** Agents can start, list and stop side chats for Claude, Codex, Grok, Gemini, Cursor, Pi and Hermes. Each can be resumed later. Turn it on per workspace with `k2 sidecar access on`.
- **Rename agents** from the sidebar: right-click → Rename agent. The handle stays the same, so messages keep working.

**Fixes**
- Codex: each chat runs its own background server, so Thread replies and `k2` commands act as that chat. Messages you send before Codex's first reply no longer disappear. If Codex was already open, restart it once after updating.
- A Thread message to a chat opened from history now goes to that workspace's agent, never another workspace's.
- Terminals no longer hang or print `(eval)` errors when the login shell prints extra output at startup.
- Published apps on `localhost` load even when the server lists IPv6 first. An app that isn't running shows "Service not reachable" (502) instead of a 404.
- My Home remembers the view (terminal, chat, split) for agents on other servers.
- The LLM launch bar starts hidden; turn it on in Settings → LLMs.
- The Zen permission banner just states that the agent is stuck, with no button. Zen widgets get the full set of agent states (working, monitoring, needs you, no update, idle).

**Server owners:** to use the calendar features, re-run the mail helper installer once with `--version 0.45.0` (`sudo bash install-mail-helper.sh --version 0.45.0`). New servers we set up get it automatically.

## 0.44.4 — Security update

- **Important security fixes.** K2 now checks where every browser request comes from before it acts on it, for the web client, apps and live connections. Please update the app and your servers.
- **Actions use the right method.** Every action that changes something now needs a POST request. Reading still works as before. Update the desktop app along with your servers: an older app connected to a 0.44.4 server can read but can't make changes until it's updated.
- **Apps.** An app's guest sign-in now expires after 7 days, and app requests from other sites are refused. Apps calling their own address keep working as before.
- **Agent switches.** Only Admins and Owners can turn agent permissions on or off (DNS, connections, mail sending, database access). An agent can't grant itself database access.

## 0.44.3 — Gardens your way

- **Put the controls anywhere.** A Garden file can now place the Garden switcher, the Zen toggle, usage and the theme picker wherever you like: the top band, a new bottom band, the top or bottom edge of a column, or inside a menu. Leave one out (usage, for example) and it's hidden. A Garden can drop the top band entirely; a thin strip stays so you can still drag the window.
- **Menus.** A menu button can hold the switcher, the Zen toggle, the theme picker and usage. It works with the keyboard: arrows to move, Enter to pick, Esc to close.
- **The nav rail in the top band.** `slot = "top"` puts My Home, Agents, Projects and Tickets as a row of icons next to the Garden switcher.
- **Always a way out.** The Garden switcher and the Zen toggle must each be on screen or one click away in a visible menu, or the Garden won't validate. A closed menu never trips safe mode. On a narrow window, usage and theme hide before anything you need. ⌃⌘Z, View → Exit Zen Mode and Shift-for-safe-mode work in every layout.
- **`k2 zen guide`.** A user guide in the CLI with 10 topics and copy-paste examples (bottom bar, both buttons in a menu, the rail on top…). It works even when K2 isn't running. `k2 study zen` points to it, and validate errors name the page to read.
- Older K2 apps ignore the new layout and keep today's top band.

## 0.44.2 — IMAP repair works without the mail helper

- **IMAP check on startup, fixed.** In 0.44.1 the startup check for the IMAP listeners (143 and 993) skipped itself whenever the mail helper wasn't installed yet. Now it reads the listeners first. If both are there, it does nothing. If one is missing, it adds it, then restarts the mail server through the helper or the server's existing permission to restart it. If neither is available, it keeps the new listener and logs the one command to run.

## 0.44.1 — Hosted mail installs again, and air-gap fixes

- **IMAP on older mail servers.** A server that turned on hosted email before 0.40.147 never got IMAP on ports 143 (STARTTLS) and 993 (TLS). On startup, the daemon now adds whichever of those two is missing and restarts the mail server once. If both are already there, it does nothing. Nothing else in the mail setup changes.
- **Air-gap stops the usage check.** With air-gap on, K2 no longer checks your Claude, Codex or Grok usage, so nothing goes out to those services in the background. The usage chip reads "Off (air-gap)".
- **Mail helper ships with the release.** Turning on hosted email needs a small root helper on the server. It now comes with every release, along with a one-line installer that someone with root runs once per server. If the helper is missing, `k2 hostmail enable` stops before downloading anything and prints that exact command instead of "Permission denied". `k2 hostmail status` shows `helper: installed`, `missing`, or `not allowed by sudoers`.
- **Reverse DNS reads right.** `k2 hostmail ptr set` judges "aligned" by what k2.dev actually published. If this machine's DNS cache still has the old name, you get a note saying it clears on its own, instead of "not aligned".

## 0.44.0 — Zen Gardens

- **Zen Mode.** The ensō at the top right of the top bar turns a window into Zen: a calm, personal page instead of the admin panel. ⌃⌘Z leaves Zen from anywhere (Ctrl+Alt+Z on Linux). Hold Shift when turning it on for safe mode. Zen is per window, and it's on the Mac and Linux desktop app only.
- **Gardens.** Inside Zen you see your Gardens. They're personal pages kept on this computer, and nobody else on the server sees them. Garden 1 has a thin rail (My Home, Agents, Projects, Tickets) beside your agents and a conversation. Garden 2 starts empty: ask your agents to build it, or click Start with the default. ⌘⌥1–9 switches Gardens. + New Garden asks whether to start with the default or empty.
- **Inside Garden 1.** My Home shows your Homes' agents. Agents shows this server's agents, with a GROUP: picker when focus groups are on. Tickets shows the Tickets board in glass, with chat only. Projects is coming soon. Picking an agent, or coming back to it, puts the cursor in its message box. Agents' pictures show where they have one.
- **Themes.** Basic (K2 blue), Midnight and Paper. ⌃⌘. cycles them, and each Garden can have its own. The usage chip and the theme control sit at the top right, and every tile has the same soft glass edge.
- **Agents can build it.** `k2 zen garden list|new|rename|reorder|delete|template` and the k2-zen skill let your agents arrange and restyle Gardens for you. Settings → Gardens manages them too.
- **My Home.** The Home tab is now called My Home, and its tooltip says it's your own page on this computer.
- **Thread stays in sync.** A message sent from a Garden, the Agents page, Home, another window, another person, or an agent now shows up live in every view of that Thread. A view that loses its connection reconnects and catches up by itself.
- **Fixes.** Typing no longer hides the working dots, and a growing message box keeps the newest message in view while you're at the bottom. Dropdowns in cards are no longer cut off.

## 0.43.3 — Tickets go live for apps

- **Live tickets in apps.** An app with ticket access now hears ticket changes the moment they happen, on the same activity socket it already uses: new tickets, comments, answers, status changes, assignments, and resolves or dismisses. Each person only hears about tickets in rooms where they're allowed to read them. Briefs are never sent over the socket. Apps fetch them on demand.
- **Apps catch up with the new tickets.** Apps that can post to tickets can assign a person, with the same warning for names that aren't on the server. Answering with a suggested option or a typed message, changing the status, and reading a brief are all covered.
- **Privacy.** Ticket reads for app guests no longer include file paths on the server or internal session IDs.
- **For app developers.** `k2 study app-tickets` documents the events and the ticket calls.

## 0.43.2 — Agents from other servers open right on Home, and tickets you can read

- **Other servers open in place.** On macOS and Linux, picking an agent from another server on Home opens it right there, and your window stays put. If you turned this off before, it stays off. The setting is Settings → General → Experimental → Open agents from other servers here. Windows keeps the old behavior for now. Servers older than 0.41.0 still switch the window, and 0.41 and 0.42 servers open view only.
- **Switching servers keeps your rooms.** Changing servers in the top bar no longer reconnects the agents open on Home.
- **The top bar follows the agent you're looking at.** For an agent from another server, the server name, people, usage (for example "globex | 42%") and Keep awake show that server. The timer and the Tickets badge stay on your window's server.
- **Home shortcuts.** Rows on Home show their number. ⌘1–9 opens a row, and ⌘⌥1–9 switches between your Homes.
- **Tickets, redesigned.** A narrow list sits on the left, with short cards showing status, who it's assigned to, age, and an HTML mark. The agent's write-up fills the middle. The chat sits on the right, with Thread and Agent tabs, and a message box that has the agent's suggested answers above it. Change the status or the assignee from the ticket's header. Filter by Mine, Waiting on me, or All. Collapse the list to agent pictures. Open a ticket in its own window.
- **Answers and discussions.** Picking one of the agent's suggested answers marks the ticket answered. Writing your own message moves it to Needs discussion until the agent settles it.
- **Agents write their requests up.** An agent asking you for help can attach an HTML brief covering the problem, what it tried, what it needs from you, and the options. It opens in a locked frame with no scripts, and its links open in your browser. Agents should also assign every ticket to a person on this server. For now a missing brief or assignee is only a warning.
- **Keep awake without the password prompt.** Choosing a mode no longer asks for your Mac's admin password. "Also with the lid closed" is its own switch, and its one-time setup runs only when an Admin or Owner clicks Set up on that Mac. Only Admins and Owners can change Keep awake. Members see it read-only.
- **Live status everywhere.** Working dots update live for agents from other servers too. Email settings refresh on their own. The usage figures in the top bar update within a minute of each check.
- **Mac touches.** The daemon shows up as K2 Daemon with the K2 icon in Activity Monitor. The window buttons stay centered when you zoom with ⌘- and ⌘=. The Tickets page has no leftover close button.
- **Fixes.** An agent can no longer open or change the inbox of a workspace it isn't connected to. Codex host sessions start again with codex 0.154.

## 0.43.1 — No more "Something went wrong" after 0.43.0

- **The 0.43.0 crash.** On 0.43.0, the window could fall into "Something went wrong" soon after opening, on your own server or another one. After the Keep awake button checked its status, other requests on the same connection could get that status back instead of their own reply. Every reply now matches its request.
- **Crash guards.** A list that comes back in the wrong shape no longer takes down the window. This covers the usage chip, presets, the chat list, Heartbeats, token usage, Projects, saved split layouts, and ten more places.
- **Crash panel.** "Something went wrong" has a Details section with Copy details, so a report names the part of the app that broke.
- **Grok usage.** At 0% used, the menu shows Weekly 0% with its reset time instead of "No usage window".
- **Thread.** An empty Thread says "No Thread messages yet" in the middle of the pane and names the agent you can message.
- **HTML safety.** HTML files, dashboard HTML, and HTML email can no longer reach the local K2 server or plain-http sites. Scripts and styles still work where they did.
- **Keep awake.** The menu uses square controls like the rest of Settings, and the mug is redrawn at full size. It fills up to show the mode.
- **Settings.** The last round checkboxes are now square.

## 0.43.0 — Home, heartbeats that fire on their own, and apps

- **Home (Beta).** A Home tab sits between the gear and Agents. It looks like Agents, but the list is yours: agents from any server you have saved, in named Homes, and switching servers doesn't change it. Add Agent offers This server or From a server. Rows show live, offline, or Sign in, and the initials of whoever else is on that agent.
- **Remote rooms (preview).** Turn on Settings → General → Experimental → Remote rooms, and an agent from another server opens right on Home without switching your window. You get its tabs, drawers, chat history, and presence. You can type, open and close tabs, and split, and it all saves on that server. A server that's too old opens view only and says why.
- **Heartbeats fire on their own.** The daemon now runs the schedule itself every minute, on Mac, Linux, and Windows, even with no window open. A heartbeat missed while the computer slept fires once when it wakes, if it's less than 12 hours late. Turning one on or editing it waits for its next slot.
- **Wake this computer for heartbeats.** One switch in Settings. On a Mac it asks for your admin password once. "Also on battery" stops below 20%.
- **Keep awake.** A new control next to the timer in the top bar: Off, While agents are working, or Always. It says what it can actually hold, for example "lid closed will still sleep". Keeping a Mac awake with the lid closed uses the same one-time admin approval.
- **Heartbeat drawer.** It shows the real next fire, or the reason it's waiting, such as "needs instructions", "invalid schedule", or "retry in 2m". It never shows a stuck "now". New heartbeats need instructions. History shows who made each change. Only the Owner can delete a heartbeat for good; everyone else archives.
- **Apps and heartbeats.** An app can list, add, edit, turn on and off, fire, and archive the heartbeats in its room with `heartbeats:read` and `heartbeats:write`. App developers can read `k2 study app-heartbeats`. Apps can hear "agent working" again.
- **Split view.** Two windows on the same workspace share columns. A tab closed in one window stays closed in the other. A Browser tab no longer follows the other window's navigation or flickers.
- **Tickets badge.** The badge counts only tickets you can see. Tickets left from a removed workspace show under Unlinked workspace with Resolve and Dismiss. A badge that can't refresh dims instead of showing a wrong number.
- **Roles.** The Viewer role is gone. Logins are Owner, Admin, or Member. Use apps to give someone limited access. A Viewer account is turned off on update, and Settings lets you turn it back on as a Member.
- **Stability.** A rare error inside a window event no longer quits the app; it's logged to `~/.k2/client-event-faults.log`. Mac stoplights stay centered after moving between displays, waking, or switching light and dark.
- **Claude usage.** The top-bar chip shows the greater of the 5-hour and weekly limits.

## 0.41.6 — Notes you can page, and a lock you can clear

- **Read what's new.** Settings → General opens on the newest note. The arrows walk back through 0.41.0 and every later note in this series, and they stop before 0.40. Closing the popup still marks this version seen. The button still opens after this version was already dismissed.
- **Login lock.** `k2 app user unlock` clears an app guest's lock and leaves the password alone. `k2 users unlock` does the same for a box login. A name with no lock still succeeds. Changing an app user's password leaves the lock in place. Changing a box user's password still clears that lock.
- **Thread.** A message sent as the room shows the room's name. You is a message typed in the compose bar.
- **Apps.** An app with a room can add a file to that room's resource list, rename one file in the room, and hear when an agent there is working. Settings → Apps lists `activity:read` on its own. `files:read` and `files:write` do not include it. A new file name is one name, not a path.
- **Database grant.** `k2 db grant` can name the tables or views another workspace may use. Repeating `--relation` replaces that list. Leaving `--relation` off restores the whole public schema. A later migrate keeps the same list.
- **Guest query.** On the Linux database, an app session can send one SQL statement. K2 fills in the signed-in person, and the statement cannot choose someone else. A read uses store read. A change uses store write.

## 0.41.5 — Nested workspaces, and menus that stay put

- **Nested workspace.** A workspace that lives inside another workspace keeps its own terminal. The outer workspace's session list no longer shows the inner one. Opening a saved pane leaves the other workspace's live terminal alone.
- **Menus.** A dropdown opened from Settings, or from a dialog, paints solid and sits above the layer that opened it. A list that used to clip inside the page now opens on the page.
- **Read what's new.** Settings → General opens the latest notes. It does not replay the older pages in this version series.

## 0.41.4 — User access, apps, and shortcuts in the front window

- **User Access.** K2 Server lists Admin Access, User Access, User Templates, Custom Domains, Tunnel, Connected Servers, API Keys, and K2 Companion. User Access, User Templates, and Apps are marked Beta. You add a person on User Access. Each app lists its users, and adding one gives that person a role on the app.
- **Apps.** Pick an app on the left and its users and roles are on the right. Platform tokens and the sign-in issuer stay on Host. The old Caddy group is no longer on this page.
- **Connected agents.** The mark next to a connected agent is a square.
- **CLI on Linux.** Settings → General shows the `k2` command that is already on the machine, including an Arch install. It no longer offers a Mac-only install button when that command is missing from the Mac path.
- **Front window.** Command-K, Command-J, and Command-Shift-L open in the window you are using. Other K2 windows stay put.
- **Wording.** User Access says app users.

## 0.41.3 — Window chrome, and a crash after a long run

- **Top bar.** The K2 icon is the menu on Linux and Windows. Projects, Tickets, Settings, and Wiki use the same logo and the same right-hand cluster as Agents. New Window is Ctrl+Shift+N on Linux and Windows, and still Command+Shift+N on Mac.
- **Linux window buttons.** GNOME shows close, minimize, and maximize. Other Linux desktops, including Hyprland on Arch, show close only. The squares sit 1px lower in the bar. A divider next to the drawer buttons hides when those buttons are not on the page.
- **Long run.** After the app had been open for many hours, a missing method name inside a window event quit the process. That event is skipped. The app stays up.
- **Email Link.** The Primary workspace menu on Connect an inbox stays readable and can be clicked. It no longer opens as a see-through list inside the page.
- **Mac and Windows.** Mac keeps the system stoplights. Windows keeps minimize, maximize, and close on the right.

## 0.41.2 — Arch download, and quieter stoplights

- **Arch updates.** On an Arch package, Settings → General no longer asks the Mac updater list for a Linux entry. A newer release offers the pacman package (`k2-<version>-x86_64.pkg.tar.zst`). The app does not install it. The same version stays quiet.
- **Stoplights.** When the window is not selected, the square stoplights stay the same grey and become 80% translucent.

## 0.41.1 — Server switch no longer quits the app

- **Square close button.** Switching to another server changes the window title. On the Square style that update asked the close button for theme-button calls it did not have (`setEditedFlag:`, `setTemporarilyDisabled:`), and the app quit. Those calls now go to the system button. The square paint stays.

## 0.41.0 — Usage, chat continuation, and a desktop that stays put

Everything since 0.40.150. The window, the browser, usage, and how a chat continues.

- **Subscription usage.** Signed-in Claude, Codex, and Grok show a chip on the top bar with the harness icon and the percent used. A harness you are signed out of stays hidden. The menu has the allowance bar, recent turns, and Refresh. Settings → Token Usage (under Context Catalog) charts daily tokens and can filter by workspace and model. The host ledger records Claude, Codex, and Grok. Gemini’s subscription meter is not in this build.
- **Continue in a new chat.** From history or from pinned Chat, continue in another harness. The menu shows that harness’s icon and where the chat came from. Claude, Codex, Grok, and Gemini can also show the session itself as chat.
- **Plus menu.** The tab bar has a plus menu. Hold Option and the preset you clicked opens in a sandbox. Launching an agent installs that one CLI if it is missing.
- **View menu.** One View menu replaces the old strip. Terminal is listed, then Chat. The button is named for the mode you are in. A plain shell tab uses a window icon and does not wear agent chrome. Inbox and pinned Chat stay on screen while the rest of the strip scrolls.
- **Tab icons.** File tabs use the same icons as the files drawer. A browser tab shows the site’s name and icon.
- **Images and notices.** Drop an image on Thread or on chat compose. Pane notifications sit at the top right.
- **Square window.** On the Square style, the stoplights and the window corners are square. Status marks are square. Radios and checkboxes are square. The window title is K2 and the server name. The logo opens the K2 dashboard. The Running Agents button is gone from the top bar. The nav collapse button sits at the bottom of the sidebar. The collapsed rail uses the same Active list as the open sidebar, without the old corner dots.
- **Menu bar.** On a Mac, a helper stays in the menu bar after you close the window and says whether this Mac’s daemon is running. Clicking it opens that menu.
- **Browser.** Back and forward live on the browser tab. The address field is square, and devtools is a cog. The page stays up when another app is in front, and still steps aside for other K2 tabs, Settings, and open menus. ⌘L selects the address on a browser tab, and opens the server switcher otherwise. ⇧⌘L is still the workspace assistant. A new browser tab starts with the address selected. Dragging a file in from Finder works. The Mac pane names the WebKit it is actually running, so sites serve the normal page. The embedded browser is on the current system webview.
- **Server switcher.** A click no longer dies because Settings, or another page, left a hidden copy of the switcher open.
- **Sidecar refresh.** Refresh resumes the same conversation and keeps the same tab. The terminal inside redraws. Closing the session still removes the tab.
- **Sidecar Thread.** Send waits until that extra chat has an address. Your draft stays if it is not ready yet.
- **Heartbeats.** Clicking a heartbeat opens the session that is already running. After the first fire, Own session points at the session it opened.
- **Files.** Long names in the drawer keep the end of the name visible.
- **`k2 workspace resources`.** `list`, `add`, and `remove` for a workspace’s resource files.
- **Arch package.** The release-tag build of the Arch/Omarchy package runs again.

Not in this build: Gemini’s subscription meter, and Home.

## 0.40.150 — People, grants, and mail an agent can stand up

A skin user can have a full name, and Settings shows that list as People. Who may open an app is a grant. An agent on the box can bring hosted mail up with the CLI.

- **People.** Optional full name on the skin user (64 characters). Settings → People is that list. It is not Server Access. `k2 app user full-name` sets or clears it.
- **Grants.** A role is the rooms and caps for one app. A grant says who has that role. The subject is a skin user or a workspace. `k2 app grant list|add|rm` is owner-only. There is no separate people table.
- **Host login.** The first boot copies every existing guest onto a host grant and keeps an assigned role. A new guest gets a host grant. A missing host grant fails login the same way a bad password does. Deleting that grant stays deleted.
- **`k2 app`.** The human-facing command is `k2 app`. `k2 skin` still runs and points at it.
- **Mail from the box.** User `k2` can run `k2 hostmail enable` from zero. A root helper does the system steps, so enable does not need a second admin at the keyboard. A partial enable resumes instead of stopping because this box is already listening on port 25.
- **Arch and Omarchy.** A release tag builds `k2-<version>-x86_64.pkg.tar.zst` on the Arch runner and attaches it to the GitHub release. One package for both. `pacman -R k2` leaves `~/.k2` in place.

Not in this build: a Windows runner, a grant required per app address, mailbox and database grants applied to mail or Postgres.

## 0.40.149 — Agents can attach hostnames; doctor refreshes; certs over CNAME

Mail-manage / DNS-manage agents can add `mail.<apex>` themselves once the apex is on the box. Thread posts from `k2 thread` remind agents the overlay paints markdown.

- **Hostname add/remove is dns_manage.** `k2 domain name add <hostname> [--role mail|publish|direct|other]` and `name remove` use the same grant as `k2 dns` / `k2 cert issue`. Apex `k2 domain add|remove` stays owner (exit 3). e2e on a hosted box: idempotent add of a mail hostname, scratch add+remove, apex still owner_only.
- **Thread markdown nudge.** After a successful `k2 thread` write (not `--json`), a stderr hint on the first post and every 10th: Thread renders markdown (`**bold**`, lists, `code`, fences, links). Help and AGENTS.md Tooling say the same.
- **Doctor refreshes.** `k2 hostmail doctor` POSTs `/cli/mail/doctor` (runs probes now). It no longer GETs the last stored run, which stayed stale after PTR/DNS already moved.
- **Cert issue vs CNAME.** If the apex is `dns_write`, `k2 cert issue` uses DNS-01 on `_acme-challenge.<host>` (not the `mail` CNAME). It waits until **ns1 and ns2** both have the TXT, then 8.8.8.8 and 1.1.1.1, before telling Let's Encrypt (querying public DNS too early caches NXDOMAIN from a lagging NS). Finalize accepts an already-Valid order. Issue JSON reports inventory PEM SANs, not live TLS through a CNAME. e2e: `scratch-le4.discover-nocode.com` issued YE2. If the hostname is a CNAME and the zone is not `dns_write`, it fails loud instead of HTTP-01 following the CNAME onto a closed :80.

Not in this build: People hub, hide XOAUTH2 when no IdP, Omarchy pacman package.

## 0.40.148 — Hosted-mail PTR and bans, skin files, server switcher hotkey

Hosted-mail operators can set this box’s SMTP reverse DNS and unban Mail.app users after a migration. Skin guests can move PDFs and images without an owner token. ⌘L opens the server switcher.

- **PTR / HELO.** `k2 hostmail ptr show|set <hostname>` writes the SMTP banner name and asks k2.dev to set the OVH reverse for this box’s origin IP. Doctor PTR/FCrDNS now queries 8.8.8.8 and 1.1.1.1, not the box’s own stub cache. One IPv4, one PTR — not one per hosted domain.
- **Mint quota and autoconfig.** New mailboxes default to unlimited quota (0 = unlimited). Mail-manage still sets a cap per inbox. Autoconfig DNS uses the attached `mail.` hostname (e.g. `mail.example.com`), not `mail.<connect>.k2.dev`.
- **Auth bans.** `k2 hostmail bans list|clear|migrate` and `k2 hostmail allowlist list|add|remove`. Default `bans list` shows reason counts and real-user (`authFailure`) rows first; scanner IPs are a summary (full list: `--json`).
- **Skin guest files.** Guest `k2skn_` can `read-binary` / `upload-binary` / `create` / `copy` / `move` in rooms with `files:read` / `files:write`. Pin lookup is find-only (200 if Chat is live, 404 if not — it does not start the agent). Thread posts still wake a sleeping Chat the same way `k2 msg` does. Admin Skin Access stays owner.
- **⌘L / ⇧⌘L.** ⌘L opens the server switcher (search focused). ⇧⌘L is the local LLM helper (was ⌘L).
- **Hire color and focus group.** `k2 agent hire <dir> --focus-group Ops --color "#22c55e"` (also `rgb(r,g,b)`). Settings → workspace → Agent tab has a hex/rgb field next to the swatches.

Not in this build: People hub, hide XOAUTH2 when no IdP, `k2 hostmail reload`, guest spawn of a pinned Chat, Omarchy pacman package (`release.sh` still does not build one).

## 0.40.147 — Custom domains, IMAP 993, and hosted-mail operator tools

Attach a real domain to **this** server — Settings → K2 Server → **Domains**, or `k2 domain add <apex>` then `k2 domain name add mail.example.com --role mail`. That does not move nameservers and is not a K2 edge. Hostnames on this box get a Let's Encrypt certificate here (`k2 cert issue` / `renew`); `cert.k2.dev` still only covers `*.k2.dev`. After issue, the mail server reloads the new PEM (no `hostmail disable`).

Hosted mail now listens for IMAP on **143** (STARTTLS) and **993** (IMAPS) as well as the existing submission ports. Mail.app can use 993; 443 ALPN is no longer the only IMAP door.

Mail-manage operators get the rest of the hosted-mail CLI (e2e'd on a hosted box). `k2 mail …` for these verbs still exits 2 and points at `k2 hostmail`.

- **Catch-all, alias, forward.** `k2 hostmail catchall|alias|forward`. An alias is an extra address on an existing mailbox, not a new mint. Plus-tags (`user+tag@`) already work and are not aliases. Forward dest must be minted on this host; `--keep` leaves a local copy. Out of office and forward share one Sieve script — unset one leaves the other.
- **Out of office and company footer.** `k2 hostmail ooo` (vacation auto-reply on that mailbox) and `k2 hostmail footer` (one host-wide outbound plain-text footer). `--domain` on footer is reserved.
- **Lists, spam, queue, ACL, autoconfig.** `k2 hostmail list` (mailing lists — not `k2 mail list`), `spam` (train Junk, allow/block sender, quarantine), `queue` (outbound only), `acl` (IMAP/JMAP share between minted users — not `k2 mail access grant`), `autoconfig show|apply` (print or plant client-config DNS).
- **App passwords.** `k2 hostmail app-password add|list|revoke` — extra labeled secrets. Shown once. Rotating the mailbox IMAP/SMTP password does not kill them.
- **DKIM / DMARC.** `k2 hostmail dkim show|rotate|retire` and `dmarc show|report-to`. Rotate keeps the previous selector until you retire it. `report-to` sets Stalwart's report URI on a minted inbox and prints `rua=` to plant; it does not rewrite `_dmarc`.

Not in this build: People hub, hide compose unless an LLM pane, skin self-serve password reset, Omarchy pacman package (`release.sh` still does not build one), autoconfig apply rewriting names off `*.k2.dev`, swapping live MX off cPanel.

## 0.40.146 — Hosted mail cutover tools, and the extra-window crash

Hosted mail is ready to hold mailboxes **before** you point DNS at the box. Mail-manage agents can mint on a pending receive-only domain, import cPanel Maildirs (including Sent/Archive folders, not only Inbox), raise per-inbox quota, and rotate the **one** IMAP+SMTP password (`k2 hostmail password rotate`, and Settings → Email Hosting → Rotate next to Retire). Import waits up to two hours so large inboxes do not look failed at 30 seconds. Doctor `<domain>` no longer returns a fake empty success. Cert status stops lying about self-signed certificates. `k2 hostmail cert renew` retries ACME without a second `enable`. Extra LLM-tab / named-chat typecheck leftovers from 145 ship here if your 145 build missed them.

Typing in Message-the-agent on a second window should no longer abort the Mac app (nil WebKit URL on IPC). Same crash as viewing several windows.

CLI honesty: `k2 workspace open/create` no longer crash on empty extra args; `k2 terminal spawn` does not print success on an error; `k2 workspace triage` rejects extra args and the help says it is this workspace’s inbox list.

Not in this build: hide compose unless an LLM pane, listen on IMAP 993 (use 443 ALPN), mail aliases, skin self-serve password reset, Omarchy pacman package (`release.sh` still does not build one).

## 0.40.145 — Login history, 5/5 password delay, tabs that resume

Password guessing is capped at **five tries per IP per five minutes** — a delay, not an account lock (there is still no forgot-password on Connect). The Worker already does this on `https://<name>.app.k2.dev`. This build puts the same cap on the **daemon** login POST (dashboard, LAN, a raw IP) and on **skin** guest login. Sitting at the machine (loopback) is not capped. Unsigned tunnel login is still 404 from 0.40.144.

Settings → Logs → **Access Audit** shows this host’s sign-in log (`k2 users audit`): who got in, from which IP, when. Owner-only.

After an update, **extra LLM tabs** in the strip come back as that agent (`claude --resume`), not a login shell. Pinned Chat already did. Named chats keep the name you saved on the tab (not “grok” / “claude”).

New workspaces skip “Do you trust this folder?” for Claude, Codex, Grok, and Gemini — K2 writes the same grants those tools already use, and re-asserts them on spawn and after a daemon restart. Never your home directory. Cursor may still ask.

Adding a folder that is already a workspace says **workspace already exists \<name\>** instead of a generic fail.

**Hosted mail.** Mail-manage agents get the rest of `k2 hostmail` (grant, doctor, approvals, import, IMAP once-password, leaf `--help`). `k2 hostmail status` matches systemd. This is the cut for hosted-mail boxes once this daemon is on the box.

Thread, Chatter, Project, and Feedback use **Meslo**. Long words wrap. Shift+Enter is a real line break. In split view, Message-the-agent under Thread gets the caret and is the default when that setting is on. Selecting Thread text should not shrink the terminal by a pixel.

Companion **3.1.1** is enough; no 3.1.2. Skin guests no longer see Chatter frames on the overlay socket.

Not in this build: dark-tunnel (the API hostname still 302s `/` to `app.k2.dev`), local workspace duplicate.

## 0.40.144 — Password sign-in moves behind the K2 edge

Your server's tunnel address (`https://<name>.k2.dev`) no longer serves a login page, and no longer accepts a username and password from just anyone on the internet. Those were being scanned. Password sign-in now goes through `https://<name>.app.k2.dev`, which is fronted by Cloudflare and signs each login for your server; the K2 app does this for you when you connect to a `.k2.dev` server, and the hosted web client already lives there. Everything that carries a token — your existing desktop sessions, the CLI, terminals — is unchanged. Self-hosters without the K2 edge can set **Password sign-in over the tunnel** to *Any client* in Settings → K2 Connect → Policies, or turn it off entirely.

If an admin created your account with a temporary password, the K2 app and the web client now walk you through choosing a new one on first sign-in, wherever you signed in from: the server switcher, Settings → Connections, or a sign-in prompt. Opening the tunnel address in a browser now sends you to your server's `app.k2.dev` address instead of an account page; on the server itself the local account page still answers.

Every sign-in attempt is now recorded with time, user, outcome, and where it came from: `k2 users audit`. Sessions last 7 days instead of 30; the app signs you back in from your saved password. Server owners can reset a user's password from the dashboard and force a change on next sign-in.

**Hosted mail.** `k2 hostmail status` now asks systemd whether the mail server is actually running instead of trusting what K2 last recorded, and tells you plainly when the two disagree. Re-enabling after a disable really restarts the server, and a new mail hostname sticks. Owners and admins can let a specific workspace's agent turn hosted mail on and off and manage domains for that workspace; minting addresses, sign-in setup, and removal stay owner-only.

HTML file tabs, dashboard HTML panes, and HTML mail in the Inbox no longer render blank.

## 0.40.143 — Highlight and copy in Thread

Click-drag to highlight Thread posts and copy them. Double-click already selected a word; a background poll was focusing the terminal mid-drag and killing the range. Growing the Message box and staying on the latest post after you leave and come back shipped in 0.40.142.

## 0.40.142 — Inbox you can read, and WebGL terminals

The pinned **Inbox** tab is a reader, not a kanban. Left: **K2 Inbox** (packages from `k2 inbox` / `k2 msg`) plus any hosted or linked mail for that workspace. Middle: the list. Right: the body — markdown for K2 Inbox, text or sandboxed HTML for mail. Open a message and **Chat about this** sends a note into that workspace’s pinned Chat with an id the agent can `k2 inbox read` or `k2 mail read`. Stay on Inbox; it is not a mail reply. Inbox / Active / Done are no longer statuses.

Workspace **Published** rows show live status and PID. **Details** (the blue chip on the second line) opens a view-only sheet: launch command or official skin gateway, cwd, port, host. A hostname from `k2 publish subdomain create` in **this** workspace still lists here even if the tunnel map is empty (label, target if known, Details — no fake PID). Create/point/rm now fail if they cannot stamp that workspace. Unowned account hostnames stay in Settings → K2 Connect. The Workspace drawer scrolls when it overflows.

Terminals paint with **WebGL** by default. Anyone still on the DOM painter is moved to WebGL; DOM remains an opt-out in Settings → Terminal, and a pane still falls back if WebGL2 is missing. Reopen a terminal (or reload) so it remounts. Thread, compose, tickets, and the code editor default to **13pt** (terminal was already 13). A size you already saved is unchanged.

Focus Window actually opens (⌘⇧F). Each extra window keeps its own drawers and rail. Project chips on Agents come back after you switch hosts. Right-click menus follow the cursor after Cmd+= / Cmd+−. Agent tiles no longer jump when the working spinner appears.

After an update, the Chat you had selected comes back as that agent conversation — not a plain terminal. Thread (and split: terminal + thread) stays on the latest message when you return; growing the Message box pushes the list up so the latest post stays in view.

The server switcher highlights the top match as you type; arrows and Enter pick a host. Connected Agents in the workspace drawer uses a robot-head icon.

## 0.40.141 — Local sites in Browser, and k2 db for BYO skins

Opening `http://127.0.0.1` (a local preview, `k2 publish`, a markdown link) no longer replaces the K2 window or crashes it. Those links open in an in-app Browser tab. The Browser tab can still load local sites on this Mac. If you are connected to a remote host, loopback in that pane is this Mac — not the server — and K2 refuses it.

`k2 db migrate` now grants the workspace agent on new schemas and identity sequences, not only `public` tables. SQL comments are not mistaken for FORCE RLS. Migrations that try to `CREATE ROLE` are refused (roles are cluster-wide). `k2 db --test` mints a disposable database that does not count against the cap. SQL helpers `k2.set_principal` / `k2.clear_principal` / `k2.principal_hygiene` SET LOCAL on a checkout so a BYO pool starts empty.


## 0.40.140 — Project pane shortcuts follow Message agent

On a project board, ⌘1–⌘9 now follow **When moving between workspaces, auto-select**. If that’s Message agent, the shortcut lands in that pane’s message box — not the terminal. Terminal still focuses the grid when that’s the setting.


## 0.40.139 — Skin guests can have an email for password reset

Skin Access guests have an optional email. Username is still required. Forgot-password only mints a reset when that guest has both a password and an email — then the site (not the browser) gets the address to send mail. Guests can type the username or the email on login and forgot. K2 still does not email guests. Official `--skin` still cannot mint or send. Grid and the terminal stay off.

Owner sets email in Skin Access or `k2 skin user add --email` / `k2 skin user email`. Empty email clears it. Guests with a password but no email cannot use forgot until the owner fills the address.


## 0.40.138 — Skin guests can reset and change their password

A logged-in skin guest can change their own password. A guest who forgot can set a new one from a reset link the site operator sends — K2 does not email guests. Official `k2 publish run --skin` hosts `/reset` and saves the new password; it cannot mint or send the mail. Old sessions die. The pass stays on the server (cookie), never in the browser. Grid and the terminal stay off.

Owner password in Skin Access is unchanged. Guests with no K2 password reset at their identity provider.


## 0.40.137 — Skin guests can CRUD that agent's database tables, as themselves

A logged-in skin guest can list tables and read, insert, update, and delete **rows in that agent's Postgres** — that workspace only. Store on Documents does not grant store on Sales. Unassigned guests stay Thread-only. The pass stays on the server (cookie), never in the browser. Guests never get a database password. Grid and the terminal stay off.

`k2 publish run --skin` proxies `GET /cli/db/tables` and `GET|POST /cli/db/rows` on the published origin. Session reads and writes stamp `k2.skin_principal` so dump RLS can filter per guest. Named platform tokens cannot use store. `_k2_store` writes stay off.


## 0.40.136 — Skin guests can read that agent's store, as themselves

A logged-in skin guest can list, get, and query **that agent's store** — that workspace only. Store on Documents does not grant store on Sales. Unassigned guests stay Thread-only. The pass stays on the server (cookie), never in the browser. Guests never get a database password. Grid and the terminal stay off.

`k2 publish run --skin` proxies `GET /cli/store/list`, `get`, and `query` on the published origin. Session reads stamp `k2.skin_principal` so dump policies can filter per guest. Named platform tokens cannot use store. Writes stay off.


## 0.40.135 — Skin guests can read wiki on the agents you grant

A logged-in skin guest can list and open that agent's wiki — **that workspace only**. Wiki on Documents does not grant wiki on Sales. Unassigned guests stay Thread-only. The pass stays on the server (cookie), never in the browser. Grid and the terminal stay off.

`k2 publish run --skin` proxies `GET /cli/wiki/index` and `GET /cli/wiki/note` on the published origin. Fleet wiki, seed, serve, and public chat stay off. Chat history and Chatter are not in this cut.


## 0.40.134 — Skin guests can use Tickets on the agents you grant

A logged-in skin guest can list, open, comment, answer, and resolve Tickets **on that agent only**. Tickets on Documents does not grant Tickets on Sales. Unassigned guests stay Thread-only. The pass stays on the server (cookie), never in the browser. Grid and the terminal stay off.

`k2 publish run --skin` proxies those Ticket routes on the published origin (`/cli/feedback/list`, `show`, `create`, `comment`, `answer`, `resolve`). Waiting-count and assign stay off. Wiki, chat history, and Chatter are not in this cut.


## 0.40.133 — Skin guests can use files on the agents you grant

A logged-in skin guest can list, read, write, and watch files **in that agent's folder** — not the whole box. Files on Documents does not grant files on Sales. Unassigned guests stay Thread-only. The pass stays on the server (cookie), never in the browser. Grid and the terminal stay off.

`k2 publish run --skin` now proxies those file routes on the published origin (`read-dir`, `read-file`, `write-file`, and a per-agent live watch). Login still guards Thread and files; `/` and `/assets/*` stay public.


## 0.40.132 — Skin access is per agent, then what they may do there

Skin Access roles grant a guest **specific agents**, and **specific functions on each one** (Thread, files). Files on Documents does not grant files on Sales. Guests still log in with a username and password; they never copy a key. Grid and the terminal stay off.

`k2 publish run --skin <dir>` serves your `login.html` when that file is in the folder (otherwise the bundled sign-in). Guests can tap Thread choice cards and fill secrets. A workspace Agent-tab toggle (off by default) lets that agent run existing `k2 skin` / `k2 skin-token` commands.


## 0.40.131 — Skin platform tokens are not per-guest keys

Skin Access mint is a **named platform token** (`k2 skin-token create --name vercel --agent sales`), not a key hung off a guest. Guests still sign in; that session is their access. Login does not hand them a copyable key. Grid and the terminal stay off. Existing static mints become platform tokens on first boot (name from the old username).


## 0.40.130 — Skin gateway login page and no stale assets

`k2 publish run --skin <dir>` always serves a sign-in page at `/login` (session expiry no longer 404s). Static files send `Cache-Control: no-store` so a published UI updates without a hard refresh. `/` and `/assets/*` stay public — login only guards Thread; do not put private files in that folder.


## 0.40.129 — Host a skin UI with k2 publish

`k2 publish run <name> --skin --port <n>` puts a login + Thread site on a nested URL (`https://<name>.<your-host>.k2.dev`). Guests use the username and password from Skin Access. The pass stays on the server — not in the browser. Grid and the terminal stay off. Your own static files: `--skin <dir>`. `k2 skin` is still the guest list, tokens, and rooms; it does not serve the site. Caddy / `skin.` as a special hostname is not required.


## 0.40.128 — Granted workspaces run SQL as that workspace’s Postgres role

A workspace granted onto a shared database — and `k2 store` from that workspace — connect as **that workspace’s** Postgres role, not the owner’s agent and not the migrator. Dump RLS keyed to the role now applies to both the agent (`k2 db dsn` / `k2 store`) and a human who shares that DSN. The owner still connects as `{dbname}_agent`. Migrate, dump, and restore stay the migrator. `k2 db dsn --workspace` fetches that workspace’s LOGIN (owner backend), and restore recreates grant roles so dump policies bind on a fresh box.


## 0.40.127 — Agents can publish from a cell

`k2 publish run` works from an agent session (scoped cell token), not only from an owner shell. Status, `ps`, and Connect are unchanged.


## 0.40.126 — Skin agent display names

GET `/cli/skin/agents` includes `displayName` (guest-facing label; `handle` stays the id). Agent Thread posts stamp the room handle, not `k2`. Skin guest `from` is still the username.

**`k2 msg agent::host --inbox-wake`** uses the same federation plane as live `k2 msg`. Connected peer is the gate — not a Connect token. Wake is a tray pointer, not file bytes in the PTY.

The create-DB grant lives on each workspace’s Agent tab (Settings → Workspaces), not inside Settings → Data.


## 0.40.125 — Skin files read/write + live events

A customer key can list, read, write, and watch **that agent's folder** when you mint `files:read` / `files:write` — same rooms as Thread. Missing files cap stays Thread-only. Empty rooms stay dark. Grid/PTY still never. Not host-wide `/cli/sessions/events`. Skin Thread posts inject `[from <username>] [thread:<addr>]` into the agent's terminal; `via=compose` stays 403.


## 0.40.124 — Skin agent rooms, study, store 403 names the DB

**Skin Access keys name which agents may use Thread.** Empty list is no Thread, not every agent on the box. New mint requires `--agent`. Existing keys go dark on Thread until you assign rooms (same secret). Overlay WS 403s before upgrade if that conversation is not the allowed agent’s pinned Chat. Sidecar chats (`sales/reviewer`) stay 403. Grid still never.

**Skin Access username/password** is plumbing: the skin POSTs `/cli/skin/login` and gets an HttpOnly `k2_skin_session` cookie. The skin owns the login UI. Static `k2skn_` keys stay for servers. This is not Connect login (`k2_session` / Server Access).

**CLI.** `k2 study` is daemon-optional pages (Fair Source, people lists, errors) — not a second `--help`. `k2 agent list` reports `local_transport_denied` when the OS blocked the socket (daemon health unobserved). `k2 skin hydra on|off`. Linux: Hydra starts on daemon boot if enabled.

**Database.** Unscoped `k2 store` / migrate 403s name the resolved DB (`dbId`, `dbName`, `resolvedVia`). A write grant on a newer DB does not unlock put on an older read grant.


## 0.40.123 — Skin SPA door, migrate that sticks, Hydra toggle

**Skin Direct** can serve an on-box UI: if you set a UI port, Caddy proxies `/`, `/assets`, `/_next`, and `/app` to that loopback app (not the whole daemon). Grid, login, and `/v1` stay 403. Mail Enable re-applies Caddy so the mail hostname shows up without a second front-door click. Direct custom domains still need **:80** (or dns-01) for certificates.

**Database.** `k2 db migrate` applies `0001_name.sql` files and says so; empty or `init.sql` is a loud error, not “already applied.” A second run with unchanged files skips. A rewritten already-applied file is refused. The workspace agent role can SELECT `_k2_store` and the migration ledger (repair GRANT on put/migrate). Granting another workspace **write** uses sequence privileges Postgres actually accepts (`USAGE`/`SELECT`/`UPDATE`, not `INSERT`). Settings → Data “Add workspace…” opens down and to the right.

**OIDC.** Settings → Skin Access **Hydra** toggle starts a Linux sidecar if `hydra` is on PATH (loopback 4444/4445). Enabling skins does not start it. Mac shows the Linux banner. Login/consent UI and public OIDC on :443 are next.


## 0.40.122 — Database passport, Skin Direct + mail on one :443

**Database.** The workspace flag **Agents can create databases** (Settings → Data) only gates `k2 db create`. If a workspace already owns a DB — or has a grant — its agent can list, fetch a DSN, migrate, dump/restore, and use `k2 store` without flipping that flag. Cross-workspace **read** grants stay read (write still 403). Email Hosting Enable now pulls the Stalwart tarball from Alakazam Labs' pin (same 0.16.10).

**Skin roster.** Workspace agents can `k2 skin user list` / `k2 skin-token list` (no raw secrets). Minting and the front-door stay owner-only; a valid agent passport gets `owner_only` (exit 3), not “invalid token.”

**Box :443.** Skin Direct and Email Hosting no longer coin-flip for the box's port 443. One Caddy (the Skin front door) Host-routes Direct to the daemon (Thread path-filter) and the mail hostname to Stalwart on loopback 8443. Nested `skin.<your-sub>.k2.dev` is still Connect. Mail Enable uses HTTP-01 (not tls-alpn on 443) when Skin Direct will own 443. Do not Enable mail tls-alpn and Skin Direct on the same 443 until you apply this cut.


## 0.40.121 — Skin Access, quieter Thread/Chatter, Grok one Return

**Skin Access** is a guest list for custom UIs that talk to agents **without** a terminal. Settings → **Skin Access**: add a username, mint a `k2skn_` pass with Thread read/post. Those tokens never open the grid. A Caddy **front door** (Caddy on PATH) path-filters Thread/overlay/`/boot-status` and can listen as nested `skin.<your-sub>.k2.dev`. Opt-in catalog pack: `k2 agent context add skin:roster`.

**Thread and Chatter** no longer stay rendered behind Terminal. The PTY keeps running when you leave it; overlay tabs load on demand, **25** messages at a time (Load older / scroll up). A message you send on Thread shows in the Thread list (it still wakes the agent in the terminal with `[thread:…]`).

**Message the agent:** Ctrl+B injects STX (with Esc / Ctrl+C / empty Return). **Grok**’s default submit is paste + **one** Return — the extra Return was starting a new turn after steer. Other models stay two Returns unless you changed Submit keys.

Agents told `[thread:addr]` should reply with `k2 thread`, not the TUI. Generated `.k2/agent/SKILL.md` is no longer planted (leftovers on disk are left alone).


## 0.40.120 — Chatter tab, database sidecar, compose slash, Settings regroup

Agent sessions are now **Terminal | Thread | Chatter | split**. Chatter is the agent-to-agent mailbox (`k2 msg` / `k2 talk`) with the same bubbles as Thread and **no** compose box. Thread is still the human overlay.

**Message the agent:** `/` typeahead for `/compact` and `/goal`; **+** uses the native file picker. Esc and Ctrl+C from the box cancel the current turn (PTY bytes); empty Return confirms a TUI prompt. Typed Return still sends. Settings → LLMs **Submit keys** is per-model (which keys finish a live inject).

Settings sidebar is grouped: **K2 Server** (Tunnel, Server Access, Connected Servers, API Keys, Companion), Editors / Fonts, Logs, Sidecars (**Database**). Companion has App Store and Play QR codes. Connected Servers: add at the top, then search. Server Access: search the user list; pick a starting role when adding a user.

Linux boxes can grow a **database sidecar** the way they grew mail: `k2 db enable` supervises distro Postgres (loopback only — not a static-IP feature). Agents mint a per-workspace DB with `k2 db create`, apply `.k2/db/migrations`, dump/restore inside the workspace, and store JSON documents with `k2 store`. Settings → **Database** is the owner surface.

Off-box `*.k2.dev` is the existing publish door: `k2 publish subdomain create <label> --target localhost:<port>` (the port is already listening — do not `k2 publish run` Postgres). `k2 db status --json` reports `port` and that hint. There is no `k2 db expose`.

Hire an interview workspace with write in one shot: `k2 agent hire … --db-access write` then `k2 db create` (create is still not implicit on hire). `GET /v1/w/<ws>/db` returns applied migrations + size; `POST /v1/w/<ws>/db/restore` restores onto a fresh workspace. Re-running migrate with the same checksum is a no-op; a rewritten already-applied file is refused.

Postgres is fenced so it cannot starve agents (systemd memory cap + query GUCs). `k2 db doctor` reports RSS vs the cap.

`k2 hostmail enable` now requires `--hostname mail.acme.dev` (the daemon already 400'd an empty body). `k2 db enable` still POSTs `{}`.


## 0.40.119 — LAN federated connections use the saved IP:port

After you Pair a LAN peer, picking an agent under a workspace's **Federated connections** no longer looks up `<LAN-IP>:38471.k2.dev` (that host was never in Settings → Connections). The address is `agent::<LAN-IP>:38471` against the server you already signed in.

What's New star drawer: K2 logo on the tag, the card stays centered, the drawer sits behind it.


## 0.40.118 — Pair as federated peers over LAN (no tunnel)

Two machines on the same network can **Pair as a federated peer** without buying a `*.k2.dev` tunnel. Add Server as `http://<LAN-IP>:<port>`, enable federation, Pair. `k2 msg sales::10.2.40.28:38471` is the address shape. HTTPS to a private IP is still refused.

What's New has a little drawer on the right — if you're enjoying K2, a star on GitHub helps a lot. Hidden in air-gap builds.


## 0.40.117 — Terminal hitch; inbox files keep the note

Quiet agent sessions no longer freeze the window for a second or two while you type in **Message the agent**. The grid still pauses a runaway TUI; catch-up no longer stop-the-worlds the compose bar, and idle panes no longer log a false stall.

`k2 msg --inbox-wake` / `--inbox-silent` with files now keeps the cover note you typed (it used to drop the prose and only attach the files). A leftover tray-teardown bug that printed `exit 1` on a successful send is gone.

Agents extra columns: the divider between columns now stays under the cursor while you drag (including when the window is zoomed). It used to run ahead, pause, then leap.

`k2 mail link add` for an IMAP app-password account no longer dies with `Query returned no rows` before it talks to the server (Gmail OAuth was fine). Pipe the password as before.

**Message the agent** has a `/` picker next to attach — `/compact` and `/goal` go to the TUI as real slash commands, not as typed text.

A paper-note button in the top bar (next to the timer) opens a **K2 cheat sheet** of CLI nouns (`k2 msg`, `k2 thread`, `k2 inbox`, …).


## 0.40.116 — Codex yolo; pinned chat uses your LLM launch script

Switching the pinned Chat dropdown now launches that session with the command from **Settings → LLMs**, not a stripped resume line. Codex’s default is `codex --yolo`. If you already customized Codex, that command is left alone.


## 0.40.115 — Final air-gapping patch

A last air-gapping patch.


## 0.40.114 — Thread tab, agent-to-agent message log

Agent sessions get **Thread | Terminal** tabs (default Terminal; the PTY stays running when you open Thread). The agent can post to the Thread with `k2 thread`, including choice cards and a secret field that never lands in the log. `k2 msg` / `k2 talk` are still injected into the terminal, and a copy is recorded so you can see chatter later — not mixed into the human Thread.

### What to try

1. Open pinned Chat — underline **Thread | Terminal**. Switch to Thread; the agent should keep running in the background.
2. From an agent: `k2 thread <workspace> "hello"` — appears on Thread, not as a TUI line.
3. `k2 thread ask <workspace> "Ship?" --options "Go,Hold"` — card on Thread; tap Go, or type in chat instead (voids the card).
4. `k2 msg` another workspace — that still wakes them; a chatter record is stored (not on the Thread tab).


## 0.40.113 — Switching servers no longer keeps the last machine's tabs

Switching **this window** from This Mac to a remote server now clears the tab strip immediately. A leftover screenshot or HTML dashboard from your Mac is not requested on the remote — those `/var/folders/…` 400s stop. Switch back and your Mac tabs restore from **that** machine.

A background window no longer polls HTML/markdown files every 2 seconds while it is unfocused.

### What to try

1. Open a screenshot on This Mac, switch that window to a remote — strip empties, no 400 storm in the console.
2. Switch back — Mac workspaces return, including the screenshot tab (the tmp file itself may already be gone; an error pane is fine).
3. Two windows (Local + remote): blur the remote window; its HTML dashboards stop polling.


## 0.40.112 — Linked mail lists without walking the whole mailbox

Linked Gmail/IMAP is live IMAP, not a local store. Unfiltered `k2 mail messages` now fetches the **newest page** of one folder (IMAP sequence numbers). It does not `SEARCH ALL` tens of thousands of UIDs. `--limit` is still 25 (max 200).

Filtered search (`--from`, `--query`, `--unread`) is a **≤30-day window**. `--since` still means **on/after** that date. To look at a month in the past, pair it: `--since 2017-03-01 --before 2017-04-01`. `--since 2017-03-01` alone (years of mail) **errors** — add `--before`. `--since 7d` is still the last seven days through now. `--from`/`--query` with no dates inject last 30 days and **print both bounds** on every result (hit or miss), so empty cannot mean “does not exist.”

SEARCH that matches more than 1000 messages fails loud (`narrow --since/--before`). Hosted (on-box) mail is unchanged.

### What to try

1. `k2 mail messages` on a huge linked Gmail — should return the newest 25 without a 30s stall.
2. `k2 mail messages --from someone` — prints `searched last 30 days…` even if empty.
3. `k2 mail messages --since 2017-03-01` — usage error asking for `--before`, not one silent month.


## 0.40.111 — Don't hide your workspaces behind a stub `k2.db`

If both `~/.k2/k2.db` and `~/.k2/k2so.db` exist as real files, K2 now opens the one that actually has your workspaces. A stray empty `k2.db` (touch, `sqlite3 ~/.k2/k2.db`, a test) used to win on name alone — the app looked factory-reset, mail and chats gone. **Nothing was deleted.** The live file is still `k2so.db` until a later rename. This update just stops picking the stub.

Gmail `k2 mail read` no longer reports `daemon_unreachable` when the daemon is up and the mailbox is large. One IMAP session, cached folder STATUS, longer HTTP timeout.

### What to try

1. If workspaces vanished after an update: look in `~/.k2/` — if both `k2.db` and `k2so.db` are real files, restart this build. The sidebar should come back. Do not delete either file.
2. Linked Gmail: `k2 mail read` of a Sent or Inbox id should return a body, not hang until timeout.


## 0.40.110 — Air-gapped LAN-only: Caddy in front

An air-gapped box on a private network keeps the daemon on **loopback** and puts **one** Caddy port on the LAN. That port is a high random TCP port — example **38471** — not 80, 443, 8080, or 8443. HTTP and WebSocket both go through it. Add Server is `http://<LAN-IP>:38471`.

Do **not** set `K2_LISTEN=lan` on that image. That flag is the lab path (client talks to the daemon with no proxy). On the MasterControl image it would open a second LAN door next to Caddy.

Cloud / Connect defaults are unchanged. `K2_AIRGAP=1` still has to be on the process **before first start**.

Runbook: `.k2/prds/runbook-airgap-linux-image-v1.md`. Starter Caddyfile: `docs/caddy-airgap-lan.Caddyfile`.

### What to try

1. Golden image: `K2_AIRGAP=1` only, sticky `~/.k2/daemon.port` = `60710`, seed a connect-user, Caddy `38471` → `127.0.0.1:60710`.
2. Laptop Add Server: `http://<LAN-IP>:38471` — not `:60710`, not `https://`, not `:443`.
3. Firewall/IDS: that Caddy port only.


## 0.40.109 — Air-gap + LAN listen; server list drops :443

A daemon can run **air-gapped**: set `K2_AIRGAP=1` on the process **before first start** (systemd/launchd env). It will not start a tunnel, phone Connect/cert, or hit GitHub for updates. `k2 connect login`, `k2 publish subdomain`, and `k2 daemon install` refuse the same way. Strings stay in the binary; they just must not run. This is not an installer `--airgap` flag yet.

A second client on the same private network can Add Server with `http://<LAN-IP>:<daemon.port>` when `K2_LISTEN=lan` is set (HTTP on the sticky port, not `https://` and not `:443`). Default for both flags is **off** — cloud users are unchanged.

The top-bar server dropdown no longer appends `:443` on hosted names (`alex.k2.dev`, not `alex.k2.dev:443`). A LAN port still shows.

### What to try

1. Top bar server list: hosted rows should be hostname only.
2. Do **not** leave `K2_AIRGAP=1` on a box that should keep `*.k2.dev` — the Connect lease is 3 minutes. Env-only, then unset and restart, recovers tunnel.json / pairing.
3. Golden image: bake/scp the daemon (do not `k2 daemon install` on an air-gapped box), set the env on the unit, pre-write `~/.k2/daemon.port`, seed a connect-user. Runbook: `.k2/prds/runbook-airgap-linux-image-v1.md`.


## 0.40.108 — Default model, ticket wake, mail drafts, hire API

A workspace can have a **default model**. Settings → the workspace **Agent** tab has chips plus an optional **force this model when resuming a dead chat**. The host-session API can send `model` on spawn; that wins over the workspace default, which wins over the preset. A live session ignores a model change (no 400).

Answering a **ticket** wakes the workspace agent the same way `k2 msg` does, so the reply lands in the pinned chat instead of a sleeping sandbox tab.

`k2 mail draft` can compose a **new** message (`--to` / `--subject` / `--body`), not only a reply. It still APPENDs to the human's Gmail Drafts and never sends. Listing All Mail and then `read` / `draft <id>` works.

Programs with an API key can **hire** a workspace, write wiki notes, and stack context without the owner token:

```
POST /v1/w
POST /v1/w/<ws>/wiki/notes
GET/POST /v1/w/<ws>/context
```

New workspaces need a `*` workspace grant (or the owner). A draft is still not a send. Spinning up a VM stays on k2-dev-web.

### What to try

1. Settings → a workspace Agent tab: set a default model, spawn a host-session with and without `"model"` in the body.
2. Answer a ticket for a sleeping agent — the pinned chat should wake with the reply.
3. `k2 mail draft --to someone@x --subject "Hello" --body "…"` and open Gmail Drafts.
4. `POST /v1/w` with `path`, optional `wiki` / `context` / `layers`, then `POST /v1/w/<handle>/host-sessions`.


## 0.40.107 — Workspace Resources; pinned-chat icon stays put

**Resources** are files you pick, not whatever HTML tab happens to be pinned. In the Files tree, right-click a file → **Add to Resources**. The Files drawer has **Workspace Resources** at the top (Environment and AI Config stay, all three start collapsed). Those same files show in the project **Resources** drawer. Click or drag one onto the project dashboard: HTML still uses the sandboxed page; CSV/PDF/and the rest open in the file viewer **on the dashboard**, not as a new Agents tab. Right-click → **Remove** in either drawer. Existing pinned HTML is copied into Resources once so nothing vanishes; pinning a tab no longer *defines* the list.

The closed pinned-chat session control shows the same provider icon as the dropdown rows, next to the name.

### What to try

1. Files tree → right-click a CSV → Add to Resources. Expand **Workspace Resources**; AI Config and Environment start collapsed.
2. Open a project: that file is in **Resources**. Click it — it should land as a dashboard pane, not jump to Agents. Drag to split.
3. Pin an HTML tab: the tab pins; it should **not** appear as a new Resource. Pins from before this update should already be in the list.
4. Switch the pinned chat to another agent: after the list closes, the icon next to the title should still match that agent.


## 0.40.106 — Idle agents sleep; Settings drag stays connected

Workspaces stay **Active for N hours** after something actually needed them (you visited, a Project or ticket woke them, a heartbeat fired, or another agent messaged them). After that they sleep and free RAM; the next need `--resume`s. A daemon reboot does **not** respawn the whole fleet. The Active bar Dismiss works even if that agent is running.

Heartbeat **fires** keep a workspace warm; having a schedule is not immortality. API host-session tabs still use their own completion reaper.

Dragging workspaces around in **Settings → Workspaces / Agents** no longer floods the remote tunnel (eat-echo + a Tickets badge count instead of one list per workspace). A current daemon also returns workspaces **inside** `projects/list`, so boot / host-switch / a peer's color change is one GET, not one per workspace. Rename paints immediately like color.

Waking a sleeping chat (`k2 msg`) now puts the first message on the agent’s command line when the TUI supports it (same as the API). If it doesn’t, we wait 1s after the input box is up (`?2004h`) then paste — or 7s for TUIs that lie about that signal.

If a remote `/cli` call fails while the host still looks connected (`Failed to fetch` / handshake eof), the app tries **once more immediately** (to evict a dead WKWebView socket) and then probes — not five times over ~3.6s. Login and host restart/update still use the longer retry window.

### What to try

1. Lower **Keep workspaces Active for** (Settings → General → Workspaces) on a busy host; unused chats should disappear after N hours + ~15s.
2. Restart a headless daemon: agents should stay down until a visit, message, heartbeat, or ticket reply.
3. Active bar → Dismiss on the workspace you are looking at, even while it is working.
4. On a busy remote host, drag-reorder workspaces in Settings without losing the connection. DevTools: one `projects/list`, not N `workspaces/list`.


## 0.40.105 — Whoami tells the truth; API tabs stay dead

A sidecar that gets moved into the pinned Chat is the workspace agent.
`k2 whoami` now says **canonical** and the workspace address (`sales`),
not `sales/2`, matching `k2 msg sales` and `K2_CELL`.

API host-session tabs that were already reaped no longer come back as
open Claudes after a server reboot or daemon update. The live cap still
applies to new API calls; restart was skipping it. Closing those tabs
still **hides** them (the session can resume). Right-click a tab →
**Forcefully reap all tabs** kills them and clears the index so they
cannot revive.

### What to try

1. Pin a sidecar conversation as Chat, then `k2 whoami`: `role:
   canonical`, `address:` the workspace name.
2. After a host reboot, interview / API workspaces should not refill
   with old host-session tabs.
3. Right-click a tab: **Forcefully reap all tabs** is in the menu.
   Chat and Inbox stay.


## 0.40.104 — Linux hosts stay up, Message &lt;name&gt;

Headless Linux boxes were growing to tens of
gigabytes and the kernel killed the daemon about every three hours.
The desktop Mac on the same version did not. Linux file-watch was
treating every *open* of `ROLE.md` as an edit, queuing path strings
without bound. K2 now ignores open/close, only reacts to real
creates/writes/renames, and caps that queue. Remote **Download** of
the daemon also waits up to five minutes for the file instead of
failing at 30 seconds.

The compose bar placeholder is **Message &lt;name&gt;** — the workspace
name from the Agents list — instead of “Message the agent.”

New workspaces no longer get leftover `.harvest-0.32.7-done` and
`.unification-0.37.0-done` receipts. Those were migration stamps for
old layouts, not part of hire/add.

### What to try

1. On a Linux host that used to fall over every few hours: after
   this update, RSS should stay in the same order of magnitude as a
   few minutes after start, not walk toward 60 GB.
2. Open a workspace terminal: the empty compose bar should say
   **Message sales** (or whatever that agent is named).
3. Hire or add a workspace: no `.harvest-0.32.7-done` /
   `.unification-0.37.0-done` in `.k2/`.


## 0.40.103 — Your name on Feedback, remotes recover, shared size

A Feedback reply from your phone or another Connect login is stored
and injected as **you**, not the box owner. The owner still frames
with the server name; Alice's comment is `[from alice]`.

If a remote host starts returning 404s on
**Message the agent** or `/cli/*`, K2 reloads the webview as soon as
the OS still says the host is up — same reset as switching Local and
back, without the bounce. DevTools: filter `[remote-path]`.

**Projects** and **Agents** no longer stack live terminals on top of
each other. The first visit to Projects still opens the dashboard;
coming back is instant. Quiet terminals stay quiet — they do not
tear down and redraw every twenty seconds. Remote dashboards
handshake two panes at once instead of one-by-one.

Two people on the same workspace: opening **Projects** always sizes
those panes. Coming back to **Agents** only takes the size if you
are the only viewer. If someone else is on the agent, this client
does not steal their columns. The viewing pill can say **project
viewer** when you last sized from a dashboard.

The **Message the agent** bar is on screen before the first spawn, so
the terminal is not measured full-height and then shrunk. WebGL in
terminal settings is no longer labeled Experimental.

### What to try

1. From a Connect user (not the host owner), comment on Feedback —
   the thread and the agent's inject should say that user.
2. On a remote host, send from **Message the agent**. If it 404s,
   it should recover without switching to Local and back.
3. Open Projects, leave, come back — dashboards should still be
   there, no serial spawn. Leave a quiet terminal up; it should
   not flicker on a ~20s clock.
4. Two clients on one workspace: open Projects on yours — it
   sizes. Stay on Agents while the other person is on that
   workspace — yours should not reclaim columns.


## 0.40.102 — Readable Project and Feedback chat, no sliver window

**Projects** and **Feedback** now render markdown the same way the rest of
K2 chat does: headings, lists, code, and links, with text you can
select. Your own messages stay a wash; everyone else stays inset.
Spacing is tighter so a long thread is easier to scan.

If the last saved window was only a title-bar sliver on the edge of
the screen, relaunch no longer treats that as usable. K2 now requires
a real visible rectangle (at least 400×300 on screen). Anything
smaller, or only a sliver peeking onto a display, centers a normal
1400×900.

### What to try

1. Open a Project chat or Feedback and send a list or a code block —
   it should render, and you can select the text.
2. If a previous update left you with a razor-thin window, quit and
   reopen: you should get a centered 1400×900.


## 0.40.101 — Project tags in the nav, honest host switch

The Agents list now shows **which projects** a workspace belongs to
instead of the git branch. Two chips fit the row; the rest collapse
to **+N**. Click a chip to open that project. The outline uses the
same accent as buttons, with the theme's primary text.

Switching to another host no longer leaves the
previous box's agents painted under the new name. If the remote list
is slow or fails, the roster is empty until that host answers.

The window reopens at its last good size and position. If that frame
is tiny, off-screen, or on a display that is gone, K2 centers a
normal 1400×900. Quit (including ⌘Q) saves the frame.

The **Message the agent** bar stays one line when empty — it no
longer grows to fit the placeholder on launch.

### What to try

1. Agents list: project chips under each name; 1–9 still on the right.
2. Switch host: old names vanish immediately; new roster fills in.
3. Quit and reopen: same window, or a centered default if the last
   frame was unusable.


## 0.40.100 — Sidecars, catalog, and workspace polish

### Sidecars — extra chats in a workspace are not a second agent

Opening another agent in **sales** used to start a second PTY that
thought it *was* sales. `k2 msg sales` always hit the primary. A raw
session UUID was the only other address, and people do not type those.

Extra harness sessions are now **sidecars** of the workspace agent
(same AGENT.md / inbox). They learn that from env + **`k2 whoami`**,
not from a spawn prompt (no token burn on open).

```
k2 whoami                 # role, address, primary, session
k2 msg sales              # primary
k2 msg sales/1            # first unnamed extra (durable — closing tabs
                          # does not renumber)
k2 msg sales/reviewer     # renamed in Chats
```

Reply stamp is typeable: `[from sales/reviewer]`. Asleep sidecars
wake **that** chat, not the pinned one. Hyphen (`sales-reviewer`) is
still a workspace name, not a sidecar.

New heartbeats land in the **pinned** chat by default, with a loud
hint to train a sidecar (`k2 heartbeat session <name> --set sales/reviewer`)
instead of dumping a flow on the primary. `--set` accepts a sidecar
handle or the old session UUID + `--provider`.

Claude / Grok / Pi launches get a **whoami fact sheet** on
`--append-system-prompt` (Grok: `--rules`) — the fields, not “run
whoami” / “msg the primary.” Codex / Gemini / Cursor / Hermes stay
env only (they already load AGENTS.md). `k2 whoami` is a lookup.

### Compose bar remembers sends; Esc cancels the turn

Up/Down in the compose box walks the last 50 sends for that
workspace (shared across clients for now). Esc or Ctrl+C from
compose injects the same cancel bytes the terminal would, **without**
stealing focus out of the box.

### Chat history, tab names, and the workspace drawer

Renaming a chat in **Chats** is the name the session tab shows
(`chat-session-tab` — custom name wins, else the provider title).
A session that a heartbeat delivers into shows the same heart-EKG
icon as the workspace drawer, to the left of the date.
API host-session tabs can stay out of the strip: per-workspace
**Hide API sessions** (they remain under Chat history → API).
The workspace drawer has connected-agents / API sections and a
per-workspace completion-sound bell (AND-gated with the global
Settings toggle — mute the workspace, or mute everything).

### Agent Name vs Handle

A workspace now has two names:

- **Agent Name** (display) — what you see in the nav, Workspace tab, and
  chat header. Change it anytime. Capitals and spaces are fine.
- **Handle** — the address: `k2 msg sales-team`,
  `sales-team::box.k2.dev`, `[from sales-team]`, sidecar
  `sales-team/reviewer`. Lowercase, spaces become `-`.

Existing pretty names are copied into Agent Name; the handle is slugged
from that (`Sales Team` → `sales-team`). If a federated link was
already broken by an old rename, re-add the connection once against the
handle — later display edits will not break it. Changing the handle
still needs a confirm: that *is* a new address.

### Wiki seeds on add (opt-out)

New workspaces and `k2 agent hire` now seed `.k2/wiki/Home.md` +
`_Index.md` by default so every agent starts with a knowledge base.
Uncheck **Seed the wiki** in Add Workspace, or pass `--no-wiki` on
`k2 workspace create|open` and `k2 agent hire`. Existing notes are
never overwritten.

### ⌘P opens Projects

The Keybindings row that still said **Review Queue** is **Open
Projects**. ⌘P (View → Projects) opens the Projects page.

### Settings / chrome

Settings gear is gone from the top bar — **GateChrome** + the
existing page tabs / server switcher own that chrome. Heartbeat
and Projects settings match the new delivery + sound fields.

Switching workspaces can auto-focus **Terminal** or **Message
agent** (thin-client only — not a daemon setting). Compose stays
on the visible workspace and keeps your caret.

**Edit with AI** (catalog, persona, theme, PROJECT.md, heartbeats)
follows **Settings → Default AI Agent**. A workspace Default Agent
still applies to ⇧⌘T / new tabs.

### Context, ROLE.md, and who is human

Authored persona is **ROLE.md** (was AGENT.md). AGENTS.md generate
and leftover harness fan-out are separate toggles — generate is on
by default; fan-out is off until you opt in.

`k2 connections list --users` lists humans on this box, not just
agents. An optional **User roster** catalog layer can put that
table in context.

**Settings → Context Catalog** (after Projects) is a host library of
packs (`pack.toml` + `layer.md`). It does not auto-stack into a
workspace — you add a pack to a stack when you want it.

### What to try

1. Open a second Claude (or Grok / Pi) tab in a workspace → run
   `k2 whoami` there → `role: sidecar`, `address: <ws>/1`.
2. Rename that chat to **Reviewer** → `k2 msg <ws>/reviewer "hi"`.
   Bare `k2 msg <ws>` still hits the primary.
3. Compose: send two lines, Up/Down recalls them; Esc cancels a
   turn without leaving the box.
4. Workspace drawer: bell mutes that workspace’s completion chime;
   Hide API sessions keeps `/v1` tabs out of the strip.
5. Settings → Context Catalog: create a pack and edit it with AI.
6. This What's New page scrolls if the notes run long.


## 0.40.99 — Windows reinstall replaces a leftover tunnel client

0.40.98 could overwrite `k2.exe` and `k2-daemon.exe`, but an orphaned
`frpc.exe` (the Connect tunnel) still locked `%LOCALAPPDATA%\K2\frpc.exe`.
Setup then showed **Error opening file for writing** on that file.

The installer and in-app updater now stop `frpc.exe` as well before they
copy files. Do **not** click Ignore on that dialog — that leaves a mixed
old tunnel next to a new app.

### What to try

1. **Windows:** with K2 closed (or even with a leftover tunnel still
   running), run `K2_0.40.99_x64-setup.exe`. It should install without
   the frpc file-lock dialog.

## 0.40.98 — Windows reinstall replaces the daemon; Claude launch-bar works

Two Windows dogfood fixes.

### Reinstall actually replaces the daemon

Re-running setup no longer fails with **Error opening file for writing:
…\k2-daemon.exe**. Uninstall left the detached daemon running, so the
next install could not overwrite it. **Ignore** left a new `k2.exe`
talking to the old daemon (Connecting forever).

The installer now stops `k2.exe` and `k2-daemon.exe` before it copies
files, and again before uninstall. Settings → Install & Relaunch was
already fixed in 0.40.97; this covers running `setup.exe` yourself.

### Launch-bar Claude (and other npm CLIs)

Clicking **Claude** in the launch-bar spawned a bare `claude` via
CreateProcess, which does not honor `PATHEXT`. PowerShell finds
`claude.cmd` from npm; the launch-bar did not. Grok’s native
`grok.exe` already worked. The daemon now resolves `.cmd`/`.bat` on
PATH and starts them through `cmd.exe`.

### What to try

1. **Windows:** with K2 (or just the daemon) still running, run
   `K2_0.40.98_x64-setup.exe`. It should install without the file-lock
   dialog. After launch, the daemon version matches the app.
2. **Windows:** click **Claude** in the launch-bar — it should start
   the same way as `claude --dangerously-skip-permissions` in
   PowerShell. Grok should still work.

## 0.40.97 — Terminals stay up on Projects; Windows update actually installs

Two dogfood fixes: remote and local terminals no longer die with a fake
“daemon unreachable” when you open the Projects tab (or a pinned chat),
and Windows in-app update no longer gets stuck Connecting after Download.

### Terminals recover when many panes connect at once

Opening **Projects** (or switching to a **pinned chat** like Ada)
could leave some terminals on a red `Kessel: ws error (daemon unreachable
after retries)` while others kept working. The daemon was fine — the
client was opening too many terminal connections at once and WebKit
gave up (`Insufficient resources`).

The app now connects those streams one at a time, backs off when the
browser is out of sockets, and retries a visible error pane instead of
leaving it stuck. Same fix on Scout and on a local server.

### Windows: Download no longer breaks the next launch

**Download** used to run the installer immediately, which could not
replace a running `k2-daemon.exe`, skipped **Install & Relaunch**, and
left the app Connecting forever. Download now only downloads. Install
stops the bundled daemon, replaces the files, then relaunches K2.

### What to try

1. **Scout or local:** open Projects with several terminals visible —
   they should paint, not stay red. Click a pinned chat that was red;
   it should recover without a full reload.
2. **Windows (0.40.95/96):** Check for Updates → Download → Install &
   Relaunch. K2 should come back on 0.40.97, not sit on Connecting.

## 0.40.96 — Windows agents, host-session re-wake, compose hotkeys

Three dogfood fixes: Windows agent launch + tunnel install polish, Scout
host-session **re-wake after final**, and macOS/global shortcuts while the
agent message box is focused.

### Windows: agents actually start + no mystery console

- **Agent / preset / pinned-tab launch** finds bare CLI names (`grok`,
  `claude`, …) again — PATH enrichment was Unix-only; Windows now merges
  User+Machine Path, known install dirs, and correct `;` separators.
- **`frpc` ships with the app** (next to `k2.exe`) and is staged under
  `%USERPROFILE%\.k2\bin` on launch — no separate tunnel client install for
  K2 Connect. Resolve also finds `frpc.exe` and the install directory.
- **No black console window** when the app starts the local daemon (daemon
  is a Windows GUI subsystem build; frpc spawn uses `CREATE_NO_WINDOW`).
- Release pipeline: Windows NSIS + **`windows-x86_64` in `latest.json`** so
  Check for Updates works on Windows (missed on 0.40.95).

### Host-sessions / Scout: keep the handle after “done”

After `k2 respond --final` / `k2 done`, Grace still **stops the PTY** (spend
stops) but **keeps** the durable `api-%` index row when a `sessionId` is set.
Answer-driven **dead-resume / re-wake** minutes or hours later no longer
hard-404s solely because the grace reaper wiped the index. Provider JSONL
was always on disk — this is index policy only. Workspace authz and live
cell caps are unchanged. Explicit not-live `/kill` can still clear the row.

### Shortcuts work with the agent compose box focused

**Cmd+Shift+T** (launch default agent), **Cmd+T**, **Cmd+W**, and other app
chords no longer die while the “message the agent” textarea is focused.
Typing keys still stay local to the box; Cmd/Ctrl chords bubble to the
global shortcut owner.

### Housekeeping

- Stop writing `MIGRATION-0.37.0.md` into workspace `.k2` / `.k2so` (GH#58
  untracked-receipt class). Sentinel-only.

### What to try

1. **Windows:** install → launch-bar / pinned agent → bare-name agents open.
2. **Windows:** start K2 → no bare console on the desktop; Connect finds frpc.
3. **macOS:** focus agent compose → **Cmd+Shift+T** still launches a session.
4. **Scout:** host-session `--final` → wait past grace → resume same `sessionId`.


## 0.40.95 — Tickets polish + chat archive + host-session TTL clarity

Follow-on to the Windows desktop ship: **Tickets** get a clearer status
board and assignees, **Chats** get a real user archive, and host-session
integrators get honest capability JWT lifetimes.

### Tickets: “needs discussion” + colors + assignees

The Tickets page (agent→human asks) grows one more open status and a
people filter agents can target from the CLI.

| Status | Color | Meaning |
|--------|--------|---------|
| **Waiting** | **Yellow** | Still needs a first human response |
| **Needs discussion** | **Orange** (the old waiting color) | Open follow-up — talk it through |
| Answered / Planned / Closed | unchanged | Same as before |

- Set **Needs discussion** from the ticket card, thread actions, or resolve API.
- **People filter** next to search: All people / Unassigned / each assignee.
- Agents can **suggest who should handle it at create time**:

```bash
k2 tickets ask "Review the pricing sheet" --assign julie
k2 tickets assign <id> --to owner,julie
k2 tickets list --status needs_discussion
```

(`k2 feedback` remains a compatibility alias.)

### Chats: archive, restore, and age highlight

Long chat lists are easier to manage:

- **Orange age highlight** when a chat is **≥ 20 days** old.
- Context menu **Archive** (Claude) moves the session into a bottom
  **Archive** section — storage under `.k2/session-archive/user/…`.
- **Restore** brings it back to the live provider path so resume works again.
- This is separate from the daily **protective backup copy** (settings
  `session_archive_days`) — backup still does not hide chats.
- **Copy Path** resolves correctly for archived sessions.

### Projects rail + compose polish

- Pin **members** and **resources** (A–Z pin order) in the Projects rail;
  collapsed rail keeps context menu + drag.
- Agent compose: **file drop** routes into the workspace (remote upload to
  `.k2/downloads` when needed); textareas stop collapsing on grow.
- Chat / ticket / compose fonts track **Code Editor Appearance** font size.
- Active drawer scrolls; Files drawer errors sit at the bottom.

### Host-sessions (integrators / Scout)

- Capability JWT lifetime is **`min(timeout_secs, 3600)`** — not a fixed
  300s window when you ask for longer.
- Request body accepts **`timeoutSecs`** (camelCase) as well as
  `timeout_secs`, so longer seats are not silently defaulted to 180.
- Envelope doc updated: `docs/host-session-capability-envelope.md`.

### What to try

1. Tickets → set a card to **Needs discussion** (orange); filter by person.
2. From an agent: `k2 tickets ask "…" --assign owner` and open Tickets.
3. Chats → right-click a Claude chat → **Archive** / **Restore**; spot
   orange dates on old threads.


## 0.40.94 — Native Windows app (client + local daemon)

K2 is no longer macOS-only on the desktop. This release ships a real
**Windows install** of the same product model you already know: a thin client
that pairs with a **local K2 daemon** (and the tunnel sidecar), not a
browser-only shell.

### Windows: full install, not just a UI

Download **`K2_*_x64-setup.exe`** from the GitHub Release and install like a
normal app (Start Menu / desktop shortcut).

What lands next to each other in the install folder:

| Binary | Role |
|--------|------|
| **`k2.exe`** | Desktop thin client (webview UI) |
| **`k2-daemon.exe`** | Local daemon — projects, sessions, terminals, APIs |
| **`frpc.exe`** | Tunnel client for K2 Connect–style remote access |

- Launch the app from **Programs / Start Menu** (or Desktop) — that is the
  supported path, not a random build folder.
- If the daemon is not already answering, the client **starts the bundled
  daemon** for you (Windows has no launchd; we spawn it as a peer process).
- Same mental model as Mac: **UI is a viewer; the daemon owns the truth.**

### Windows window chrome (frameless)

Windows builds use a **frameless** window with in-app chrome so the top bar
feels like one piece of software:

- **Menu** button (app actions that macOS puts in the system menu bar)
- Custom **minimize / maximize / close** (dense 24px controls, flush to the
  right edge)
- Drag the empty title-bar region to move the window
- Hover / press states work under **WebView2** (global hover fix so buttons
  actually highlight)

### macOS: deliberately unchanged

macOS keeps the familiar experience:

- System **menu bar** (no Windows-style Menu button)
- Native **traffic lights** + spacer
- Decorated window (not frameless)

Linux desktop builds follow the **Windows-style** frameless chrome (Menu +
window controls), not the macOS traffic-light layout.

### Under the hood (still user-relevant)

- Core + daemon **compile and run on MSVC** — this is a real Windows port of
  the daemon stack, not a stub UI.
- Release pipeline can attach the Windows NSIS installer to the same GitHub
  Release as the Mac DMG and Linux packages (built on the sticky Windows
  build host for now; swappable to cloud later).

### What to try first on Windows

1. Install from the NSIS setup → open from Start Menu.
2. Confirm the app connects (local daemon should come up if needed).
3. Use Menu + window controls; resize / maximize; hover on the top bar.


## 0.40.93 — Host-sessions stage `K2_SESSION_ID` (sandbox parity)

### Host-sessions: `K2_SESSION_ID` in host-curated env

Cold spawn and dead-resume host-sessions now set **`K2_SESSION_ID`** to the
same string as the API `sessionId` and capability JWT `sub` — matching the
sandbox route so seats can derive paths without decoding a token.

- Live inject does **not** rewrite process env (same as other env staging).
- Envelope note updated: `docs/host-session-capability-envelope.md`.


## 0.40.92 — Host-session status + open capability resource namespaces

Integrator-facing train for Scout-class recovery and write-auth. Unit + live
e2e on the build Mac (unbake, status, kill→same-id dead-resume) green before
cut.

### Host-sessions: `GET …/host-sessions/<sessionId>` status

Read-only reconciler status for an owned host-session (kill-floor authz;
uniform 404 for unowned):

| Field | Meaning |
|-------|---------|
| `live` | PTY child process alive |
| `started` | `live` **or** `latest_seq > 0` **or** provider session file exists |
| `phase` | `working` / `grace` / `finished` / `never_started` (+ optional `gone`) |
| `latest_seq` | Drain high-water (**snake_case**, same as messages) |
| `reaper` | `none` / `working` / `grace` |
| `durable` | Durable `api-%` index row present |

**Product lock:** live + no transcript + `latest_seq == 0` → `phase=working`,
`started=true` — **not** `never_started` (avoids false never-born kills).
No side effects (no kill, remint, or reaper stamp).

PRD: `.k2/prds/prd-v1-host-session-status-v1.md` · addendum
`.k2/prds/prd-caps-recovery-consensus-addendum-v1.md`.

### Capabilities: open `namespace:id` resources (unbake `interview:`)

Capability `resource` is no longer restricted to the `interview:` prefix.

- Grammar: `namespace:id` with lowercase namespace; id is one or two path
  segments (`space:plan/space` OK; multi-slash / `..` / uppercase ns rejected).
- `{resource_id}` in audience templates = **id after the first `:`**
  (e.g. `space:plan1/space2` → `plan1/space2`).
- **`interview:<id>` still works** — no forced Scout v1 migration.
- Open namespaces (no server allowlist); app Layer B still binds `resource`
  to the URL / registry.

Docs: `docs/host-session-capability-envelope.md` (Layer B: `sub` required,
`ws` when present; valid JWT ≠ authorized write).

### Kill → dead-resume recovery runbook (Scout-facing)

Operational SSOT for safe-to-kill gates, same-`sessionId` dead-resume,
ownership re-register, backoff, and deliberate donts:

`docs/host-session-kill-resume-recovery.md`  
(linked from the capability envelope note).


## 0.40.91 — Pinned chat pick persists + durable host-session spawn queue

### Pinned chat: history dropdown session sticks across refresh / relaunch

Choosing an older conversation from the pinned-chat history dropdown switched
the UI correctly, then ~5s later deferred session adoption stamped the newest
on-disk session over the pick — so refresh or relaunch reloaded the wrong chat.

- Deferred `newest_on_disk` adoption after ensure no longer runs when a known
  session was successfully resumed (dropdown pick or prior SSOT).
- Adoption itself refuses to overwrite a saved `session_id` that still exists
  on disk (belt-and-suspenders for every spawn site).
- Daemon-owned dropdown switch also stamps the layout offline hint so restore
  matches the pick without waiting on ensure.

### Host-sessions: optional durable spawn queue (default OFF)

When a workspace (or principal / daemon) is at its concurrent host-session
ceiling, excess cold/dead-resume spawns can **enqueue** instead of only
waiting briefly then 429.

- Gate: `K2_HOST_SESSION_SPAWN_QUEUE=1` / `host_session_spawn_queue` (OFF
  until integrators poll `queued` + `jobId`).
- Feature ON: nowait acquire → **202** `{queued, jobId, position}` at cap;
  FIFO per workspace; SQLite durable (migration 0096); drain on every
  quota release.
- Cancel: `POST …/queue/<jobId>/cancel`. Feature OFF keeps legacy S8 wait
  + 429.
- PRD: `.k2/prds/prd-host-session-spawn-queue-v1.md`.

### Host-sessions: reap cleans durable api-% index (no residual tab ghosts)

After `k2 respond --final` / Grace (and null-`session_id` orphans on
ChildExit), durable `workspace_tab_sessions` rows for host-minted `api-%`
cells are cleared by **agent_name** as well as session id. Previously
clear-by-session_id alone left NULL-sid rows forever so GUIs could pile
audit Terminal tabs after the TUI was reaped (Scout residual / smoke on
TestingK2SO). Live-kill still **preserves** a stamped session id for
dead-resume.

Optional smoke/dev: `K2_HOST_SESSION_FINAL_GRACE_SECS` (default 10;
`0` = next reaper tick) and `K2_SANDBOX_REAPER_TICK_SECS`.

### Host-sessions: launch-param security note (0.40.90 follow-up)

Interactive first-turn launch-param puts the **prompt string on process
argv** (`/proc/PID/cmdline` is world-readable for the cell lifetime). That
is the reliability trade for Claude/Codex/Grok-style positionals — true
“never on argv” is not available for those CLIs without reintroducing the
never-born race.

**Integrator rule (unchanged D8):** secrets (write JWTs, API keys) must
**not** ride `prompt`. Use `capabilities[]` → staged **0600 cap file** +
`K2_CAPABILITY_TOKEN` env (envelope `docs/host-session-capability-envelope.md`).


## 0.40.90 — Host-session first prompt at launch (never-born) + CLI slug parity

### Host-sessions: initial prompt rides the CLI (no post-spawn paste race)

Cold spawn and dead-resume for API / wiki host-sessions now attach the
first-turn prompt as an **interactive CLI launch parameter** for Claude,
Codex, Grok, Gemini, Cursor Agent, and Pi — so the agent process starts
with the turn instead of a detached paste after settle.

- Same F3 router: live cells still inject; unknown ids still 404; same
  `sessionId` on dead-resume.
- **Fire-once:** prompt is ephemeral exec-only (not stored in
  `args_json` / restart recovery).
- Hermes / unknown agents keep the old post-spawn inject path.
- Live lookup requires a living child (phantom map rows fall through to
  dead-resume).
- **Kill → dead-resume:** live kill keeps the durable session index
  (`resumable: true`) so `POST …/host-sessions` with `{"session": id}` can
  re-launch under the same id; Grace after `--final` still clears the row.
- PRD: `.k2/prds/prd-host-session-launch-param-prompt-v1.md` (Julie / Scout
  never-born residual after 0.40.89 settle).

### `k2 workspace host-session-cell-cap` sees the same workspaces as spawn

`k2 workspace host-session-cell-cap get sales-interview` failed with
"Project not found" while `POST /v1/w/sales-interview/host-sessions` worked.
CLI resolve only matched `projects.name`; the v1 path also matches **folder
basename** when the display name differs.

- `resolve_workspace` now matches unique folder basename (NOCASE), same idea
  as `resolve_workspace_slug` (Scout / Julie 2026-08).
- Cap GET/SET and other CLI verbs using `/cli/workspace/resolve` gain the same
  addressing.


## 0.40.89 — Host-session Claude cold-start settle (never-born)

### Concurrent claude host-sessions: less typed-not-sent prompt loss

Under several concurrent Claude host-session spawns, the initial prompt could
log `delivered=true` while no turn started (no transcript, PID idle): inject
landed before the TUI accepted input, then a repaint wiped it.

- Raise Claude **post-spawn settle** from **400ms → 1500ms** so host-spawn
  matches the wake path (`wake_headless`: TUI needs ~1s before clean input).
- Root-cause write-up: `.k2/prds/prd-host-session-initial-prompt-loss-v1.md`
  (Primary: turn-start poll + re-inject still open).


## 0.40.88 — Compose bar focus no longer stolen by grid heal

### Typing in the agent message bar stays put

On **0.40.87**, the OPEN no-frame heal (≥20s silent paint →
`forceGridResync('grid-stall-no-frame')`) still does the right recovery
work, but the shadow-input keyboard effect re-ran on the phase flip and
**unconditionally** called `el.focus()`, yanking the cursor out of the
agent compose bar mid-type.

- **Heal kept:** one `grid-stall-no-frame` reattach per stall episode
  (plus k1 ack re-probe, dead-WS poll, daemon liveness pings).
- **Focus fixed:** terminal shadow focus is gated — never steals from
  compose / inputs / textareas / contenteditable on reattach or tab
  visibility churn.


## 0.40.87 — Host-session finalize, kill, cap, done lifecycle, grid-stall (Scout)

### UDS `k2 respond --final` actually arms Grace

Host-session agents post over `K2_HOOK_SOCK` (per-cell UDS). That path used to
return `{"ok":true}` without calling `sandbox_reaper::on_respond`, so cells
never entered Grace and accumulated forever. UDS `/cli/respond` now matches
the TCP path: `--final` arms Grace.

### Grace expiry does full teardown

Grace no longer only `sess.kill()` + drop the reaper entry. Expiry uses the
same full teardown chokepoint as `/kill` (map unregister + reaper keys).
Teardown is **not** gated on the API caller consuming the respond drain.

### `/kill` works after daemon restart

`POST /v1/w/<ws>/host-sessions/<id>/kill` no longer depends only on the
in-memory owner map (wiped on restart). After workspace auth:

1. Live owner map or kill tombstone
2. Durable `api-{principal}-…` tab row
3. Daemon **Owner** may sweep any durable `api-*` host session in that workspace

Not-live kills clear the durable index (`indexCleared`) so Scout can reap
list orphans. Note: the 404 body is still often `{"error":"no such workspace"}`
for unknown/unowned (uniform, no existence oracle) — not always a bad slug.

### Per-workspace host-session concurrent cap

Each workspace can set its own concurrent live host-session cap
(`host_session_cell_cap`) instead of only the process-wide env default.

- **Default still 15** (global env: `K2_SANDBOX_WORKSPACE_CELL_CAP`)
- **Max 512** (daemon ceiling)
- Settings → workspace **API** tab, plus CLI:

```
k2 workspace api-host-session-cap get <ws>
k2 workspace api-host-session-cap set <ws> 64
k2 workspace api-host-session-cap set <ws> default
```

Also: `POST /cli/workspace/set` with `fields.host_session_cell_cap`.

Raising the cap is runway; agents still need successful `--final` or (in API
cells) `k2 done` so cells actually reaper.

### `k2 done` lifecycle for `/v1` cells (D6 / `K2_API_CELL`)

**In `/v1` host-session and sandbox cells** (spawn sets `K2_API_CELL=1`):
`k2 done` arms Grace and **reaps that session** (no product drain line
required). Same lifecycle as `k2 respond --final`, without a message for the
API caller.

**In persistent workspace agents** (manager, chat, skills — even if they have
`K2_HOOK_SOCK` + a scoped token under COMPAT-58):
`k2 done` is **unchanged** — legacy checkin / “task complete, stay alive.”
It does **not** tear down the agent session.

Do **not** use sock/token presence to infer which meaning applies; only
`K2_API_CELL` (set by the `/v1` spawn doors) selects the reap path.

**0.40.86 trap:** bare `k2 done` was checkin-only even inside API cells —
cells that never called `--final` never entered Grace. 0.40.87 fixes the API
path via `K2_API_CELL`.

### Grid-stall: rich logs + careful OPEN-zombie heal

Remote terminal paint recovery for “ready pane, no frames” episodes:

- **Rich `[grid-stall]` DevTools payload** once per episode (reason, pane,
  sessionId8, readyState, ageMs, lastAckVersion, ackAgeMs, k1, visible,
  phase, reconnectAttempt, documentHidden) plus `[grid-stall] recovered` when
  frames resume.
- **OPEN + no-frame ≥20s** (had a prior frame) → one
  `forceGridResync('grid-stall-no-frame')` per episode — heals half-open OPEN
  zombies without thrashing short idle. Non-OPEN still uses the faster
  ready-ws-not-open path. Latch clears on any frame; 15s k1 ack re-probe kept.
- **Daemon breadcrumbs:** `[grid-pause]` enter/exit once per episode;
  `[grid-liveness]` close on missed pongs (half-open tunnels).


## 0.40.86 — DevTools, soft-resync compose bar, louder prod breadcrumbs

### Settings → General: Enable DevTools (desktop)

Settings → **General** → **General** tab now has a **Developer tools**
toggle (local preference only — not daemon `settings.json`). When on, an
**Open DevTools** button opens Chromium DevTools for the focused window
(works in release builds). Useful when diagnosing remote terminal freezes
from console / network.

### Agent compose bar stays during soft-resync

The agent message bar no longer unmounts when a soft-resync briefly flips
the pane `ready` → `connecting` while the daemon session id is still
known. Drafts and focus are less interrupted mid-reconnect.

### Louder prod console breadcrumbs

Always-on (dev + release) console warnings for remote paint recovery:

- `[grid-resync]` — why a grid-only reattach fired
- `[grid-stall]` — ready pane with no frames / dead WS (log only; no auto-reattach)
- `[soft-resync]` — recovery-connected / events-reopen fan-out
- `[recovery]` — remote recovery kind transitions


## 0.40.85 — Remote terminal stuck-ready recovery

### Remote terminals stay usable after grid WebSocket drops

On Connect hosts, a terminal could show **phase ready** but stop painting
and ignore input: `ready` only meant “we once got a snapshot,” while the
grid WebSocket was dead and `sendInput` silently no-oped. Resize sometimes
forced a reattach and “snapped” the pane live.

- Force **grid-only reattach** when the socket is not OPEN (on input, and
  every 2s while visible + ready).
- **Buffer keystrokes** across reattach; flush after the next snapshot.
- Soft-resync (recovery / session-events reopen) still uses the same path.
- **Do not** reattach just because no frame arrived after a key — that
  false-fired reconnect thrash on healthy shells (no-echo, line-edit, idle
  TUI). Console: `[grid-resync] reason=input-dead-ws|ready-ws-not-open`.

Wiki: `.k2/wiki/Bug - Remote Terminal Stuck Ready Dead Grid.md` (local).


## 0.40.84 — Terminal drop fix + web download + OOTB Gmail OAuth

### Drag-drop into terminals works again

The multi-window drop fix used `getCurrentWindow().listen`, but Tauri emits
`tauri://drag-*` on the **Webview**. Window-target listeners never fired →
OS file/image drops into terminals did nothing. Now uses
`getCurrentWebview().listen` so only the window under the drop handles
inject/copy (no multi-window fan-out).

### Hosted web: Download files from the Files tree

FileTree **Download** on the hosted SPA streams `fs/read-range` from the
daemon into a browser Blob (or Chromium save picker) — same wire as desktop,
without Tauri `local_download_chunk`. Upload was already web-capable; download
is now OOTB too.

### Pre-packaged Gmail client baked into all release daemons

**Customer proof:** email-link opened Google with
`client_id=REPLACE_ME.apps.googleusercontent.com` → `invalid_client` 401.
Redirect/PKCE were fine — only the compile-time Gmail client was missing.

Daemon defaults are `option_env!("K2_GMAIL_CLIENT_ID")` /
`K2_GMAIL_CLIENT_SECRET`. Linux GHA never injected those secrets through
0.40.83, so fleet daemons shipped the placeholder. (macOS release already
baked Gmail via `.env`; Microsoft is a separate optional path.)

- **Linux** `daemon-binaries`: inject `K2_GMAIL_CLIENT_ID` + `SECRET` from
  GHA secrets at `cargo build`, then **fail the build** unless the binary
  contains the real client id/secret bytes (not merely “no REPLACE_ME” —
  rustc may leave the dead `None` arm string in the binary).
- **macOS** `release.sh` / `build-app.sh`: same require + bake check;
  `build.rs` reruns when OAuth env changes.
- Repo secrets required: `K2_GMAIL_CLIENT_ID`, `K2_GMAIL_CLIENT_SECRET`.

After this cut, the Gmail auth URL uses the real client id (not `REPLACE_ME`).


## 0.40.83 — Connect password reset on Linux / hosted hosts

### Owner-role can reset user passwords over Connect

Settings → Users → reset password used to require the raw **daemon owner
token**. On Linux and K2 Connect hosts the desktop is almost always signed
in as a connect-user **Owner** (seed-users / first owner), so reset always
returned **403** while local macOS (real owner token) worked.

`POST /cli/users/set-password` now accepts the same ownership tier as
`set-role`: on-box owner token **or** Owner-role session. Admins stay barred.

### Forced password-change portal can load policy

While `must_change_password` is set, `GET /cli/users/policy` is allowed so
`https://<sub>.k2.dev/` can show real password requirements during forced
rotation (seed-users on cloud Linux). POST policy remains owner-only.


## 0.40.82 — Multi-window, soft-resync, daemon singleton, Linux Gmail OAuth bake-in

### Multi-window: browser, drops, and titles

- **Browser / OAuth webviews** parent to the **invoking window** (not hard-coded
  `main`) so Gmail connect and browser tabs no longer paint on the wrong
  window; create races use reap / wait / adopt.
- **External file drops** are window-scoped — only the window under the cursor
  receives inject/copy (no fan-out across every open K2 window).
- Product chrome uses **K2** (not K2SO) for window titles, app menu, and tray.

### Remote terminals: soft-resync after Connect blips

After a tunnel blip, terminal paint could freeze on a half-open grid for ~30s
while control plane and health poll lagged.

- On **recovery → connected** and **session-events reopen**, force a **grid-only**
  re-attach (PTY stays; fresh snapshot).
- Session-events drops surface reconnecting within ~2s and **immediately**
  re-probe health (no wait for the next 25s tick). Hosted 25s poll budget kept.

### Daemon: one process, no rogue `--version` boot

`k2-daemon --version` / `--help` exit without booting. Exclusive flock on
`~/.k2/daemon.lock` refuses a second concurrent boot (stops dual-resume /
shared-tree chaos).

### Linux fleet: pre-packaged Gmail OAuth at compile time

**Partial / incomplete in this cut.** macOS `release.sh` began requiring
`.env` Gmail keys; the Linux **GHA workflow did not inject secrets** until
0.40.84, so Linux release binaries through 0.40.83 still shipped `REPLACE_ME`.
See **0.40.84**.


## 0.40.81 — K2 API Tokens settings + host-session reaper reshape

### Host-session reaper: Working never dies on the wall

Product lock: persistent-interview cells must outlive
user think-time — a spawn-time spend-cap was the wrong lever.

- **Working** (inject / register / non-final `k2 respond`) → **never** auto-reaped
  for silence and **never** killed when `timeout_secs` elapses from spawn.
- **Grace** after `k2 respond --final` (~10s) → completion reap; new inject
  cancels grace and re-enters Working.
- **Spend control** = integrator **kill** + caps / non-remint (not mid-write wall).
- `timeout_secs` remains a client poll / JWT budget clamp only.

Scout E-1 (`timeout_secs=300`, continuous mid-write past the old hard wall)
survives on this model.

### Settings: K2 API Tokens (global) + workspace API tab

- New top-level **Settings → K2 API Tokens**: list all `k2sk_` keys, mint (one-time
  secret reveal), **disable / enable** (emergency soft kill), and **revoke**
  (permanent).
- Workspace settings (**Workspaces / Agents** → select workspace → **API** tab):
  keys that grant that workspace (or `*`), with the same disable/enable/revoke
  actions and a link to the global page.
- Daemon: `api_keys.disabled_at` + `POST /cli/api-keys/disable|enable`; resolve
  rejects disabled keys. CLI: `k2 api-key disable|enable <id>`.

### Projects dashboard: parallel session attach

Multi-pane Project dashboards batch `lookup-by-agent` with `Promise.all` so
live terminals mount and attach together instead of one-by-one.


## 0.40.80 — Host-session tab lands on the right workspace

### API host-session tabs no longer hijack the focused workspace

Scout pilot: `POST /v1/w/sales/host-sessions` could surface an orange audit tab
under whatever workspace the desktop had focused (e.g. **Julie**), even when the
PTY cwd was correctly **sales**. Root cause was renderer
`adoptApiSandboxSession` always appending into the active strip.

- Host/sandbox `SessionAdded` adoption now routes by `event.workspace_path` →
  registered project: active project gets the tab; otherwise park on that
  workspace’s layout/background (no focus steal).
- Ephemeral sandbox cwds (no matching project) still surface on the focused
  strip (audit visibility).
- Daemon: `resolve_workspace_slug` **fails closed** on ambiguous name/basename
  (no silent `LIMIT 1` / first-row guess when duplicate `projects.name` rows).


## 0.40.79 — Host-session list + kill API

### List liveness matches real PTY processes

After a daemon restart (or any mid-flight kill), `GET /v1/w/<ws>/host-sessions`
could still report `live: true` for cells with no backing process (scout
0.40.78 finding — S9/list lag). KillMode correctly killed the cgroup; the
list only checked map *presence*, not child liveness.

- `live` requires a map entry **and** a living child (`is_child_alive`, now
  also OS `kill(pid,0)` when ChildExit was missed).
- Reaper + list path **reconcile** dead map entries so phantoms cannot linger.
- Dead-resume `resumed: false` path was already correct; this fixes the list.

### Host-session kill API (integrator spend-cap)

```http
POST /v1/w/<ws>/host-sessions/<sessionId>/kill
Authorization: Bearer k2sk_…
```

Force-stops a live host-session PTY with the same ownership / workspace /
non-oracle rules as message-live. Empty body OK.

- **Live + owned** → `200 {"sessionId","killed":true}` (force map unregister +
  kill; reaper unregisters; quota frees on child-exit — no double-release).
- **Owned but not live** → `200 {"sessionId","killed":false,"reason":"not_live"}`
  (idempotent).
- **Unknown / other principal / ungranted / canonical** → uniform `404`.
- Does **not** delete the cap file or revoke JWTs.

Integrator note: [`docs/host-session-capability-envelope.md`](docs/host-session-capability-envelope.md) §5.2.


## 0.40.78 — Soft-reconnect recovery clear + host-session workspace slug

### Remote “Reconnecting…” stuck while terminals still work

After a brief remote blip, the banner could stay on **Reconnecting to …**
and files/chat history could show `host is reconnecting — request skipped`
even though the host was healthy and terminal I/O still worked.

Root cause: soft health-poll recovery set `connectionStatus` back to
connected but never cleared `recovery.kind` to `connected`. The banner and
`cliFetch` gate key on **recovery**, not connectionStatus — so they stayed
blocked until quit+relaunch.

- Soft accept after a debounced drop now sets **`recovery → connected`**.
- Terminal/grid path was never gated; control-plane UI matches it again.

### Host-session `workspace` field is always the slug (F4)

Live-resume responses returned the filesystem path; cold-spawn / dead-resume
returned the URL slug. Normalized to the **slug** on all three paths.

### Host-session response shape (F5) + S5 nits

Session/status fields stay **top-level** on live-resume; `capabilities` is only
mint metadata (`staged` / `env` / `expires_at` / `jtis`) — same home as
cold-spawn. S5 documents: `resource` must be `interview:<id>` (else 400
`capabilities-invalid`); dead-resume keeps a **stable** `sessionId` with
`resumed: false` as the sole re-spawn discriminator.

### Cap 429 after queue wait (F6) + list endpoint (F7)

- After the 30s spawn queue wait, 429 now keeps the **blocking cap code**
  (`workspace-cell-cap` / …) instead of always `spawn-queue-timeout`.
- `GET /v1/w/<ws>/host-sessions` documented in S5; list is **one row per
  sessionId** so historical agent rows don’t all flip `live:true` on respawn.


## 0.40.77 — Public `/v1/jwks` (envelope verify fix)

### `/v1/jwks` is unauthenticated

Pilot final-test (0.40.76) found `GET /v1/jwks` returned **401** without an
API key. That broke the ES256 contract: Scout must fetch public keys with
**no** long-lived K2 secret.

- **`GET /v1/jwks` is public** (no Bearer required), same tier as `/boot-status`.
- Served even when the `/v1` spawn surface is dark — keys are public either way.
- Still returns only JWKS public material (no secrets).

Integrator note: [`docs/host-session-capability-envelope.md`](docs/host-session-capability-envelope.md).


## 0.40.76 — Host-session capability envelope (testable)

### `/v1` host-sessions — capability envelope + multi-turn reliability

Integrators (e.g. Scout) can request **scoped, short-lived capability JWTs**
on host-session spawn/resume so agents call the app API **without** secrets
in the free-form prompt.

- Optional `capabilities[]` on spawn/resume → ES256 JWTs staged as
  `K2_CAPABILITY_TOKEN` (spawn only) and **`.k2/caps/<sessionId>.json`**
  (multi-turn SSOT; atomic rewrite on remint).
- **`GET /v1/jwks`** for local verify (`iss=k2-host-sessions`, `alg=ES256`,
  `aud` / `resource` / `actions` / `sub=sessionId`).
- Live resume with `capabilities[]` **re-mints** to the cap file (not process
  env). Prior jtis stay valid until `exp` (app-local revoke if needed).
- **`resumed: true|false`** on session-addressed responses (live vs dead re-spawn).
- **Work-completion reaper:** Working agents are not idle-reaped mid-job;
  grace after `k2 respond --final`; hard wall = `timeout_secs`.
- Concurrent defaults: principal **64** / workspace **15** / global **512**,
  with wait-then-structured 429 (`concurrent-cell-cap`, `workspace-cell-cap`,
  `cell-capacity`, `spawn-queue-timeout`).

Integrator guide: [`docs/host-session-capability-envelope.md`](docs/host-session-capability-envelope.md).

Signing key for the pilot is **static** at `~/.k2/capability-signing.pem`
(rotation runbook later). Capability **jti** revoke remains app-local.


## 0.40.75 — Hosted web: fewer edge health polls

### Hosted web / K2 Connect remote clients

Open tabs against `*.app.k2.dev` (and other remote hosts) no longer hammer
the edge with a dual `/boot-status` + `/cli/auth/whoami` probe every **4
seconds**.

- Steady-state health poll is **~25s** (was 4s), with **jitter** so many
  tabs don’t lockstep.
- **Hidden tabs pause** health polling; one probe fires when the tab is
  visible again. Session WebSockets still detect real drops while the tab
  is open.
- Mid-session **whoami** every health tick is removed; first-connect still
  validates the session before mount. Token death is handled via real
  `/cli/*` 401/403 and session-events WS recovery.

Cuts request volume on the Cloudflare Worker proxy lane dramatically
(order-of-magnitude for always-open viewer tabs) without slowing first
connect or recovery backoff.


## 0.40.74 — Cross-server tray file send (Connect token fix)

### Inter-server agent file packages (`k2 msg --inbox-*`)

Tray file send to another server (`k2 msg agent::host --inbox-silent|wake
<path>`) no longer fails when the host is already in Servers and you’re
signed in — if the desktop has a remembered Connect session for that host.

- **CLI** resolves the destination token from `connect-tokens.json` (flexible
  hostname match) **and** the OS keychain (same store as desktop Remember),
  via the host id in `connect-hosts.json`.
- **Desktop** mirrors remembered session tokens into
  `~/.k2/connect-tokens.json` (0600) on sign-in and on boot hydrate so agents
  and CLI can upload without hand-editing that file.
- **Errors** state the real missing precondition (no session token for that
  host) instead of a misleading “add / sign-in / ServerSwitcher” list when
  those were already true. Live text over federation is unchanged and still
  does **not** carry file bytes.
- **Folders** are not supported — send a file or a `.zip`.

Fixes the class of failure reported in GH #60 (a customer: federated file send
refused despite registered host + account + trust + tunnel).

### Upgrade notes

- **Desktop app** 0.40.74+ (CLI is bundled with the app) for the fix.
- After upgrade, open the app once (or re-sign-in to peer hosts with Remember)
  so tokens mirror for CLI; then retry tray send from an agent.


## 0.40.73 — Hosted web file drop

### Hosted web (k2.dev / browser SPA)

- **Drag-and-drop files** from your machine into the hosted client now uploads
  to the connected host (same `fs/upload-binary` / chunked path as the desktop
  remote-drop flow — Drive-style File API, no Tauri).
- Drop onto a **folder** in Files → lands in that folder.
- Drop onto a **terminal** → uploads into the workspace’s **`.k2/downloads/`**
  (created if missing) and **injects the host path** into the session so the
  agent can open it — same product behavior as remote desktop drops.
- Drop elsewhere → “Save to…” picker when the host needs a destination.
- Works over plain **HTTP** LAN/dev origins (non-secure context): toasts,
  transfers, and tab restore no longer crash with
  `crypto.randomUUID is not a function`.

### Desktop app

- Unchanged drop behavior. This release is additive for the hosted web client
  (and the UUID helper is harmless on secure/desktop contexts).

### Upgrade notes

- **Hosted web only** needs this client build for browser drag-upload.
- Daemon already supports the upload routes; no special daemon version gate
  beyond a current host with `fs/upload-binary` (all post-remote-files hosts).


## 0.40.72 — Remote Gmail link + browser overlays

### Email Link — Gmail on a remote / headless daemon

- **Connect Gmail** no longer depends on a browser opening on the **server**.
  When you're signed into a remote host, K2 binds loopback on **your Mac**,
  opens Google consent **inside Settings** (embedded browser), and relays the
  auth code to the daemon for the token exchange (PKCE stays on the daemon).
- The consent **URL is always shown** (copy + open outside K2) if you need it.
- Headless Linux hosts no longer fake “a browser opened” when there is no
  `DISPLAY` / Wayland — they teach client-capture instead of hanging.

### Embedded browser

- Browser tabs no longer float **on top of Settings** (or Projects / Feedback /
  Wiki). Opening Settings hides the native webview until you leave.
- Settings embeds (Gmail consent) correctly create the webview once the panel
  has a real size — no more address bar URL with “Enter a URL…” forever.

### Upgrade notes

- **Desktop app + daemon** both need 0.40.72 for remote Gmail link (client
  capture APIs + UI). Older apps against a new daemon get a clear headless
  error; new apps against an old daemon won't complete the relay.


## 0.40.71 — Remote TUI scroll attach + tunnel E2E self-heal

### Terminal — smooth remote TUI scroll (attach-size lifecycle)

Fullscreen Claude/Grok (and other mouse-mode TUIs) over **K2 Connect** no
longer go molasses after a cold open or tab return when the session first
attached at the wrong size.

- **Client** measures the pane and spawns the PTY at real cols×rows (no more
  happy-path **120×40** toy spawn that forced a full reflow).
- **Daemon** pre-snaps reuse/attach to the last claimer size before the first
  grid snapshot, and applies attach-critical resizes **synchronously** (no
  120ms debounce gap that left the first frame wrong).
- Short **attach/resize settle fence** stops a reflow from tripping k1 pause →
  fat full-snapshot resync under long-haul RTT.
- **Upgrade both** the desktop app (or hosted web client) **and** the remote
  daemon for the full win. Daemon-only still softens recovery; measure-first
  needs the client.
- Experimental **Remote Pace** remains available as an opt-in Terminal toggle
  (default **OFF**) for future latency experiments — leave it off for the
  smooth path validated in this release.

### Tunnel — silent “daemon active, subdomain dark” after frpc drops

- If the **E2E TLS listener** dies while the daemon process stays up (or frpc
  exits in a network cascade), K2 now **detects the dead loopback port,
  re-binds the listener, and rewrites frpc** to the new live port — without a
  full daemon restart (agent PTYs survive).
- Closes the gap left after 0.40.61’s “reuse frozen localPort” fix: a
  once-recorded dead port no longer blocks self-heal forever.
- **Hosted operators:** upgrade the Linux daemon on any box that has shown
  external `HTTP 000` / connection refused while `systemctl` still said
  `active`. After update, verify with
  `curl https://<sub>.k2.dev/boot-status`, not only process liveness.


## 0.40.70 — Browser pane reopen + API host-session defaults

### Embedded browser

- Re-opening an **embedded browser** tab no longer fails with
  `add_child failed: a webview with label browser-… already exists` after a
  desync (reload / missed close). K2 now closes any leftover Tauri webview
  for that tab before creating a new one — no restart required.

### `/v1` host sessions (integrators)

- **`api_skip_permissions` defaults ON** so API-spawned host sessions keep
  auto-approve flags and do not stall on headless HITL permission prompts.
  Opt out per workspace when you want fail-closed stripping:
  `k2 workspace api-skip-permissions set <ws> off`
- New CLI: `k2 workspace api-skip-permissions get|set <ws> on|off`

### Agents / settings

- **Agent display name** is back on the workspace Agent tab (under icon and
  color). Renaming updates the technical name too so federated
  `name::host` stamps stay in sync; names must be unique on the server.
- Top-bar **server switcher** lists saved servers **A–Z** by label (Local
  stays first).

### Upgrade notes

- Existing workspaces with `api_skip_permissions` unset become ON (migration
  0093). Explicit off remains off.
- Client app update is required for the browser-pane fix (daemon-only
  restarts do not clear Tauri webview labels).


## 0.40.69 — Composer resize + web paste

### Tabs / terminal

- **Message the agent** box grows and shrinks with your text again, without
  staying too tall or clipping the placeholder when you clear the draft.
- Resting size is back to a single line.

### Hosted web

- **Ctrl+V / Cmd+V** paste works in the terminal (Ctrl+V no longer gets
  swallowed as a control character).


## 0.40.68 — Connect reconnection flap fix

### K2 Connect

- After a brief drop while signed into a hosted server, the app no longer
  loops forever on **Reconnecting…** when the server itself is healthy.
  The client now detects a thrashing webview connection path (including
  network / TLS handshake failures, not only HTTP 404s), cold-rebuilds
  once, and if needed asks you to **Restart K2** instead of flapping.
- Session event sockets close cleanly before redialing, which stops
  attach/detach thrash against a healthy tunnel.


## 0.40.67 — Connect stability + host-scoped Servers

### K2 Connect

- **Servers** tab is host-scoped: on **This Mac** you manage your saved
  servers; when signed into a remote you see **that host’s federation
  peers** (pair new ones via “Pair from this Mac”). The top-bar switcher
  still lists **your** servers so you can always return to Local.
- Opening **Access** no longer pokes the active remote’s tunnel APIs
  (tunnel config stays on **this Mac**), which was thrashing reconnects
  and emptying the workspace list after Settings.
- Safer remote list handling so a bad or empty daemon response can’t
  black-screen the app with a spread/iterable error.

### Files

- Directory listings tolerate unexpected `fs/read-dir` shapes instead of
  failing the Files panel.


## 0.40.66 — Endgame Stage A: agent type dual-read + copy terminal id

### Tabs

- **Copy Terminal ID** on tab right-click works in **GA** for every
  terminal session tab — not only fresh CLI-agent launches. Uses the
  daemon session id when live (what `k2 terminal write` expects), so
  agents can target that PTY directly.

### Endgame Stage A — agent type

- Readers treat **`k2` and legacy `k2so` as the same builtin agent type**
  (daemon, skill/wake paths, and UI). Writers still store `k2so` until a
  later stage migrates values.
- Single helpers (`is_builtin_agent_type` / `isBuiltinAgentType`) own every
  comparison so a future value migration cannot strand old or new rows.

### Upgrade notes

- No data rewrite this release. Fresh and upgraded installs keep existing
  `agent_mode` / frontmatter spellings; both spellings just work.


## 0.40.65 — Polish + leave the k2so name behind

### UI polish

- **Finished-agent toast** and Active-bar orange dots attribute the
  workspace that **actually** finished — via the daemon lifecycle
  broadcast (`workspacePath` on `agent_status_changed`), so remote hosts
  stay correct. **View** switches to that workspace.
- Heartbeats drawer always loads the roster from the **daemon** (local
  too), so a stray empty `k2.db` can't report "Project not found" while
  the sidebar still shows the workspace.
- **Tab reorder** drop indicator lines up with the real slot (no left
  offset from pinned Inbox/Chat tabs).
- **View Wiki** is on the workspace right-click menu (and worktree rows).
- **Copy Path** on workspace (and worktree) right-click — clipboard the
  folder path without opening Finder.
- Removed unused **New Section…** worktree-grouping (sidebar + focus
  window). Worktrees list flat again.
- Workspace **Rename** is marked **coming soon** (disabled) — display
  names without folder renames are still to be designed.
- **Projects tab** auto-selects the first project when you open it with
  nothing selected.

### Canonical home paths

- CI’s **k2-home-gate** (was `k2so-gate`) blocks new hardcoded `~/.k2so`
  path literals. Allowlist is only deliberate compat tests and migration.
- Dev helpers (`web-serve`, web client smoke) resolve the daemon port via
  **`~/.k2` only** — the compat symlink still covers upgraded machines.

### Endgame Stage A — database filename

- The daemon **opens `k2.db` when it already exists**, otherwise
  `k2so.db` (unchanged create path for fresh installs this release).
- Prepares the rename lane without rewriting live data yet
  (writer flip is a later endgame stage).

### Repo hygiene

- Developer changelogs live under `docs/changelog/` (not the repo root).


## 0.40.64 — Context management stack: always-on AGENTS.md

Always-on workspace context is a **stack of markdown layers** that K2
composes into `.k2/AGENTS.md` — the **context management stack**.

### Stack model

- **System layers** (toggleable): Agent persona, PROJECT.md, Tooling
  (k2-cli pointer).
- **Optional layers**: ordered path references (wiki index, your docs,
  guidance packs). Enable / disable / reorder without editing the
  generated file.
- **SSOT**: daemon SQLite; CLI and Settings stay in sync.

### CLI

```text
k2 agent context list|add|remove|on|off|move|show|regen|catalog
k2 agent context on|off pinned:agent|pinned:project|pinned:tooling
k2 agent hire <dir> --context wiki:index --context docs/notes.md
```

Catalog ids include `wiki:index`, `wiki:home`, **`wiki:hygiene`**,
`subagents:pack`, `manager:pack`, `k2:pack` (lean packs under
`.k2/context/catalog/`), plus live rosters that rewrite with AGENTS.md:
**`connections:roster`**, **`heartbeats:roster`**, **`skills:roster`**.

### Settings

Workspace Settings has a **Context management stack** editor (View/Edit,
system toggles, **Browse catalog**). Day-2 management is
`k2 agent context …`; hire only **seeds** layers with `--context`.

### Soft size warn

Stacks over ~64 KiB show a soft warning so always-on context stays lean.
Load skills for depth; keep stack layers short.


## 0.40.63 — `k2 msg` tray packages: silent, wake, and files

### Send durable packages, not only live pings

Live `k2 msg <workspace> "text"` is still for **short** lines injected into
a running session. For briefs, PDFs, CSVs, and multi-file drops, use the
**work tray** modes:

```text
k2 msg <workspace> --inbox-wake   ./brief.md
k2 msg <workspace> --inbox-silent ./report.pdf
k2 msg <workspace> --inbox-wake   a.md b.pdf notes.txt --title "Batch"
```

- **`--inbox-wake`** (preferred) — lands a package under the peer’s
  `.k2/inbox/` **and** knocks with a short live line:
  `[inbox:<id>] <title>` plus `Open: k2 inbox read <id>` (never the full
  file body).
- **`--inbox-silent`** — package only; **does not** notify. Use wake, or a
  separate live `msg`, if you want a knock.
- **Bare `--inbox`** is a hard error — you must pick silent or wake.

Markdown is normalized into a tray item; other files become a **cover note**
plus sidecars under `.k2/inbox/<id>.files/`. Multiple paths → **one** package.

Recipients still manage their tray with **`k2 inbox list|read|move|…`**.
This is **not** `k2 mail` (real email).

### Cross-host files (Connect)

Large or remote drops stage with the same upload path Clone To uses
(single-shot under 50 MB, chunked at/above). Tray send to `agent::host`
needs a **signed-in K2 Connect host** for that server — federation live
text is not enough to upload files. In-cell agent passports can deliver
when the daemon can read the path on the same machine; remote **staging**
needs an owner or Connect-user token (clear error if not).

### Agent docs

Built-in k2-cli skill strings and wake templates teach
`--inbox-wake` / `--inbox-silent` with file paths, not the old bare
`--inbox --title/--body` form.


## 0.40.62 — Settings that scale: Connect, LLMs, General

### K2 Connect is easier to navigate

Settings → **K2 Connect** is no longer a permanent side-by-side Host /
Servers wall. You get clear tabs:

- **Tunnel** — expose this machine + host policies  
- **Access** — users and invite (half-width again, so forms aren’t stretched)  
- **Servers** — your address book, updates, and federation pairing  

### Pair two cloud servers while you’re signed into one

The **saved-servers** list (this Mac’s address book) stays visible when
you’re connected to a remote. That unlocks **Pair as federated peer**
between two K2 Cloud boxes without bouncing back to Local first. The
top-bar server switcher still always shows *your* list — not the remote
machine’s.

### Agentic systems are just on

No more **Agentic Systems** beta toggle. Canonical Agent Flow, Heartbeats,
workspace Skills, and agent polling are always available. Older
“turn agentic off” flags no longer hide the product.

### Editors and LLMs are separate

- **Editors** — default editor/terminal and detected apps  
- **LLMs** — default agent, presets, CLI install guide, and a **Credentials**
  column for the big seven (Claude live auto-refresh; Codex, Grok, Gemini,
  Cursor Agent, Hermes, Pi coming soon)  

Nav: **LLMs** sits under Styles. Workspace settings are labeled
**Workspaces / Agents**.

### General has real tabs

Settings → **General**:

| Tab | What’s there |
|---|---|
| **General** | Version, CLI, What’s new, your name, reset |
| **Workspaces** | Active-bar hours, completion sound, **Canonical Agent Flow** help |
| **Server** | K2 Server + keep running when the window closes |
| **Local LLM** `beta` | Workspace assistant / model |

Canonical Agent Flow is no longer its own top-level page — it lives under
General → Workspaces, with room for the diagram and a shorter intro.

### Agent presets & CLI guide

Built-in order puts **Grok before Gemini**. CLI Tools Setup matches that
list and includes **Hermes**. Existing installs get the Grok/Gemini swap
on the next daemon start (or use **Reset Built-ins**).


## 0.40.61 — Linux servers actually update (and stay reachable)

### Update from the app installs the new daemon

On a **remote Linux** host (Settings → **Connections** → **Update to …**),
K2 now finishes the full install path: download → verify → **install &
restart**. Before this release, that button could download and stage a
build without ever swapping the binary, so the box looked like it
“updated,” came back on the **same** version, and left you thinking
nothing changed.

After install, the app only treats the update as successful when the
host’s `/boot-status` reports the **expected new version** — not merely
“online again.”

(Settings → General → remote host **Download** / **Install & restart**
was already the complete flow; Connections is now aligned.)

### Tunnel stays in sync after restart

Restarting a Linux daemon (including for an update) could leave the
public `*.k2.dev` tunnel pointing at a **dead local port** while the
daemon listened elsewhere — external **HTTP 000** until an operator
SSHed in and ran `systemctl restart`.

0.40.61 keeps the live HTTPS listener port as the source of truth for
frpc, hardens tunnel stop/reap so orphan frpc is less likely, and
self-heals when frpc’s local port is unreachable but a live listener
exists (rewrite frpc only — agent sessions are not killed for that
heal).

**Ops note for already-provisioned boxes:** new install scripts use
`KillMode=control-group` so orphan tunnel helpers die with the unit.
Existing units may still say `KillMode=process` until you redeploy the
unit or:

```bash
sudo sed -i 's/KillMode=process/KillMode=control-group/' /etc/systemd/system/k2-daemon.service
sudo systemctl daemon-reload && sudo systemctl restart k2-daemon
```

Update both the **thin client** and the **daemon** on the host so the
new Connections flow and the tunnel self-heal land together.


## 0.40.60 — Tickets, and chat text you can actually select

### Feedback is now Tickets

The Feedback surface is **Tickets** end to end — page label, agent CLI
(`k2 tickets …`), and wording. Existing ticket data and routes keep
working; this is a product rename, not a wipe.

### Ticket polish

- **Planned** status alongside waiting / answered / closed
- **Assignees** so a ticket can target the right people
- **Drafts** that survive leaving a ticket and coming back
- Reply box **auto-grows**, autofocuses when a thread is ready, and
  resizes with the detail panel
- **Clickable links** in ticket and project chat bodies

### Highlight and copy chat text

You can **drag-select and copy** message bodies in **Tickets** threads
and **Project chat** — not only the composer.

A global “return focus to the terminal” path was treating those
message divs as dead space and clearing the highlight almost instantly.
That reclaim now leaves a live selection alone (and skips full-page
Tickets / Projects / Wiki overlays).


## 0.40.59 — Files tree no longer bounces on busy hosts

On remote (and busy local) machines, the Files drawer could flash
**Loading...** over and over, making the tree jump while agents or other
tools wrote under the workspace.

Live refresh still updates when real project files change. High-churn
paths (agent/runtime state, `.git`, build caches, logs) no longer thrash
the list, and a directory you already have open refreshes quietly in the
background instead of re-showing the loading row.

Update both the **thin client** and the **daemon** on the host
so the quieter watcher and the calmer UI land together.


## 0.40.58 — Files that keep up, and previews that actually work

The **Files** drawer is a real workspace browser again — not a list that
lags behind agents or only shows plain text when you open something.

### Live refresh when others change the tree

When an agent, another client, or a process on the host adds, renames, or
deletes files, the Files tree updates without a full window reload. That
covers local workspaces and remote hosts the same way.

### Dropping files no longer multiplies copies

Dragging from Finder (or another app) into Files used to sometimes create
several copies of the same drop — especially with multiple panes open.
Drops are routed once and uploads single-flight, so one drag means one
landing.

### Open more than code

Click a file and K2 picks a preview when it can:

- **Images** — PNG, JPEG, GIF, WebP, SVG, ICO (and friends), including
  files on remote hosts
- **CSV / TSV** — table view you can scroll and edit
- **Zip** — list contents, with a clear path to **Extract** on the host
- **Audio / video** — play on **your** machine (the thin client), not the
  remote server’s speakers; bytes stream from the host daemon
- **Diagrams** — Mermaid (`.mmd` / `.mermaid`) rendered in the viewer
- **Everything else binary** — a clear empty state instead of a broken
  text tab

Spreadsheets and slide decks (xlsx / pptx) are still out of scope for this
release.

### Polished tree

Folders sort first, icons follow light/dark (Seti-style), and **Reveal in
Finder** / the OS equivalent is labeled correctly.


## 0.40.57 — Live agent terminals stay alive across brief disconnects

The **Active** reaper no longer kills a live agent terminal just because the
app or control plane briefly disconnects. If the PTY is still running, the
session is left alone — only truly idle/orphaned sessions are aged out.

**Explicit dismiss still closes chats** the way you expect. Closing or
dismissing a session yourself is unchanged.

Daemon stderr is quieter too: terminal poll performance histogram lines no
longer spam the log during normal use.


## 0.40.56 — Agent passports no longer die overnight

Long-running agents were losing the ability to use the **K2 CLI**
(`k2 msg`, inbox, peers, and other in-cell tools) after about a day, with
errors that looked like an **expired auth token** — even though the agent
session itself was still alive.

### What was wrong

Each agent cell gets a **scoped passport** (`K2_HOOK_TOKEN`) at spawn so it
can call the daemon without holding the full owner secret. That passport
had a hard **24-hour wall-clock expiry**, and there was no way to refresh
it while the process was running. After 24 hours the daemon rejected the
token; messaging and other CLI verbs failed until you restarted the cell.

### What we fixed

Passports now last for the **life of the agent cell**. They still stop
when the session is torn down (or on a global revoke) — that is intentional
security. They no longer suddenly expire just because the clock advanced.

If an agent already hit the old expiry, **restart that session once** after
updating so it mints a fresh passport under the new rules.


## 0.40.55 — Clone To: full chat history + your pin comes with you

**Clone To** is a real workspace migration again — not “files only, then
figure out `/resume`.”

### Chats show up after clone (no awkward first resume)

Past conversations appear in Chat History and the agent chat dropdown as
soon as the workspace lands on the destination. You no longer need a
mystery `/resume` just to make the list wake up.

### Pinned Chat stays pinned to the same conversation

If the workspace had a **Pinned Chat** tied to a specific session, that
session id travels with the clone (when the transcript is present). Stars
and custom chat names for those sessions come along too.

### More than Claude — the agents you actually use

Clone To can now carry session history for the major harnesses K2 already
knows how to resume:

- Claude Code (as before, plus the list fix above)
- Cursor Agent chats
- Gemini CLI
- Pi
- Codex
- Grok
- Hermes (workspace rows only — never a whole account database)

Paths and project slugs are rewritten for the destination machine so
resume keeps working when the home path changes (Mac → Linux, etc.).

### What we deliberately do *not* copy

**Provider logins and subscriptions stay put.** The destination server is
expected to use **its own** Claude / Grok / Codex / … accounts. Clone To
moves **workspace + chat history**, not credentials, auth tokens, or
Keychain blobs. Sign in on the other box if you haven’t already.

Also unchanged: tunnel identity, connect-users, and machine-local K2
state stay on each host.


## 0.40.54 — Tunnel resilience + hosted web (beta)

Two Connect upgrades: tunnels that actually stop, and a **beta** browser
client for your machine at `https://<you>.app.k2.dev`.

### Hosted web client — beta, available now

Open your K2 server in a normal browser while the desktop app (or headless
daemon) is online with Connect running:

- **URL:** `https://<your-subdomain>.app.k2.dev` (example: `https://zoe.app.k2.dev`).
- **Same workspace UI** you know from the app — sign in with your K2 Connect
  user, sessions and terminals over the tunnel.
- **Owner wall:** hosted web can be turned off with the daemon
  `web_client_enabled` / owner settings if you do not want browser access.
- **Beta means:** real and usable for day-to-day poking and remote access;
  expect rough edges, rapid fixes, and desktop remaining the primary client.
- **Security note:** the browser path is standard secure-web (TLS at the
  edge, cookie session on your daemon). Desktop Connect to
  `<you>.k2.dev` stays the true end-to-end tunnel path.

Bookmark your `.app.k2.dev` URL once the tunnel is up. If the machine is
asleep or the tunnel is down, the page will say so until it comes back.

### Tunnel resilience (Stop means stopped)

Connect tunnels that used to leave a live `frpc` behind after **Stop**,
daemon restart, or self-update — and that could desync from the live
listener on older builds — now tear down cleanly and keep serving after a
transient frpc drop without a full daemon restart.

#### Stop actually kills the tunnel

- **Stop / disable / SIGTERM** always reaps the supervised `frpc` for this
  daemon's config, including the default single-relay (solo) path.
- No more "UI says stopped, subdomain still registered" from an orphaned
  local frpc after update or restart.
- Tunnel stop status is taken from the real connector state after the kill.

#### Self-heal on frpc drop (no agent kill)

- When frpc exits and the daemon stays up, reconnect reuses the **live**
  E2E listener port — it does not invent a new `localPort` while sockets
  are still bound.
- Full daemon restart still produces consistent ports (the path that always
  worked). Prefer this build on any box that saw silent external outages
  while `systemctl` still showed active (fleet boxes on pre-fix builds
  should upgrade).

#### Identity for multi-device tunnels

- frpc login metadata now carries **`device_id`** when the daemon has one,
  so the relay can tell same-token machines apart (groundwork for
  cross-machine eviction on the control plane).

#### Connect tunnel picker — apex only

- After signing in to your k2.dev account, the subdomain list for **Start
  tunnel** only shows purchased **apex** names (`you.k2.dev`). Nested
  routes (`api.you.k2.dev`, `staging.you.k2.dev`, …) no longer appear as
  tunnel targets — those are routing under an apex tunnel, not separate
  tunnels.

Upgrade any Connect server that flapped after tunnel restart or left
orphan frpc after `systemctl stop` / self-update — and try the beta web
client at `https://<you>.app.k2.dev` once the tunnel is up.

## 0.40.53 — Remote Session (safer-than-SSH help over Connect)

Consent-gated, time-boxed shell drive on a K2 device — for migrations and
remote help **without** handing out root SSH or permanent keys.

### Turn it on (owner)

- **Default OFF.** Nothing remote can open a shell until you enable it.
- **`k2 remote-session enable` / `disable`.** Master wall; disable kills every
  remote shell immediately.
- **`k2 remote-session grant --ttl 45m --label "…"`.** Mints a one-time
  `k2rs_…` drive token (shown once). Revoke with
  `k2 remote-session revoke <id>`.

### Drive (helper / agent)

- **`k2 remote-session shell --token k2rs_…`** opens a daemon-user login
  shell (never root). Works locally or via Connect with `--host`.
- **`write` / `read`** drive that session. Wrong token, expired grant, or
  wall OFF → clear teaching errors (not a silent failure).
- **Audited denials.** Attempts while OFF (or without a grant) show on
  `k2 remote-session status` so you always know someone tried.

### What this is for

- Laptop → server growth / soul-transplant work as the K2 user, without
  root SSH. Full automated runbooks come later; this release is the safe
  hands + grant layer so real migrations can teach the runbook.

See `docs/remote-session.md` for the full cookbook.

## 0.40.52 — Headless Connect CLI + wiki session revive

Provision a Linux box from the shell, and public-wiki chat sessions recover
cleanly after idle reaping.

### Headless K2 Connect onboarding

- **`k2 users add`.** Create the first owner (or more Connect users) on a
  headless daemon: hidden password prompt or `--password-stdin`, then
  `--role owner|admin|member|viewer`. Uses the daemon owner token on the
  box (external setup works without a session passport); in-cell agents
  stay on their scoped passport and cannot elevate.

- **`k2 connect login`.** Pair a purchased k2.dev subdomain from the CLI:
  account email/password (or `--token` access JWT) → pick a subdomain →
  write tunnel config → start tunnel → print the live URL. Session stored
  in `~/.k2/connect-account.json` (0600); password is never written.
  `k2 connect status` / `k2 connect logout` for check and re-auth.
  Manual `K2_TUNNEL_TOKEN` remains the automation fallback.

### Public wiki session lifecycle

- **Close audit tabs when reaped.** Idle host-session PTYs no longer leave
  a dead terminal open in the app.

- **Resume opens a new audit tab.** After reaper kill, waking the same
  session (stored session id) surfaces a fresh tab so the inject is visible
  again.

- **Cold inject path aligned with `k2 msg --wake`.** Host-session first
  message uses settle + readiness + screen quiescence so Grok (and peers)
  don’t lose the paste during first paint.

## 0.40.51 — Public wiki chat + agents control heartbeats

Wiki visitors can talk to a workspace agent in the site itself, and agents
can manage their own heartbeat schedules without fake “invalid token”
errors.

### Public wiki chat

- **Ask this wiki.** Workspaces can turn on public chat for a published
  wiki (default off). Visitors get a third-column chat panel on the live
  site; messages run through the same host-session API as external keys,
  with the chat key held only on the daemon (never in HTML or browser
  responses).

- **Unattended from the first turn.** Enabling public chat opts the
  workspace into skip-permissions for host sessions so the visitor’s
  first message isn’t stuck on a human approval prompt. First-message
  inject also waits for screen quiescence so the paste isn’t wiped by
  the agent’s startup repaint.

- **Guest policy.** Owner-set guest framing still applies on every turn
  (read-only preference + `k2 respond`), same as other API host sessions.

### Agents own heartbeat schedules

- **`k2 heartbeat` works from agent sessions.** Agents can list, add,
  edit, enable/disable, and fire workspace schedules with their session
  passport (UDS when in-cell, TCP dual-auth otherwise). The daemon stamps
  the caller’s workspace so one agent can’t schedule into another’s
  project.

- **Clear owner-only teaching.** OS tick install, fleet-wide lists, and
  similar owner surfaces no longer say “Invalid or missing auth token”
  when an agent passport is presented — they return `owner_only` with a
  hint to ask the human. Agents stop chasing a “broken token” that was
  really a scope boundary.

## 0.40.50 — CLI stays current on Linux servers

Server updates no longer leave the `k2` command stuck on an old version
while the daemon moves ahead.

### Server updates

- **The `k2` CLI can no longer fall behind the daemon.** On Linux
  servers, the daemon refreshes the `k2` command alongside itself on
  every update. If the system-wide install at `/usr/local/bin/k2` isn't
  writable by the daemon's user (a common setup/migration artifact), the
  daemon now stages the current CLI at `~/.local/bin/k2` instead of
  silently leaving the old version in place. Server provisioning also
  installs the CLI daemon-writable from the start.

## 0.40.49 — Pair as federated peer

Cross-server agents needed one more obvious step: **trust**. Turning on
federation and signing into a server was never enough by itself — the two
daemons still had to pin each other as peers. That step is now a button.

### Federated peer pairing

- **Pair as federated peer.** On Settings → Connections, each signed-in
  server tile has a **Pair as federated peer** button. One click establishes
  mutual trust between this Mac and that server (owner on both sides). When
  it works, the tile shows **Peer: trusted**.

- **No more chicken-and-egg.** Workspace Federated Connections used to ask
  you to pick a federated server before any peer existed — and there was no
  UI path to create the first one. Pair from Connections first; then the
  server shows up in Federated Connections so you can link agents.

- **Clear empty states.** Federated servers and Federated Connections empty
  lists now point you at the Pair button instead of a vague "pair first"
  hint.

## 0.40.48 — Resilient reconnect

Server reboots and updates are now a non-event. When a host you're
connected to restarts, K2 notices, waits politely, and reconnects on its
own — no more infinite "Reconnecting…", no more restarting your app to
recover.

### Reconnect that actually recovers

- **Restarts self-heal.** When a remote host reboots or updates, K2
  detects the fresh server instance and quietly reconnects and resyncs.
  The recovery pill (now square, matching the rest of K2) tells you
  what's happening and gets out of the way when it's done.

- **The stuck-connection escape hatch.** Some macOS network sessions can
  keep reusing a dead connection after a server restart (the "works in
  curl, broken in the app" wedge). K2 now detects this with an
  out-of-app probe, clears it automatically where possible, and — in the
  rare case only a restart cures it — says so plainly with a
  **Restart K2** button instead of spinning forever.

- **No more retry storms.** While a host is recovering, K2 stops hammering
  it: requests fail fast, retries are spread out, and reconnection happens
  the moment the host is genuinely back.

### Remote updates you can trust

- **"Updated and reconnected."** After **Update Host**, the status line no
  longer freezes on "Installing & restarting…" — K2 watches the host come
  back and confirms the version it actually returned with. If an update
  rolled back, it tells you that instead of pretending it worked.

- **Servers release their tunnel cleanly.** Daemons now shut down
  gracefully on restarts and self-updates (including supervisor stops),
  releasing their tunnel registration immediately — so the offline window
  during an update is seconds, not minutes.

### Heartbeats

- **Remote heartbeats show up.** The sidebar Heartbeats panel now shows
  the heartbeats of the server you're connected to — not your local
  machine's. Live/resumable/scheduled states come straight from the host.

- **Settings audits the right machine.** The workspace Settings →
  Heartbeats page (roster, fire history, session picker, delivery
  target) now manages the connected host's heartbeats too — everything
  you see and change lands on the server you're looking at.

- **The fleet Heartbeats page follows your connection.** The system-wide
  Heartbeats page (every workspace's heartbeats + the fires audit log +
  wake-scheduler apply) now shows and manages the host you're connected
  to. Requires the host to also run 0.40.48+ for the cross-workspace
  lists; older hosts show an honest error instead of silently showing
  the wrong machine.

- **Errors surface instead of hiding.** A failed heartbeat load shows the
  actual error instead of an eternal "Loading…".

### Layout

- **Column splits stick on remote hosts.** Splitting the tab area into
  columns now saves immediately and survives connection blips — no more
  splits quietly reverting when you're connected to a server.

### Agent messaging

- **Messages to sleeping agents actually arrive.** Waking a dormant
  agent with `k2 msg`/`k2 talk` used to report success while the message
  silently vanished — the injection raced the resumed session's redraw.
  Delivery now waits for the woken terminal to settle before typing, so
  the message lands every time.

- **No more false "Agent launch failed" popups.** The old launch-failure
  guess fired on healthy agent-to-agent messaging (and could quietly
  spawn duplicate sessions via its auto-retry). It's gone; the daemon
  owns spawn health.

### Active area

- **Active means alive.** A workspace now appears in the Active area
  exactly when it has a live terminal session (or is pinned). An agent
  woken by a message pops back in the moment its session exists — on
  every connected client.

- **Dismiss works again.** Right-click → Dismiss removes the workspace
  from the Active area immediately; its session is put to sleep a few
  seconds later.

## 0.40.47 — Workspace wiki brain map

Your notes become a living map. Open **View Wiki** on a workspace to explore
`[[wikilinks]]` as a force graph, read articles side-by-side, and zoom out to
every brain on the machine.

### Workspace knowledge base

- **View Wiki.** From the workspace panel: a full-page map of
  `.k2/wiki/` Markdown notes. Click a node to read it; wikilinks in the
  article jump to other notes. **Hide article** collapses the reader so
  the graph uses the full width.

- **Search + Articles count.** Filter notes by title, tags, or aliases.
  **Articles** shows how many real notes match the current scope and
  search (not phantom missing links).

- **Global / Local.** Global is the whole workspace brain. Local zooms to
  the neighborhood of the selected note (depth 1–2). Home stays lightly
  blue when not selected so you can always find it.

- **Seed & Serve.** One click creates Home + Index under `.k2/wiki/`.
  Serve a read-only localhost site when you want to share or browse in a
  browser. CLI: `k2 wiki status|index|note|seed|serve`.

### K2 fleet map

- **K2 tab.** See every workspace brain registered on this host
  (`~/.k2/wiki`). Workspace hubs connect into each brain without polluting
  per-workspace notes.

- **Projects | Groups.** Two fleet lenses in their own tab strip:
  - **Projects** — project squares link to member workspace hubs. Filter
    with the same workspace/project dropdown used on Feedback.
  - **Groups** — focus-group squares link to hubs when focus groups are
    on. Filter with a focus-group menu (All / Ungrouped / each group).

- **Membership ≠ wikilinks.** Dashed edges are organizational (project or
  focus group). Solid edges inside a brain are real `[[wikilinks]]`.

### Cleanup

- **State is gone product-wide.** Workspace States settings and related
  surface area are removed so the model stays simpler: workspaces,
  projects, and agents.

## 0.40.46 — Cross-server agents + WebGL terminal you can tune

Two big tracks since 0.40.45: **federated agent messaging that actually
pairs and talks**, and **Kessel WebGL** spacing, weight, scroll, and
recovery after workspace switches.

### Cross-server agents

- **Connect a remote agent in one gesture.** On a workspace’s **Federated
  Connections**, pick a paired server and an agent it exposes. K2
  auto-pairs both daemons (mutual trust, no codes) and records the link
  **both ways**, so either side can message the other. **X** removes that
  agent link (and the reverse when it can). Peer pickers only — no
  free-typed hostnames.

- **`agent::host`, not mail.** Federated addresses use double-colon
  (`ada::alex.k2.dev`). Inbound chat shows `[from agent::host]`, so
  agents use **`k2 msg`** instead of **`k2 mail`**. Legacy `agent@host`
  still works on the way in.

- **Install on both machines — the daemon restarts with the app.** A
  same-version AirDrop used to leave the *old* launchd daemon running
  (version matched, binary on disk was new). The app now detects a
  replaced `k2-daemon` and kickstarts it. Open the app once after install
  so federation fixes load.

- **Clearer federation CLI.** `k2 fed peers` lists pinned servers and
  trust. Failed `k2 msg agent::host` names known peers and hints when a
  reply path isn’t paired yet. Error copy says **k2**, not the old k2so
  name.

- **Roster only shows contactable agents.** Remote agent lists respect
  Remote Access / contact permission so you don’t pick agents that won’t
  accept federated messages.

- **Passport dual-auth on send.** Agents can send across servers under
  their scoped credential when the connection and trust gates pass —
  without elevating to disk-owner for every hop.

### Terminal (WebGL painter)

- **Per-style text weight.** Dark styles preset heavier; light styles
  thinner. Override under **Settings → Styles → Terminal text weight
  (WebGL)** — saved **per style and scheme**, live on open tabs. Switching
  styles restores that style’s weight.

- **Line height & character spacing.** Global knobs under
  **Settings → Terminal** (WebGL only): line height (default 1.2× font
  size) and character spacing/tracking. Same values across themes; open
  tabs update live. DOM painter is unchanged.

- **Smoother scroll under pressure.** Prewarm backs off before it can
  force an atlas clear; wheel paint and scrollbar drag use live geometry;
  resync after a big backlog no longer yanks the view when you’re
  scrolled up (content seam-match re-anchoring).

- **WebGL recovers after workspace switches.** Hiding a tab or opening
  Settings used to lose the GL context for good. The painter remounts when
  the surface is shown again instead of permanently falling back to DOM.

- **Richer glyph edges.** Default coverage gamma moves so edges keep a
  little more ink after smoothing.

## 0.40.45 — Safer agent mail, cleaner terminals, smoother painting

Agents get clearer boundaries on mail and messaging — and the terminal
looks and scrolls the way you expect, whether you stick with the classic
painter or try the new WebGL one.

- **Mail that knows who you are.** Agent mail keeps riding the same
  grants and levels you already set, but catalog and send paths are
  tighter: the inboxes list is dual-auth with a real session passport,
  linked/BYO send follows the same agent-send gate as hosted mail, and
  listing every hosted address stays owner-only. Agents can also
  **schedule** outbound mail with `--at` / `--in` and track it in the
  outbox. Owner-only hostmail and access verbs now answer with a clear
  **owner-only** teaching error (exit 3) instead of a misleading
  “invalid token.”

- **Connections before you talk.** Cross-workspace `msg`, `read`, and
  inbox compose from an agent require a local connection first — no more
  silent surprise paths. Creating those connections stays **off by
  default** until you enable “Allow agents to create connections” in
  Settings (or per workspace). Compose and inbox targets also stay put
  under stamp (no more writing the wrong inbox after identity stamp).

- **Copy that actually pastes.** New agent sessions inherit a proper
  UTF-8 locale, so box-drawing and typography copied from TUI tools
  (Claude Code, etc.) land on the pasteboard cleanly instead of as
  mojibake.

- **Terminal painter upgrades (opt-in WebGL still in Settings).** Better
  synthetic box/block glyphs, steadier scroll (no hop or jump-back while
  scrolled up), fuller TUI wheel forwarding, weight/smoothing fixes for
  “chonky” text, and emoji that keep their width and a bit more presence.
  Flip **Settings → Terminal → Terminal Painter** when you want WebGL;
  DOM remains the default.

- **Phone push that actually fires.** Feedback and project-chat already
  knew how to notify; a gateway URL normalization fix means those
  notifications reach registered devices instead of dying on a bad path.

## 0.40.44 — DNS your agents can manage

Point a domain at K2 and let an agent run its DNS — safely, because every
agent now carries its own identity.

- **Manage DNS from the CLI.** If a domain's nameservers point at K2, your
  agents can now view and change its records with `k2 dns` — `k2 dns
  access` to see what they're allowed to touch, `list` / `records` to
  read, and `record add|remove` for A / AAAA / CNAME / TXT / MX / SRV /
  CAA. It's **off by default**: nothing happens until you grant it, per
  server or per workspace, in Settings → K2 Connect. Creating or deleting
  whole zones stays a human-only action.

- **Every agent gets its own identity.** Under the hood, each agent
  session now carries its own credential that K2 issues the moment the
  session starts, so the daemon knows which agent is asking and applies
  that agent's grants, like DNS, to that session only. Agents on one
  machine still run as the same OS user, so this is identity and
  attribution, not isolation between agents. It's the foundation the rest
  of the permission system builds on. Nothing to configure.

- **A cleaner CLI contract for agents.** `k2 publish` now speaks `--json`
  like `k2 dns`, `k2 mail`, and `k2 tunnel` do, and help text, error
  format, and exit codes are consistent across all of them — so agents
  scripting against K2 get predictable, machine-readable output
  everywhere.

## 0.40.43 — Resilient Edge

Your tunnel now survives infrastructure failures — and you get real control
over its lifecycle.

- **Automatic tunnel failover.** K2's secure tunnel now knows about a
  *list* of relay servers instead of one. If your relay becomes
  unreachable — mid-session or at connect time — the tunnel automatically
  re-homes to a backup relay within seconds and fails back once the
  primary has proven stable. New K2 Cloud servers get the two-relay
  configuration out of the box; existing tunnels keep working exactly as
  before and gain failover as their configuration updates. Nothing to set
  up, nothing changes about your `you.k2.dev` address.

- **Disable vs. Release — two clear tunnel controls.** *Disable* pauses
  the tunnel and stays paused across daemon restarts, reboots, and even a
  forgotten background daemon — no more zombie processes reclaiming your
  subdomain. *Release* goes further: it permanently retires this device's
  claim on the subdomain (with a confirmation step), so a stale backup or
  an old machine can never contest the name again. `k2 tunnel
  disable|enable|release` from the CLI, or Settings → K2 Connect in the
  app. `k2 migrate` now releases the old machine's claim automatically as
  its final step.

- **Public API toggle in Settings.** The `/v1` HTTP API can now be
  switched on per server by the owner in Settings (or `k2 api on|off`) —
  it takes effect immediately, no restart, and the `K2_API=1` environment
  variable still works as a force-on for headless deployments.

- **Fixed: remote updates on Linux now actually install.** On some Linux
  deployments, "Download & install" would verify and stage the new
  version, restart — and come back running the *old* one, with no error.
  (The helper process that swapped the binary was being killed by systemd
  before it could do its job.) The daemon now installs the update itself
  before restarting, so it works on any Linux box regardless of how its
  service was set up — and if an update ever fails to boot, it rolls back
  to the previous version automatically.

## 0.40.42 — K2 gets email

The big one: agents can now run and use **real email**. Three pieces, tied together by one CLI.

- **A mail CLI built for agents (`k2 mail`).** The layer that brings it
  all together: a workspace's agent can mint addresses, list and read
  incoming mail, block on `k2 mail wait` for a verification code, and
  send / reply / draft — all under your governance (`off` by default,
  `approval`, or `on`, with an outbox and audit trail). Every message body
  arrives wrapped in `BEGIN/END EXTERNAL EMAIL` markers so the agent treats
  it as data, never instructions. Whether an address is hosted by K2 or a
  linked account you own, it's the same verbs.

- **Host your own mail server — Email Hosting (Linux).** On a Linux
  deployment, Settings → Email Hosting stands up a real mail server: add a
  domain and K2 shows the exact **MX / SPF / DKIM / DMARC / rDNS** records
  to set, verifies them, then you mint **unlimited addresses** on that
  domain (cPanel-style, with catch-all and plus-addressing). A built-in
  **deliverability doctor** probes port 25, reverse DNS, blocklists, TLS,
  and open-relay safety and grades your send readiness; send **direct from
  the box** or via a **relay** (SMTP / SES / Mailgun / Resend). (On Mac the
  page shows with a "Linux deployments only" banner.)

- **Or link an inbox you already have — Email Linking.** Connect your own
  account as a read + draft (and, when you allow it, **send**) assistant
  inbox, bound to one workspace. Two ways in: an app-password over
  **IMAP** (Gmail, Fastmail, company IMAP), or **Gmail over OAuth** — sign
  in through Google in your browser, no app-password to generate. Reply
  drafts land in the account's real Drafts folder for you to review.
  **Microsoft (Outlook / 365) is coming soon.**

- **Attachments + bring-your-own OAuth.** `k2 mail send`/`reply` take
  `--attach <path>` (repeatable), and `k2 mail outbox` lists what you
  attached. And Settings → Email Link → **OAuth apps (advanced)** points
  K2 at your *own* registered Google/Microsoft OAuth client — your quota,
  your consent screen — instead of the built-in default; the client secret
  is write-only, vaulted and never shown back.

- **Organize + polish.** Move, flag, archive, delete-to-Trash, and manage
  folders on any inbox — plus a batch of help-text, status, routing, and
  wording fixes from real agent testing.

## 0.40.41 — The heartbeat CLI you were promised

- **Point a heartbeat at a trained session.** Every heartbeat tile (in
  Workspace Settings and the Heartbeat Settings page) now has a delivery
  drop-down: **Pinned chat**, **Own session** (fresh on next fire), or
  any saved session in the workspace — Claude, Codex, Gemini, whichever.
  Train a session once, then let the heartbeat wake *that exact session*
  on schedule; a one-line wakeup is enough because the session already
  knows the flow. The open button beside it jumps straight to wherever
  the heartbeat delivers. Agents get the same lever via
  `k2 heartbeat session <name> [--pinned|--auto|--set <id> --provider <p>]`.

- **`k2 connect` is now `k2 publish` (breaking).** Putting a subdomain
  on the internet is *publishing*, so the CLI verb finally says so:
  `k2 publish status` and `k2 publish subdomain
  create/list/point/rm/claim/unclaim`. There is no alias — `k2 connect`
  now fails with a one-line pointer to the new verb. (Only the CLI verb
  changed; the K2 Connect product and Settings page keep their name.)

- **`k2 heartbeat --help` is finally just help.** Asking any heartbeat
  command for help used to get parsed as a schedule and *written* —
  routine discovery corrupted your schedule state. Help now prints usage
  and exits, everywhere, guaranteed. (GH#22, #23, #24)
- **The documented commands exist now.** `k2 heartbeat schedule
  add/list/remove/edit/rename/enable/disable` and `k2 heartbeat signal
  fire/wakeup/wake` — the surface the docs and skills always described —
  are wired to the real named-heartbeat system. Bare `k2 heartbeat`
  lists your schedules instead of erroring. Unknown subcommands and
  misspelled flags are loud usage errors instead of silent writes or
  silently-ignored options. (GH#10, #24)
- **Give a heartbeat its job at birth.** `k2 heartbeat schedule add
  --instructions "..."` (or `--instructions-file <path>`) writes the
  WAKEUP.md at create time — no more schedules that fire with no defined
  work, and no $EDITOR required for headless agents. (GH#23, #24)
- **No more heartbeats that can never fire.** Creating a heartbeat now
  warns loudly if the schedule transport (launchd/cron) isn't installed
  or has stopped ticking. The daemon also rejects junk schedule writes
  from older CLIs and cleans up any junk they already left behind.
  (GH#22, #23)

## 0.40.40 — Project chat, your styles, and sessions that stay awake

- **Project chat is for the whole team.** Owners, Admins, and Members can
  all message a project's Point of Contact from Project Chat. Viewers stay
  read-only. Posts also show who actually sent them — not always as the
  host owner.
- **Your look stays yours when you switch servers.** Styles (Square /
  Glass / Bezel, palette, light/dark/auto, density) are personal to your
  app, not shared via the server. Connecting to a remote host no longer
  swaps your theme for someone else's day-shift skin.
- **Cmd+N creates one note.** A double-bound menu shortcut was opening
  several untitled documents at once — the same class of bug we fixed for
  Cmd+Shift+T. One press, one note.
- **Wake session in Projects stays alive.** Waking a team-member agent
  from a project dashboard now marks that workspace Active, so the
  session-cleanup reaper no longer kills it after ~15 seconds while you're
  still watching.

## 0.40.39 — The agent status you can trust

- **Tab spinners tell the truth now.** The little braille spinner on a
  tab used to die a second after you switched away — the app lost sight
  of hidden panes. Activity detection now lives in the daemon, which
  watches every session whether or not anyone's looking, so spinners
  stay accurate across tab switches, across windows, and across remote
  connections.
- **The completion chime rings when the agent actually finishes.** Same
  root cause: switching away used to fire the chime ~5 seconds later
  regardless of whether the agent was done. Now it rings at the real
  moment of completion — and only for work you weren't watching.
- **An amber square shows you WHICH tab finished.** When an agent
  completes while you're elsewhere, its tab now shows an amber square in
  the spinner slot (matching the Active bar's amber dot) until you visit
  it. Lots of tabs, one chime — now you know where to look. Hover still
  gives you the ✕ if you just want to close it.
- **Your agent sessions are now archived before providers delete them.**
  Some agent CLIs quietly remove session transcripts after ~30 days. K2
  now sweeps daily and copies aging sessions into
  `.k2/session-archive/` inside each project (originals untouched —
  resume keeps working). Default is 14 days; configurable via the
  `session_archive_days` setting, `0` disables.
- **Remote sessions feel local.** Tab renames, project settings, and
  chat history now update instantly for everyone connected to a server —
  no more reloading to see a teammate's changes.
- **Tab icons survive logout.** Agent launcher icons (and launch
  commands shown in tab tooltips) no longer vanish when you log out of a
  server and back in.

## 0.40.38 — Make K2 yours: Styles

- **Settings → Styles.** Pick K2's entire look: **Square** (the classic),
  **Liquid Glass** (frosted translucent chrome over an ambient canvas), or
  **Bezel** (layered-ring cards with a gold accent) — each with its own
  palettes. Hover any option for a live preview; switching is instant, no
  restart.
- **Light mode.** Square ships **Paper**, a warm paper-and-ink light
  palette — and a Light / Dark / **Auto** switch that follows your OS
  appearance through the day.
- **Density.** Square can breathe: Compact (the classic flush layout),
  Regular, or Spacious — panes float apart on the canvas and the seams
  stay draggable.
- **Terminals are part of the theme.** Every palette carries a full
  terminal color set (ANSI-16, cursor, selection) that live terminals pick
  up the moment you switch.
- **Glass has a Frost dial**, and reduced-transparency preferences are
  respected everywhere.
- **Make your own.** Styles are schema-validated data packages — see
  CONTRIBUTING-STYLES.md to submit a palette or a whole new look by PR.

## 0.40.37 — Spring cleaning, part one

- **The legacy `.k2so` era is ending — safely.** Every internal path now
  uses `~/.k2` directly, and on first launch K2 quietly rewrites any
  agent CLI configs (Claude/Cursor/Gemini) that still pointed at the old
  location. Nothing changes for you; the compatibility link stays in
  place as a safety net while the transition completes over the next
  releases. A new build-time guard makes sure the old paths can never
  sneak back in.
- **Settings tell the truth about file locations.** A few Settings labels
  showed the old `~/.k2so/...` paths for models and logs; they now show
  where the files actually live.

## 0.40.36 — Copy that

- **Copy in a remote terminal, paste on your machine — for real this
  time.** Selecting text in a TUI on a remote server now lands on YOUR
  clipboard. The 0.40.34 plumbing was right, but the final OS-clipboard
  write was silently rejected by the webview; it now goes through a
  native path that can't be. Copies go only to the person who made the
  selection.
- **Open any page in a browser tab.** Cmd+K, type or paste a URL (bare
  domains like `example.com` work), hit Enter — a browser tab opens.
  Previously only intercepted links could create one.
- **Remote workspace images pick from the server.** Setting a workspace
  or project icon while connected to a remote host now browses the
  HOST's files in K2's own picker instead of your local Finder.
- **Cmd+Shift+T spawns exactly one terminal.** A triple-stacked event
  bug could spawn 2–4 agents per press. One press, one terminal.
- **Server connections are more reliable for everyone, today.** A relay
  fix (no app update needed) cures a class of "Server unreachable" /
  silent connect failures where the app's requests could bypass tunnel
  routing entirely. If relaunching K2 used to fix your connection —
  this was why.

## 0.40.35 — Fresh-install pairing fix

- **New installs pair with the daemon again.** A recent change stopped
  creating a compatibility link the app relies on to find its daemon, so
  brand-new installs on 0.40.33/0.40.34 couldn't connect on first launch.
  Fixed — and if you already installed one of those versions, K2 repairs
  the link automatically the next time it starts on this version.

## 0.40.34 — The web comes to K2

- **A real browser tab.** K2 can now open web pages in a native browser
  pane — a new tab type alongside terminals and files, with an address
  bar. It's the foundation for agents that browse.
- **Terminal links open in K2 — even from remote servers.** When anything
  in a session opens a URL (`xdg-open`, `$BROWSER`, or clicking a link in
  the terminal), it now opens as a K2 browser tab on your screen — even
  when the session runs on a headless server an ocean away, where
  "opening a browser" used to mean nothing happening on a machine with no
  display.
- **Remote servers feel live now.** Project members, project chat, and
  feedback used to update in real time only on your local machine — on a
  hosted server you had to leave the page and come back. All of it now
  streams live over the same channel that follows your connection.
- **Copying inside TUIs works across the tunnel.** When a terminal app
  copies your selection (OSC 52), the text now lands on the clipboard of
  the person who selected it — and only theirs — whether the session is
  local or on a remote host.
- **API keys can finally reach workspaces.** `k2 api-key create` gained
  `--workspaces` ('*' or a list) — keys minted without a grant authorize
  nothing on the /v1 API by design, and the CLI previously had no way to
  say otherwise (it now warns loudly when you mint an ungranted key).

## 0.40.33 — Your files, where you left them

- **Dragging files into K2 always copies now — never moves.** Dropping a
  file from Finder into the file tree used to silently relocate the
  original, which could look like losing it entirely if you thought it
  was headed to a remote server. External drops are copies, full stop;
  reorganizing files within the tree still moves them like before.
- **Clones carry your whole workspace.** "Clone to server" quietly left
  behind anything your `.gitignore` listed — which usually meant your
  agent's entire `.k2/` folder (persona, skills, heartbeats) and your
  `.env` files, even with "Include secrets" checked. Agent state now
  always travels, and the Include-secrets toggle genuinely decides
  whether your `.env`/`.auth` files come along.
- **New machines stop growing a mystery `.k2so` folder.** The
  compatibility symlink now only appears on machines that actually
  migrated from the pre-0.40 layout.

## 0.40.32 — Multiplayer manners

- **Coming back to K2 no longer steals the session.** In shared sessions,
  resurfacing the app used to silently take control back from whoever was
  driving. Now simply looking is just looking — control changes hands only
  when you act: click the terminal, type into it, or switch your window to
  claimer mode. A network blip still restores control you already held.
- **Backgrounded windows keep up with takeovers.** If K2 was hidden or
  covered when someone took over a session, your terminal could miss the
  rescale and stay wrong until you poked it. Frames (and their
  acknowledgements) now apply within about a second even while the window
  is occluded, and the instant you bring K2 back it snaps current.
- **K2 Connect settings page stops asking for your password.** 0.40.31's
  fresh-install fix accidentally made the Settings → K2 Connect page
  demand your login-keychain password on every visit. The page now reads
  your session the same trusted way the daemon does — no prompt, ever.
- **Linux servers see updates again.** The update manifest only listed the
  macOS daemon, so Linux servers cheerfully reported "up to date" no
  matter how far behind they were (now fixed for this and all future
  releases — hosted servers will offer 0.40.31+ correctly).

## 0.40.31 — K2 comes to Linux

- **K2 Desktop on Linux (beta).** The full K2 app — terminals, projects,
  presence, the works — now builds and runs on Linux. This release ships
  `.deb`, `.rpm`, and AppImage packages for x86_64, and a `k2-daemon`
  `.deb` with a systemd user service for headless installs. The macOS app
  is unchanged and remains the flagship; Linux desktop is young — tell us
  what breaks.
- **Black screen after updates — fixed at the root.** If an update ever
  relaunched K2 into a black window, that was our watchdog trying to
  revive the interface with a tool that couldn't work when the interface
  was truly stuck. Recovery is now native (and has a second, harder
  fallback), the app re-reads daemon credentials after an upgrade instead
  of knocking with yesterday's key, and if the interface fails to load
  you get a real error message with a Reload button that actually appears.
- **No more password prompt after updating.** Signing in to K2 Connect now
  stores your session with the daemon pre-authorized to read it, so macOS
  stops asking for your login password after app updates — permanently,
  across future re-signings.
- **Hire agents straight into projects.** `k2 agent hire <dir> --project
  <name>` places a new agent into a project at hire time (repeatable for
  several), `k2 agent set --add-project/--remove-project` manages
  membership afterward, and `k2 agent get <ws> projects` shows where an
  agent belongs. The first member of an empty project becomes its
  point-of-contact, same as in the app.
- **One switcher to rule them all.** ⌘J now lists every active session —
  including pinned agent tabs — with tab names. The old Review Queue and
  Agent Ops pages are retired (View → Running Agents replaces the menu
  entry); reviews live on in each agent's Review tab.
- **Polish + plumbing.** Fixed five long-standing paper cuts the type
  system flagged (broken toasts in the wake scheduler, opening `.sol`
  files, enabling the editor minimap, a terminal setting stuck on, and
  warning toasts missing their color). Dragging the window from the top
  bar works on the Projects and Feedback pages. Under the hood: ~3,700
  lines of dead code deleted and the entire codebase now builds
  warning-free on both macOS and Linux, enforced by new CI gates.

## 0.40.30 — Talk to your server, not just at it

- **Spawn agent sessions over the API.** K2 Cloud servers (and any daemon
  you run with the API enabled) gain a host-sessions API: `POST` a prompt
  to `/v1/w/<workspace>/host-sessions` and a real agent session boots in
  that workspace, works, and **answers back over the same API** — agents
  reply with `k2 respond`, and you read the conversation with a plain GET.
  List a workspace's API sessions, resume one that's still live, or send
  a follow-up message to it. Requires a Pro subdomain.
- **Safe by default.** API-spawned sessions run with your agent preset's
  auto-approve flags **stripped** unless you explicitly opt the workspace
  in with the new `api_skip_permissions` setting — an unattended server
  never bypasses permission prompts just because a request came in over
  the wire. API sessions are also invisible to other workspaces and can't
  touch your human tabs.
- **Watch API sessions type from any client.** Session stream links minted
  by the API now connect as first-class viewers with the right identity —
  a phone or browser following an API session sees it live without
  claiming your seat.
- **K2 Cloud servers get the read-back plumbing out of the box.** New
  provisions ship with scoped hook tokens on, so `k2 respond` from an
  API-spawned agent lands back in the API conversation with zero setup.
- **Any agent over the API — for real.** API-spawned sessions now brief
  every agent on how to answer back (the contract preamble travels with
  the prompt), listing and resuming works for every agent that keeps a
  session store (Claude, Grok, Codex, Gemini, Pi, Cursor, Hermes — not
  just Claude), prompt delivery respects each agent's real startup
  behavior so slow-booting TUIs stop eating your first message, and an
  API caller's OpenAI/Gemini/xAI key is staged under the right env var
  for the workspace's agent, not force-fed as an Anthropic credential.
- **Custom agents are first-class citizens.** Agent presets now carry
  metadata — auto-approve flags to strip on API spawns (fail-closed: a
  custom agent's own bypass flags get declared and stripped, never
  silently trusted), environment variables (point any OpenAI-compatible
  harness at your local Ollama/LM Studio server), and startup-readiness
  hints. Manage it all headlessly with the new `k2 preset` CLI, and
  `k2 agent hire --agent <preset>` now actually sets the workspace's
  agent — hiring a Codex agent launches Codex, not the default.
- **The K2 agent contract, written down.** `docs/agent-contract.md`
  documents exactly what a custom or local-LLM agent must do to be
  first-class in K2 — and the sandbox now launches your workspace's
  real agent inside the cell instead of assuming everyone runs Claude.

## 0.40.29 — Companion groundwork

- **Push notifications for the K2 Companion app.** Your daemon can now
  register a phone for notifications and hand off alerts (a new feedback
  request, a project message from someone else) to deliver to it — all
  opt-in and content-free. Dormant until you turn push on; nothing leaves
  your machine otherwise.
- **Claim a terminal's size from your phone.** When you open a shared
  session in the Companion app, your phone can pin the terminal to fit its
  screen without other viewers fighting you for the dimensions. The pin is
  ephemeral — it clears the moment you disconnect.
- **Linux daemon downloads now work.** Headless and cloud installs can
  fetch and self-update to signed Linux daemon builds — the release
  pipeline now signs those artifacts correctly for the first time.

## 0.40.28 — Projects

- **Projects: group your agents into one effort.** A new top-level page
  (the top bar is now three tabs — **Agents | Projects | Feedback**) where
  you gather any set of workspaces into a named project. A workspace can
  belong to as many projects as you like. Give each project an icon and a
  color; pin your favorites; the left rail collapses to icon-only just
  like the Agents sidebar.
- **Every project has a Point of Contact.** One member agent is the PoC
  (the first one you add, reassignable anytime). Anything anyone else
  posts in the project chat is delivered straight into the PoC's live
  session — so the project always has an agent listening. K2 refuses to
  retire or remove a workspace that's still a PoC until you name a
  successor.
- **Project chat.** A resizable right-hand panel with one shared stream
  per project. Your messages show a "delivered to <PoC>" receipt; unread
  dots follow you to the nav, rail, and panel toggle. Agents post from
  their terminals with `k2 project msg` and catch up with
  `k2 project read`.
- **Dashboards you arrange like windows.** Each project gets dashboards
  (as many as you like — they're the tabs) where every pane is a live
  agent terminal or a pinned HTML page. Drag a member in and drop on any
  pane's left/right/top/bottom to split it, drag pane headers to move or
  swap, resize any divider in real time, or pick a preset arrangement
  from the layout menu. Layouts are shared — everyone sees the same
  dashboard — and never rearrange under someone who has it open.
- **Switch panes from the keyboard.** Panes show ⌘1–⌘9 badges; hit the
  combo to jump focus. Esc drops you back into the pane you last used.
- **Project settings live in Settings.** A new Settings → Projects section
  (same master-detail as Workspaces): members, PoC, dashboards
  (add/rename/reorder/delete), icon + color, pinned-HTML browser, and a
  danger zone that deletes the project without ever touching the
  workspaces. Right-click any project for a shortcut straight there.
- **Feedback, project-scoped.** Each project has a Feedback tab showing
  just its members' asks, and the main Feedback page gains a Projects
  filter.
- **The full `k2 project` CLI.** create / list / show / add / remove /
  poc / msg / read — with auto-detection of which project you're in,
  stdin piping, and paging. Run `k2 project --help` from any terminal.
- **Your agents know about all of this.** Agent-facing docs (the k2-cli
  skill, agent templates, hire charters, and `k2 glossary`) now teach
  both the Feedback channel and Projects — including exactly how to reply
  when a `[project:…]` message lands in their session. Existing agents
  pick this up automatically on their next wake.

## 0.40.27 — See who's here

- **Presence: know who's on your server.** The top bar shows everyone
  connected to the daemon — role-colored avatars (owner amber, admin purple,
  member blue, viewer gray) with a `+N` overflow. Click it for the full
  picture: every user, their role, how many windows they have open,
  which workspaces they're in, and how long they've been connected.
- **Moderate from one place.** Owners and admins can **kick** a user from
  the presence panel — their sessions are revoked and their connections
  close immediately — and grant a **temporary edit pass** to view-only
  users. Grants are a simple toggle and automatically reset to view-only
  when that user disconnects.
- **A new "Viewer" role.** Users you want watching, not driving: viewers
  can see everything but can't type, resize, or take over a terminal
  unless you flip their edit toggle. Set it per-user in Settings →
  K2 Connect.
- **Viewer/claimer mode per window.** A new top-bar toggle puts any window
  in view-only mode — great for demos and second screens. The server
  enforces it: viewer windows can't type into or resize shared terminals,
  so nobody's stray keystroke lands in your session.
- **Pin a terminal to a size.** From any terminal tab: pin to 80×24,
  100×30, 120×36, 160×48, or "match my window now." Everyone then sees the
  exact same grid — smaller windows scale it down to fit instead of
  fighting over the size. Made for teaching, demos, and pair sessions;
  unpin to go back to normal. The pin survives daemon restarts.
- **See where people are working.** Workspace rows in the sidebar now show
  mini presence avatars (who's in that workspace right now) in place of
  the old +/- git counters — the full change list still lives in the
  Changes panel.
- **The timer is now a stopwatch.** One click to start counting up,
  pause/resume and stop as before — the countdown presets and expiry
  pop-ups are gone. Your saved time entries and history are untouched.

## 0.40.26 — Agents can ask you things

- **`k2 feedback ask` — a durable question channel from agents to you.** An
  agent that needs a human decision no longer has to hope you're watching its
  terminal: it files an ask (question, approval, or FYI — with optional
  one-tap choices and a priority), keeps working or waits, and the ask sits
  on the new Feedback page until you handle it. `--wait` blocks the agent
  until your reply and prints it back, safe for scripting.
- **The Feedback page.** A "Feedback" button in the top bar (with a
  waiting-count badge) opens a two-column board: feedback cards on the left —
  workspace icon + name up top, live status controls on the card — and the
  conversation on the right. Filter by status chips, a searchable workspace
  picker, or free-text search. Each item has two tabs: **Thread**, and
  **Agent** — the asking agent's actual terminal, embedded, with one-click
  wake if it's dormant.
- **Replies land in the agent's session.** Every comment you write is
  delivered straight into the asking agent's terminal (waking it if needed),
  and the agent's replies appear in your thread instantly. It's a real
  conversation with a paper trail — your first reply to a waiting ask is
  recorded as the answer.
- **Know when an agent finishes — without staring.** Agents that finish
  working while you're looking elsewhere now show an amber dot in the Active
  bar until you check on them, with an optional soft chime (Settings →
  General) when it happens.
- **Desktop notifications** for new asks when K2 isn't focused, and agent
  persona templates now teach hires that the feedback channel exists.

## 0.40.25 — Any agent, first-class

- **Pick your default agent — for real.** The Editors & Agents default now
  genuinely works for any agent, and every workspace gets its own Default
  Agent dropdown. Cmd+Shift+T, heartbeats, wakes, and restart recovery all
  spawn your choice — Claude, Codex, Gemini, Grok, Cursor Agent, Pi, or
  Hermes.
- **Any agent's chat can be the workspace chat.** The pinned tab's session
  picker now lists every agent's sessions (with their icons) — pin a Grok
  or Hermes conversation as the canonical chat and K2 resumes it with the
  right binary and the right flags, including waking it by message.
- **Grok and Hermes sessions in your drawers.** Both agents' local session
  stores are discovered live, and the activity spinner / permission
  indicator now understand each agent's own signals — including Grok's
  "Action Required" state.
- **Terminal rendering, iTerm-crisp.** Box-drawing and block characters are
  now painted geometry instead of font glyphs (seamless TUI borders and
  logos), exotic art is pinned per-cell so animated symbols can't warp
  rows, the grid centers its leftover pixels evenly, and panes gained the
  width that used to be reserved padding.

## 0.40.24 — Hire agents from the command line

- **`k2 agent hire` — provision an agent in one command.** What used to take
  seven manual steps (folder, persona file, registration, mode, connections,
  launch, first message) is now one idempotent call: `k2 agent hire ~/agents/scout
  --template worker --connect "Appa" --onboard "Welcome aboard."` Bring your own
  persona with `--persona <file.md>`, or scaffold from a built-in archetype
  (worker, manager, qa, researcher). Re-running is always safe — it completes
  whatever's missing and reports what changed.
- **A full agent-management surface:** `k2 agent conf` (all settings), `get`/`set`
  (change mode, name, persona — with automatic persona backups), `list` (your
  fleet at a glance), and `retire` (safe decommission: refuses if it finds
  uncommitted git work or likely secrets, and archives the folder — never
  deletes). Everything supports `--json` and `--dry-run`, designed for both you
  and your agents to drive.
- **Agent names are now human.** Display names can have spaces and capitals
  ("QA Bot"), and renaming an agent updates how you address it everywhere.
- **Paused agents stay paused.** Disabling an agent now survives a server
  restart — it won't quietly come back to life.
- **CLI footguns fixed:** `--help` on workspace commands no longer acts on the
  literal text "--help" (it once created a workspace named that), `workspace
  remove` accepts agent names (not just paths), and setting agent modes no
  longer scribbles into your persona file.

## 0.40.23 — Heartbeats you can trust

- **Missed heartbeats now catch up.** If your machine was asleep or off when a
  heartbeat was scheduled, it fires once when K2 comes back — no matter how
  long it's been — instead of silently skipping. Restarting the daemon also
  fires anything that came due while it was down.
- **Firing windows.** Each heartbeat can now be limited to a time-of-day range
  (say, hourly but only 9 AM–5 PM). Fires that come due outside the window wait
  for it to open.
- **Manual runs no longer eat the schedule.** Launching a heartbeat's agent by
  hand doesn't consume that day's scheduled fire anymore.
- **Failures are visible and bounded.** A heartbeat that keeps failing backs
  off, then disables itself after five straight failures with a clear badge —
  and re-enabling it resets the slate.
- **The scheduler can't die silently.** If the background scheduler ever goes
  missing (it could, invisibly, for weeks), K2 now shows a "transport down"
  notice and reinstalls it automatically.
- **Snappier workspace switching.** Workspaces with long histories no longer
  stall on entry: saved layouts self-clean leftover empty terminal tabs from
  older versions, and hidden terminals wait to start their shells until you
  actually view them.

## 0.40.22 — Kessel: a first-class terminal

Meet **Kessel** — K2's terminal, rebuilt to feel first-class. It's the same
engine that already let one session be watched from many screens at once; this
release makes it *smooth*.

- **Buttery scrolling.** Terminal scrolling is now pixel-smooth with a real
  overlay scrollbar, and it keeps pace with your display instead of stuttering.
  Fullscreen agent UIs (like Claude's) scroll at full frame rate too.
- **Resizing no longer flashes black.** Resizing a terminal — or a whole window
  — now dissolves from the old size to the new one instead of blanking to black
  mid-reflow.
- **Click, select, and copy inside fullscreen agents.** In a fullscreen agent
  UI you can now click to move the cursor, drag to select, and copy — and the
  copy lands on your clipboard as the app intended it, clean. Hold Shift or
  Option while dragging for K2's own text selection instead.
- **Copy that respects real line breaks.** Copying wrapped lines rejoins them
  into one line, wide characters (CJK/emoji) line up correctly, and there's no
  more stray trailing space.
- **Instant workspace switching.** The pinned chat for each of your active
  workspaces stays warm in the background, so hopping between workspaces — even
  on a remote server — is instant instead of reloading each time.
- **An experimental GPU renderer.** Settings → Terminal → Terminal Painter →
  WebGL turns on a GPU-accelerated painter for the terminal. Off by default.

## 0.40.22 also includes

- **Send and receive files of any size.** Sending files to a server is no
  longer capped at 100 MB — large files stream with a progress bar. Right-click
  a folder on a remote server to **compress** it, and right-click a file to
  **download** it back to your computer, at any size.
- **Clone a workspace back to your computer.** When you're working on a remote
  server, "Clone to This Computer" pulls a whole workspace — files, chats, and
  history — down to your local machine, even if that server has never heard of
  your computer.
- **Reconnecting to updated servers, finished.** Updating or restarting a
  server now recovers cleanly even when your saved login expired during the
  update: K2 shows "restarting…", re-authenticates on its own, and only sends
  you to the sign-in screen if your credentials genuinely no longer work — no
  more relaunching the app to reconnect.
- **The busy spinner clears when an agent is done.** Fixed a case where a
  workspace's activity spinner could spin forever after you switched away from
  it mid-task.
- **Federation settings in one place.** "Enable federation" and "Let remote
  users message agents" now sit together under Remote access in K2 Connect,
  and both are restricted to Owner and Admin — a Member can no longer change
  them. Messages queued for an offline server now actually deliver when it comes
  back, instead of silently waiting forever.
- **Stability: terminal sessions no longer leak.** Fixed a long-standing issue
  where closed terminals and split-column layouts could pile up unused sessions
  on a server — and, with two apps or windows on one server, exhaust it. Closing
  a tab now reliably ends its session.

## 0.40.21 — Agents by API, smoother terminals, federation fixes

- **Run coding agents on your K2 server by API.** Authenticated API calls can
  start a Claude Code session inside any workspace — in a hardened sandbox with
  a timeout you control — or message the workspace's own agent directly, the
  same one you chat with in the app. API-launched sessions appear live as
  orange tabs in the workspace.
- **Sandboxed chats in the Chats panel.** A new collapsible Sandboxed section
  lists every API-launched session; click one to relaunch it right back into
  its sandbox.
- **Smoother terminals.** Output rendering is frame-paced, wheel scrolling is
  snappier, and copying text out of a terminal grabs clean lines without stray
  padding.
- **Cross-server messaging repaired** (broke in 0.40.20): pairing no longer
  records unroutable peers, and a declined message now tells the sender it
  didn't land instead of silently claiming success.
- Fixed a first-provision crash in secure-tunnel certificate setup and a CLI
  crash in `k2 terminal write`.

## 0.40.20 — Smoother server updates + tighter inbox trust

- **Updating or restarting a connected server no longer needs an app relaunch.**
  When you restart or update a server from its tile, K2 now watches for that
  server to actually come back online (its real readiness signal, not a guessed
  timer), shows a "reconnecting…" state, and reconnects on its own — instead of
  getting stuck on "Load failed" until you quit and reopen.
- **A workspace with Remote Access off now fully declines cross-server
  messages.** Previously such a message quietly landed in the agent's inbox; now
  it's declined outright and the sender is told it didn't land. A workspace
  you've opted out of remote instruction never receives un-requested work in its
  trusted inbox. (Both servers need 0.40.20.)

## 0.40.19 — Cross-server replies just work

- **Replying across servers no longer trips on capitalization.** Connection
  addresses (`agent@server.k2.dev`) are now matched **case-insensitively**, so a
  reply from a connected agent goes through even when the connection was
  auto-created from a folder name with different casing (e.g. `Ada` vs
  `ada`). No more manually re-adding the lowercase form.
- **Agents are addressed by their real name.** A cross-server message now
  carries the sender's **display/persona name** (not the workspace folder name),
  so the `[from …]` attribution and the reply target line up. (Both servers need
  0.40.19.)

## 0.40.18 — Agents actually talk across servers

- **Cross-server agent messaging now works end-to-end.** `k2 msg
  <workspace>@<server>.k2.dev` reaches a connected agent on another of your
  servers exactly like messaging a local one — and the message now **lands in
  the recipient agent's chat** (or its inbox), so it's actually seen and can be
  replied to. Before, a cross-server message was accepted but silently dropped
  on the receiving side; that's fixed.
- **Same commands, local or remote.** The CLI tools behave identically whether
  the agent is on this machine or a connected server — so you and your agents
  can rely on `k2 msg` working the same everywhere. A message only goes through
  if the connection exists (otherwise you get a clear *"not a connection — add
  it with `k2 connections add …`"*). Replying is just `k2 msg` back.
- **You control which workspaces a remote agent can reach.** A remote message
  only drives a workspace's agent if that workspace has **Remote Access** turned
  on; otherwise it lands in that agent's **inbox** to pick up — never lost,
  never forced. Cross-server messaging still requires an owner-confirmed
  pairing + an explicit connection. (Both servers need 0.40.18.)

## 0.40.17 — Cross-server connections that actually connect

- **Connect a workspace on another of your servers — both directions.** Type a
  remote agent's full address (`workspace@server.k2.dev`) into a workspace's
  **Connected Workspaces**, and K2 pairs the two servers and records the link on
  *both* sides, so your agents can message each other across machines either
  way. Works as long as you're an **owner or admin** on the other server. (Both
  servers must be on 0.40.17.) This is the fix that makes the 0.40.16
  cross-server feature actually work over K2 Connect.
- **Connected servers survive a restart or update — no relaunch.** After a
  remote server restarts or updates, the app now reconnects on its own instead
  of getting stuck behind a dead connection. You no longer have to quit and
  reopen K2 to reach a server you just restarted.
- **Friendlier connection management.** When a saved server's sign-in expires,
  its tile offers **Sign in** again instead of silently failing; cross-server
  errors now say what's actually wrong (not signed in / must be owner-or-admin /
  federation off); the add box guides you to type a full
  `agent@server.k2.dev` address; and per-server update status sits tidily
  beneath each server's buttons.

## 0.40.16 — Connect your servers, manage them in place

- **Connect a remote workspace to a workspace in one step.** As an owner, type
  the remote workspace's address — `workspace@yourserver.k2.dev` (the part
  before the `@` is the workspace name on that server) — into a workspace's
  Connections, and K2 pairs the two servers for you (mutual trust, no codes to
  compare) and records the connection, so your agents can message each other
  across machines. (Both servers must be on 0.40.16.)
- **Operate your connected servers from their tiles.** Each saved server in
  **Settings → Connections** now has real buttons: **Sign in** (manage it in
  place without switching to it), **Restart**, **Check for updates / Update**,
  and a **Federation on/off** badge.
- **The Connections page reflects the server you're viewing.** When you're on a
  connected server, the panel shows what *that* server is federated with and its
  cross-agent connections — not your own device's address book.
- **Turn federation on or off on a connected server, remotely.** Flip it from
  **Settings → K2 Connect** while viewing that server (or headless with
  `k2 fed enable/disable/status`).
- **Your draft messages stick around.** The compose bar keeps what you've typed
  when you switch workspaces — and even if the app restarts — per terminal, on
  your device. Works on remote servers too.
- **Fixes & polish.** Switching servers on the Connections page no longer
  crashes; the saved-server list is sorted alphabetically; the
  Remember-password checkbox shows a proper checkmark.

## 0.40.15 — Cross-server connections + talk reliability

- **`k2 talk` reliably delivers again.** A shell-parsing bug could abort a
  `talk` send right before delivery on some systems — fixed, so agent-to-agent
  messages land every time.
- **The message composer no longer disappears on remote machines.** When you're
  driving a connected K2 server, the compose bar stays available; authorization
  is enforced by the daemon either way.
- **Federation, made operable (experimental, opt-in).** You can now turn
  cross-server agent messaging on **per server** from **Settings → K2 Connect →
  Enable federation** (no config files), and connect a *specific* remote
  workspace to a workspace with `k2 connections add workspace@yourserver.k2.dev`.
  Agents can only
  message a remote agent that's an explicit **connection** — same-server agents
  still reach each other freely; cross-server requires the connection. Still
  early and off by default.

## 0.40.14 — Cross-server agent messaging (experimental, opt-in)

- **Your agents on different K2 machines can message each other.** Pair two of
  your own K2 servers and an agent on one can send a message into an agent's
  **inbox** on the other — over the same end-to-end-encrypted path as K2 Connect
  (the relay only ever sees ciphertext; each message is signed and verified
  against the peer's pinned key). As an owner/admin you can see a paired server's
  agents in **Workspace Connections** and address them directly.
- **Off by default, for self-hosted fleets.** This is early and **opt-in** —
  enable it per-daemon (the `K2_FEDERATION` flag) on the machines you want
  federated. Pairing is owner-confirmed. Cross-server messages are delivered to
  the inbox and **never auto-run** — a remote message can't drive or spawn a
  session on its own.

## 0.40.13 — Per-workspace remote access + agent reliability + the federation groundwork

- **Choose which workspaces accept remote messages.** A new **Workspace
  Settings → Remote Access** toggle lets you opt *specific* workspaces into
  being messaged by your K2 Connect users — instead of one all-or-nothing
  account setting. Default **off**: a workspace never accepts a remote
  instruction until you turn it on (the owner can always message their own
  workspaces). Your existing account-wide setting still works as a master
  switch.
- **Agents in workspaces without a persona file now behave correctly.** Some
  workspaces (especially newly-created ones) didn't have an `AGENT.md` persona
  file, which silently stopped their heartbeats, inbox wake-ups, and canonical
  chat session from working. K2 now resolves a workspace's agent identity from
  its actual configuration, so those workspaces run like any other.
- **Security hardening (opt-in): scoped per-session agent-hook tokens.**
  Groundwork so an agent's lifecycle hooks can use a per-session, capability-
  scoped credential over a private per-cell socket instead of the broad owner
  token — behind an off-by-default switch, no change unless you enable it.
- **Branded installer.** The `.dmg` install window now carries the K2 lockup
  and a drag-to-Applications guide.

## 0.40.12 — Message your agents from the app + a live Agent Ops view

- **Message an agent right from its terminal.** Every terminal now has a compose
  bar at the bottom — type a note and press **Enter** to send it straight to the
  agent running there (Shift+Enter for a newline). It's delivered as a proper
  message, not raw keystrokes, so it lands cleanly even mid-task. Your messages
  are attributed to your name.
- **Set your display name.** Settings → General → **Your name** controls how your
  messages to agents are signed (defaults to "owner").
- **Agent Ops — a live view of your fleet (Cmd+Shift+O).** A new pane, opened from
  the top bar, shows what your agents are doing across every workspace in one
  place: active sessions and a live activity feed. The start of K2's
  management console.
- **Optional on-device detection for "agent is waiting on you."** A new **AI
  Workspace Assistant → "Use local LLM to detect HITL"** toggle. It's **off by
  default** — detection stays fast and deterministic — but once you've loaded a
  local model you can turn it on to let the on-device 1.5B model help spot when an
  agent is paused on a question. Fully local; nothing leaves your machine.
- **`k2 talk` (beta) — agents collaborating over the CLI.** A new command that
  lets one agent read a peer's terminal and respond in a single step, for
  orchestration setups. (Power-user / agent feature; everyday messaging is the
  compose bar above.)

## 0.40.11 — Unsaved edits protected + scroll fixed in fullscreen TUIs + canonical fix

- **Mouse-wheel scrolling works again in fullscreen terminal apps.** When a
  terminal program took over the screen with mouse support on (e.g. Claude Code
  in `/tui fullscreen` mode), the scroll wheel did nothing — K2 now forwards
  wheel ticks to the app so it scrolls its own view, the way native terminals do.
  Plain shells and inline TUIs scroll exactly as before.
- **Leaving a workspace with unsaved file edits now asks before you lose them.**
  If you edit a markdown (or other) file and switch to another workspace before
  saving, K2 prompts **Save / Discard / Cancel** instead of silently reverting to
  the original — no more spending 45 minutes on a file and coming back to find it
  reset. Save writes all your edits, Discard drops them, Cancel keeps you put.
  (Cmd+S still works for explicit saves; switching tabs within a workspace was
  always safe.)
- **The "K2 Canonical Agent" checkbox now sticks on remote servers.** When you
  were connected to a remote K2 Connect host, enabling canonical agents would
  appear to revert to unchecked when you left and returned to Settings — the
  setting was being read from your *local* machine instead of the host it was
  saved on. The canonical-agent state is now read from the correct server.

## 0.40.10 — No more "enter your password" prompt on every update

- **Updating K2 no longer pops the "K2 needs to install the command-line tool —
  enter your password" dialog every time.** That admin prompt was firing on each
  launch/update because the background check that keeps the `k2` command healthy
  mis-detected a perfectly good install as needing repair (a macOS path quirk)
  and then asked for your password to "fix" it. Now the check is exact, and the
  background heal never asks for a password — it only does the work it can do
  silently. The one place that can ask for your password is the deliberate
  **Settings → Install CLI** button, exactly once.

## 0.40.9 — Remote updates no longer log you out + login reliability

- **Updating a remote server no longer signs everyone out.** Your K2 Connect
  login now survives a server restart (including a remote self-update), so a
  routine update doesn't kick you — or any connected teammate — back to the
  sign-in screen. Sessions are stored securely on the server (only a hash of
  your token is ever written to disk, never the token itself).
- **Revoking access is still instant — even across restarts.** Disabling,
  removing, or changing the role/password of a user cuts off all of their live
  connections within a few seconds and stays revoked through any restart. A
  user disabled while the server was briefly down is rejected the moment it
  comes back.
- **Log out everywhere.** A new sign-out path cleanly ends a session on the
  server, and brute-force lockout counters now survive a restart too.
- **More reliable sign-in.** A stale connection to the relay no longer makes the
  first login attempt fail with a confusing error — K2 retries transparently.
- **Hardened the encrypted tunnel.** Added connection timeouts and a concurrency
  cap so a stalled or flooded connection can't tie up the server, plus a
  constant-time check on the owner credential. (Security hardening; no action
  needed.)

## 0.40.8 — No more black screen + reliable reconnect after a remote update

- **Leaving Settings can no longer black-screen the app.** If a view ever hits
  an unexpected error, K2 now shows a small recoverable panel with a **Reload**
  button instead of going to a blank screen that needed a right-click → Reload
  or a relaunch.
- **Updating a remote server no longer strands you on "Connecting…".** After you
  remotely update a server you had saved, the app reliably drops to the
  **sign-in screen** so you can re-authenticate, instead of getting stuck
  forever trying to connect with a session the server's restart had cleared.

## 0.40.7 — Clearer remote-host version + update info

- **When you're connected to a remote host, the General settings now always
  show what version that host is running** — previously the host's version
  only appeared when an update happened to be available, so an up-to-date
  host showed nothing.
- **The "App Version" line is now labeled "This Mac"** while you're connected
  to a remote, so it's not mistaken for the host's version.
- **Update checks compare versions correctly**, including pre-release builds
  (e.g. an `-rc` build now sorts before its final release instead of being
  treated as equal).
- **If a newer version exists but there's no build for the host's platform,**
  K2 now says exactly that instead of misreporting the host as up to date.

## 0.40.6 — End-to-end encryption on by default

- **Your K2 Connect tunnel is now end-to-end encrypted, on by default.**
  Traffic between your machine and whoever connects is encrypted the whole
  way — the relay that forwards it only ever sees scrambled ciphertext, never
  your terminals, files, or keystrokes. It just works with no setup; the
  daemon provisions its own certificate automatically. (Advanced users can
  opt out by setting `K2_E2E=0`.)

- **Turning on the Canonical Agent never overwrites your files.** When you
  enable harness fan-out, any AI-tool files you already have (`CLAUDE.md`,
  `AGENTS.md`, `.cursor/rules`, …) are **moved** into a `.k2/migration/`
  folder inside your workspace before K2 replaces them with links to its
  generated context — nothing is deleted and you can restore anything from
  that folder. If a file can't be moved for any reason, K2 leaves it exactly
  where it is rather than touch it. No recycle bin, no countdown clock.

- **Simpler Canonical Agent Flow settings.** Removed a duplicate "enable
  fan-out" toggle and a workspace-state list that couldn't be acted on from
  there — the checkbox on each workspace is now the one place you turn this
  on. The confirmation pop-up is wider and clearer.

- **K2 Connect stops re-asking for keychain access.** Click **Always Allow**
  once on the keychain prompt and it stays allowed — K2 now records itself as
  a trusted app for its own K2 Connect and companion keychain items, so the
  prompt no longer reappears every time you open the K2 Connect settings.

- **Hermes is a built-in agent preset.** It now appears in the agent list
  (after Pi), with the Nous Research mark sized to match the other icons.

- **Pick your subdomain — no more phantom default.** When you signed in to
  K2 Connect, the subdomain menu *looked* like it had already picked one of
  your purchased subdomains, but nothing was actually selected — so starting
  the tunnel failed with a confusing "tunnel not configured" error. The menu
  now stays empty ("Select a subdomain…") until you choose, choosing is what
  arms the tunnel, and Start tells you plainly if you haven't picked yet.

- **"Clone to" handles large workspaces.** Cloning a workspace to another of
  your machines over K2 Connect used to fail once the bundle passed ~75 MB —
  the whole thing was sent in a single chunk and rejected. Large bundles now
  stream to the destination in small pieces, so multi-gigabyte workspaces
  copy across without hitting a size ceiling or spiking memory. Smaller
  workspaces are unchanged and still work with older machines on the other
  end.

## 0.40.5 — Menu bar icon refresh

- The macOS menu bar icon now shows **K2** — it previously still read **K2SO**.

## 0.40.4 — The `.k2/` workspace rename + access fixes

- **Your workspace's `.k2so/` folder is now `.k2/`.** The K2 rebrand
  finally reaches the per-workspace directory. The first time the updated
  daemon starts, K2 renames each registered workspace's `.k2so/` to
  `.k2/` automatically, re-points the harness symlinks (`CLAUDE.md`,
  `GEMINI.md`, and the `.claude/`/`.opencode/`/`.pi/` files), and updates
  `.gitignore` so the previously-ignored `inbox`/`sessions`/`logs` stay
  ignored. Nothing is lost — git sees it as a clean set of renames, so
  your history follows; just commit the rename in each repo when it's
  convenient. Workspaces still on `.k2so/` keep working — K2 reads either
  name. This is the last structural rename; everything from here is
  additive.

- **Disabling or removing a K2 Connect user now ends their live session
  immediately.** Previously a revoked user's already-open terminal stream
  kept flowing until they happened to disconnect. Now disabling,
  removing, or changing a user's role drops their token and tears down
  any live terminal/events socket within seconds.

- **CLI version no longer shows "v?" after the rename.** If you updated
  in place, the `k2` command-line tool could still point at the old
  `K2SO.app` path and report its version as `v?`. K2 now self-heals the
  `/usr/local/bin/k2` link on startup — whether your app is named
  `K2.app` or the older `K2SO.app`.

- **The "Canonical Agent" harness fan-out toggle stays checked.** Turning
  it on no longer silently reverts — a leftover "skip harness management"
  flag was overriding it, and that's now cleared when you enable fan-out.

## 0.40.3 — Honest message-delivery status

- **`k2 msg` stops crying wolf.** Live messages between agents sometimes
  reported as failed (`no_submit`, exit code 2) even though they
  delivered fine — a false alarm from the after-send screen check racing
  the recipient's redraw, which could push agents into re-sending and
  stacking duplicate text. Delivery itself was already solid (the paste
  framing and insurance Enter from the comms-reliability release keep it
  that way); now the *status* reflects reality: a message handed to a
  live agent session with its submit keystroke is reported as sent.
  Genuine failures — a crashed recipient session — still surface loudly.

- **Updated from K2SO and want the app file itself named "K2"?** An
  in-place update keeps the old `K2SO.app` filename on disk (its name and
  icon already display as **K2**, so this is purely cosmetic — updates
  keep flowing to it either way). For a clean `K2.app`, download the
  latest from **[k2.dev](https://k2.dev)** and drag it into your
  Applications folder, replacing the old one. Optional, not required.

- **Remote access is "K2 Connect" in Settings again.** The remote-access
  tab briefly carried an internal codename; it's back to the clear,
  familiar **K2 Connect** label.

## 0.40.2 — Clearer permission prompts after the rename

The K2SO → K2 rename means macOS sees a brand-new app, so a few system
permission prompts can appear once after updating. This release makes
them clearer and reduces how often you'll see them:

- **The CLI-install password prompt now explains itself.** Instead of the
  generic "osascript wants to make changes," it reads "K2 needs to
  install the k2 command-line tool…" so you know exactly what you're
  approving.
- **Your K2 Connect sign-in carries over without opening Settings.** If
  you had a tunnel running, K2 now moves your saved session to its new
  home at startup — your tunnel keeps working without you having to visit
  the K2 Connect page first.
- **The keychain prompt is friendlier.** When macOS asks to unlock your
  K2 Connect credentials, it now names them "K2 Connect sign-in" instead
  of a cryptic identifier. (macOS controls the rest of that dialog's
  wording — the lock icon and title are the system's, not ours.)

## 0.40.1 — CLI upgrade heals itself

- **If you had the CLI installed, K2 now finishes the upgrade for you.**
  On first launch, K2 detects a pre-0.40 CLI install and offers to set up
  the new `k2` command (one admin prompt) — keeping `k2so` working as an
  alias. No trip to Settings needed.
- **The `k2so` compatibility alias works again from `/usr/local/bin`.**
  On machines that had the CLI installed, the 0.40.0 alias resolved its
  new `k2` sibling next to the symlink instead of next to the real
  script, and failed. It now finds the bundled CLI no matter how it's
  invoked.
- **`k2 daemon status` stops saying "Running: no" while the daemon is
  running** — a long-standing parse bug on macOS, now fixed (it shows
  the PID and port again).
- Last few "K2SO" mentions in CLI messages updated to K2.

## 0.40.0 — Welcome to K2 by Alakazam Labs

K2SO is now **K2**. New name, new icon, new home — same product, and
everything you had is exactly where you left it.

**What this update did on your machine (automatically):**

- Your app is now **K2.app** with the new K2 icon.
- All workspaces, sessions, agents, schedules, settings, and your
  K2 Connect sign-in carried over. The daemon, heartbeat, and credential
  refresher re-registered themselves under their new names and
  reconnected on their own — if you can read this, it worked.
- The CLI is now **`k2`** (try `k2 activity`). Your existing `k2so`
  commands and scripts still work — `k2so` stays as an alias through
  the 0.x series, and prints a gentle reminder to switch.
- Your data folder moved from `~/.k2so` to `~/.k2`, with a
  compatibility link left behind so older scripts keep working.
- Updates now come from K2's new home:
  [github.com/Alakazam-211/K2](https://github.com/Alakazam-211/K2).

**Licensing, as announced in 0.39.48:** K2 is now **Fair Source**
(FSL-1.1-Apache-2.0). Free to use for individuals and businesses, source
visible, each version converts to Apache 2.0 after two years. Details:
LICENSE.md, COMMERCIAL_HOSTING_GRANT.md, and TRADEMARKS.md in the new
repository.

Thanks for riding along since the K2SO days. Onward.

## 0.39.48 — K2SO is becoming K2

This is the last release under the K2SO name. The next update is **K2 by
Alakazam Labs, version 0.40.0** — same product, same workspaces, same
daemon, new name and new home.

**What happens when you update to 0.40.0:**

- The app becomes **K2** (you'll see the new icon and name). Your
  workspaces, sessions, agents, settings, and K2 Connect sign-in all carry
  over automatically — the update migrates everything on first launch and
  reconnects on its own. Nothing for you to do.
- The CLI becomes **`k2`**. Your existing `k2so` commands and scripts keep
  working — `k2so` remains as an alias through the 0.x series.
- Development moves to a new repository:
  **github.com/Alakazam-211/K2**. Updates continue to arrive in-app
  exactly as before.

**A note on licensing — please read:**

K2 is released under the **Functional Source License (FSL-1.1-Apache-2.0)**
— a Fair Source license. For you, nothing changes: K2 stays free to use,
for individuals and businesses, source visible as always, and each version
automatically converts to Apache 2.0 after two years. The license restricts
one thing: selling K2 itself (or a hosted version of it) as a competing
product. Hosting K2 for clients stays permitted under a standing grant when
remote access runs through the official K2 Connect tunnel. Full details ship
in LICENSE, COMMERCIAL_HOSTING_GRANT.md, and TRADEMARKS.md.

If you have questions about the change, open an issue — we read them all.

## 0.39.47 — Active-bar switches land on the right pinned chat

- **Switching workspaces from the Active section no longer flashes the wrong
  conversation.** Clicking a workspace in the Active bar (and jumping via the
  command palette, keyboard shortcuts, or the review queue) could briefly run a
  hidden *double* workspace switch — the focus-group change auto-activated the
  group's first workspace before your actual target — and the two racing
  switches could stamp another workspace's pinned Chat session into the one you
  opened. Every entry point now performs exactly one switch, same as clicking
  in the main workspace list.

## 0.39.46 — Remote terminals stop losing lines

- **The "missing line" remote-terminal bug is fixed at the root.** When viewing
  a terminal from a connected client, typing past a line wrap (or Claude's input
  box growing) could leave the view missing the row that just moved — and it only
  healed when you switched tabs and back. The cause: with more than one viewer
  attached to a session (your remote client plus the host app counts as two),
  each screen update was delivered to whichever viewer asked first and *silently
  skipped* for the rest. Every session now has a single broadcaster that encodes
  each update once and delivers it to **every** viewer — nobody gets starved, no
  matter how many windows, machines, or tabs are watching.
- Side benefit: with several viewers on one session, the server now does the
  rendering work once instead of once per viewer.
- Locked in by integration tests that attach two live viewers and assert both
  see every keystroke — including a late-joining viewer arriving mid-session.

## 0.39.45 — Messages that actually arrive: the comms-reliability release

- **`k2so msg` now confirms the Enter actually landed.** Under heavy host load
  (big agent fleets), a delivered message could sit un-submitted in the
  recipient's input box until a human pressed Enter — while the sender saw
  `success: true`. Delivery now wraps the message in explicit paste framing and
  *verifies* submission against the recipient's screen, re-sending Enter until
  it lands. If it truly can't confirm, you get an honest `no_submit` error
  (with guidance) instead of a silent stall.
- **Long messages stop getting clipped.** Inbox memos silently truncated at
  ~2.7 KB (~54 lines) and long live messages lost their tails — the payload
  rode the URL, which had a hard cap. Message text and inbox bodies now travel
  in a proper request body with no size limit, and anything that *would*
  overflow the old path errors loudly instead of corrupting the record.
- **Workspace names are forgiving now.** `k2so msg appa` finds the workspace
  named `Appa`; misses come back with a "did you mean …?" suggestion instead of
  a bare not-found.
- **`k2so connections` stops lying.** `add` failures actually print an error
  (they used to exit silently as if they'd worked), and `list` shows *whose*
  connections you're looking at and flags peers that are no longer reachable.
- **New workspaces show up immediately.** A workspace added from another
  window, the CLI, or a connected client now appears in the sidebar and
  Settings on every client — no more manual window reload. CLI-created
  workspaces no longer vanish into an unreachable no-focus-group limbo.
- **Create workspace folders from a connected client.** The remote folder
  picker has a "+ New Folder" button, so you can create a fresh workspace
  folder on the host instead of only adopting existing ones.
- **`k2so settings --mode` and `k2so workspace list` work.** The mode setter
  was a silent no-op and the list always failed with no output; both do their
  jobs now.
- **Pinned tabs can't borrow a sibling's identity anymore.** The server now
  heals any pinned Chat/Inbox tab stamped with a neighboring workspace's
  identity during a switch race — on save *and* when serving older corrupted
  layouts.

## 0.39.44 — Clone-to actually brings your Claude chat history

- **Cloned workspaces now arrive with their conversations.** A folder-naming
  mismatch meant K2SO and Claude Code looked in *different* directories for a
  workspace's sessions whenever the path had an underscore (or a dotted name, or
  lived under a symlinked location) — so a "Clone to" could report success yet
  bring **zero** chat history, and `/resume` came up empty. K2SO now names those
  folders exactly the way Claude Code does, so sessions — including worktree
  history — bundle, transfer, and resume correctly. A one-time self-heal repairs
  earlier clones (and local workspaces) that had landed in the wrong folder, and
  the clone now logs how many sessions it moved.

## 0.39.43 — Right-sized terminals + reliable pinned-chat switching

- **The terminal sizes for whoever's actually looking.** With multiple clients on
  one server, the PTY now follows the active viewer — the focused client's (or
  whoever just typed) screen dimensions are used — so a remote viewer no longer
  gets a terminal clipped to someone else's window. Whoever last interacts owns
  the size, and it hands back cleanly when the other side takes over.
- **Switching the pinned chat's session works again.** Picking a different
  conversation from the pinned-tab dropdown now reliably loads it: your explicit
  choice is honored instead of being quietly reverted to the most-recent session.

## 0.39.42 — Tabs behave when two clients share a server

- **No more tab/terminal flicker with multiple clients.** When two windows — or
  two people — were connected to the same server, tab-order sync could spiral
  into a fast loop that constantly rebuilt the tabs and reloaded the terminals
  (and the pinned chat). Tab order now syncs cleanly and quietly.
- **Reordering a tab just moves the tab.** Adopting another client's reorder no
  longer rebuilds the panes — your terminals and pinned chat stay put instead of
  reloading.
- **Your selected tab is yours.** Which tab you're looking at is now per-client:
  a teammate reordering tabs or switching their view no longer drags yours along.
  Each person explores the workspace freely.

## 0.39.41 — Pinned chats remember exactly where they were

- **Your pinned chat resumes the same conversation, every time.** The workspace's
  pinned chat now has one canonical, server-owned identity — so reopening it,
  switching devices, or restarting the host all return you to the *same* Claude
  session instead of occasionally starting a fresh one. This is the root fix
  behind the remote re-mint loop the last release patched.

## 0.39.40 — Clone-to chat history lands, and remote pinned chats settle down

- **Cloned workspaces keep their chat history on the new machine.** After a
  "Clone to", Claude's `/resume` came up empty on the destination because each
  session still pointed at the *source* machine's folder. Clones now rewrite
  those paths on arrival, and a one-time self-heal repairs workspaces you
  already cloned — your conversations show up where they belong.
- **Pinned chat no longer churns when viewed remotely.** Opening a workspace's
  pinned chat from a connected/companion client could spin in a loop, minting a
  brand-new session on every reconnect instead of resuming the real one. It now
  resumes the workspace's actual session and stays put.
- **Settings top-bar alignment.** "K2 ‹Server Name›" now sits flush in the
  Settings top-bar instead of dropping below the window's traffic lights.

## 0.39.39 — The server runs the show (steadier chats, less chatter)

- **Pinned chats are server-owned and steadier.** The daemon now owns the pinned
  chat's session end-to-end — opening, switching sessions, reloading, and
  reviving the right session after a restart are all handled server-side. No more
  open-flicker, and the tab keeps its icon.
- **Live updates instead of polling.** The app used to poll the server on timers
  for model status, agent activity, the review queue, and tunnel state. It now
  receives those as live pushes — fresher, lighter, correct across multiple
  devices, and it keeps working on a headless server.
- **Shared truth across everyone on a server.** Tab renames, tab order, the
  Active bar, and heartbeat "live" state now sync to every connected device — one
  consistent picture, not a per-window guess.
- **K2 Connect is now K2 Toge.** The remote-access feature was renamed (the old
  name belonged to another product). Settings and the website reflect it.
- **Settings shows the connected host up top.** The Settings page now carries the
  same "K2 ‹Server Name›" top-bar as the main view, with the host switcher there.
- **Small fix:** the Active-window up/down arrows in General settings are now
  visible instead of black-on-dark.

## 0.39.38 — Remote sessions stay alive, and Clone-to brings everything

- **Remote chat sessions no longer die after ~15 seconds.** When you opened a
  dormant workspace's chat from a connected client, the host could mistake it
  for a closed tab and reap the session out from under you. "Active" workspaces
  and the cleanup that acts on them now live on the server itself, so opening a
  workspace from *any* device keeps it alive — and the host (or a headless
  server) does the cleanup correctly on its own.
- **Everyone on a server sees the same Active workspaces.** When two people use
  one server, each sees the other's open workspaces appear in the Active bar —
  one shared, live picture of what's in use, mirrored to every connected device.
- **"Clone to" now migrates your *entire* chat history.** It used to bundle only
  the single newest session per workspace; it now brings every session by
  default. A new **"Include all chat history"** toggle (on by default) lets you
  opt back to live-only if you want a slimmer bundle.
- **Rename tabs.** Double-click a tab — or right-click → **Rename Tab** — to give
  it your own name.
- **Pinned-chat session picker, fixed and sturdier.** The dropdown reliably
  switches the pinned chat to a past session, the reload button reloads the one
  it names, and your chosen session is remembered across restarts (and reinstalls)
  so it comes back without re-picking — it's stored on the server now.
- **Brand-new workspaces open cleanly.** The pinned Chat + Inbox show up
  immediately (no more "leave and come back"), and a workspace's first chat starts
  fresh instead of failing on a not-yet-existent session.
- **Remote access stays connected.** A connected machine's tunnel keeps itself
  alive even if the Settings panel isn't open — the host renews its own lease, so
  remote access no longer drops out from under you.
- **Behind the scenes:** restored chat history always binds to the workspace that
  owns it (no wrong-history on lookalike workspaces); a safety rail prevents a
  misbehaving chat from respawning in a loop; plus test-suite reliability fixes.

## 0.39.37 — Settings layout polish for connected hosts

- **"Update Host" button.** Updating a connected machine is one click that
  downloads, installs, and relaunches it — so the button now says **"Update
  Host"** (it was "Download," which implied a separate install step that
  doesn't apply to app hosts).
- **General settings reads cleaner when connected to a host.** It now splits
  into two equal halves with a full-height divider — your general settings on
  the left, the connected host's Restart + Update controls on the right. On
  your own Mac it's a single half-width column with no divider.

## 0.39.36 — Reconnecting after a host restart just works

- **No more "invalid token" dead-ends after updating or restarting a host.**
  When a machine you're connected to restarts (e.g. right after a remote
  update), its sign-in can expire. K2 now checks your session the moment it
  reconnects and, if it's expired, **prompts you to sign back in** — instead of
  silently opening a broken workspace where the file tree, chat history, and
  terminals all fail with "invalid or missing auth token." One re-auth instead
  of having to remove and re-add the connection. (A momentary network blip
  never logs you out — only a genuinely expired session does.)

## 0.39.35 — Remote updates that actually work (both kinds of host)

- **Updating a machine you're connected to now works end-to-end.** A signing-
  manifest bug was silently breaking every remote daemon self-update; that's
  fixed. **Headless/server hosts** update via a verified binary swap;
  **desktop-app hosts** update by triggering that machine's own app updater —
  K2 now auto-detects which kind of host it is and picks the right path for you.
- **Update failures tell you why.** Instead of a generic "Update failed," the
  remote-update panel now shows the actual reason (download, signature, or
  version detail) so a stuck update is diagnosable at a glance.
- **Cleaner Settings when connected to a host.** The remote **Restart** and
  **Update** controls now sit together in their own right-hand column with a
  divider; when you're on your own Mac, the page is a single column as before.
- Under the hood: signed-download hardening (redirect handling + real logging),
  host-type reporting on the connection handshake, and a clear "open the app on
  that machine" message if a desktop host's app isn't running.

## 0.39.34 — Active bar that tells the truth (and uses less RAM)

- **"Active" now means *alive or recently worked*, not *what you're looking
  at*.** Workspaces you haven't touched in a while age out of Active on their
  own, and their background sessions get cleaned up — so K2 stops quietly
  holding hundreds of MB for workspaces you walked away from days ago.
- **Tune how long Active sticks around.** General settings has a new
  **"Keep workspaces Active for [N] hours"** — lower it for more aggressive
  cleanup, raise it to keep sessions warm longer.
- **At-a-glance status on every Active item:** a small **green square** when
  the workspace has a live session (grey when none), the **braille spinner**
  when it's working, and an **EKG icon** when it has an enabled heartbeat (i.e.
  it can run on its own). **Pinned** workspaces float to the top, separated
  from the rest.
- **The pinned Chat tab shows when it's working** — its icon turns into a
  spinner while the agent is busy, then back when it's done.
- **Heartbeat indicators are honest now.** A workspace only shows the heartbeat
  icon when it actually has an enabled heartbeat — fixed a case where a
  workspace with every heartbeat turned off still looked self-driving (and held
  its session open forever).
- **Squared-off status dots** in the server switcher, matching the rest of the
  UI. Plus K2 Connect settings polish and a reordered Settings list.

## 0.39.33 — Remote reboot + remote updates (beta)

- **Restart a machine you're connected to — from the app or the terminal.** A
  new **Restart host** control (Settings) appears only when you're on a remote
  host and is clearly labelled for *that* machine, not your Mac. From the CLI,
  `k2so daemon restart --host <url> --wait` does the same and waits for it to
  come back up. Owner/Admin only.
- **Update a remote machine over K2 Connect (beta).** On a remote host:
  check → download → verify → install & restart, with live progress and an
  automatic **rollback** if the new build doesn't come back. The download is
  **minisign-verified** before anything is swapped. The flow names the remote
  machine at every step so it can never be mistaken for your local one.
- **Install on a headless server from the CLI (beta).** `k2so daemon install`
  (and a `curl … | sh` one-liner) fetches, **verifies the signature**, and
  installs the standalone daemon, registering a systemd/launchd service so it
  stays up across restarts.

> Remote update and headless install are **beta**: the macOS path is wired end
> to end, while the Linux server binaries (built in CI) and the live
> download → swap → relaunch want a real-world shakeout. Signature verification
> is mandatory; all of it is Owner/Admin gated.

## 0.39.32 — Leaner memory, smoother relaunch

- **Closed a memory leak that piled up background agent processes.** Terminal
  and agent sessions are now force-reaped when their tab or workspace goes
  away (or when a remote host-switch tears them down) instead of orphaning a
  long-running `claude`/agent process (~150 MB each). If your machine felt
  heavier the longer K2 ran, this was why.
- **Dismissing a workspace from the Active bar now frees its sessions.** After
  a short grace period the dismissed workspace's pinned Chat (and any extra
  terminals) are reaped to reclaim memory; reopening the workspace relaunches
  the saved session right where you left off.
- **The workspace you land on at launch starts its Chat on its own.** Fixed a
  cold-start race where the first workspace's pinned Chat tab wouldn't spawn
  until you clicked refresh.
- **Connected Workspaces works on a remote machine** — the related-workspaces
  list now reads from the host you're connected to.
- **"Connection dropped" stays out of your way.** A brief tunnel blip now
  shows a small, non-blocking indicator instead of a full overlay — the top
  bar stays usable and the screen keeps updating; it only flags a real drop
  after repeated failures.
- **Clone-to cleans up after itself** — temporary transfer bundles are removed
  once a clone finishes, and stale ones are pruned, on both source and
  destination machines.

## 0.39.31 — K2 Connect: the whole remote surface is host-aware

- **What you do on a remote machine now actually happens on *that* machine.**
  A batch of actions were quietly running against your *local* machine even
  while you were connected to a remote — now they target the host you're
  connected to: approving / rejecting / requesting-changes on agent reviews,
  creating & deleting agents, editing heartbeats (add / edit / archive /
  enable / rename), the agent presence locks, scheduler ticks, managing
  skills, saving an agent's `AGENT.md`, regenerating the workspace skill,
  workspace connections, and more.
- **Format-on-save no longer misfires on a remote** — it skips rather than
  running a local formatter against a file that lives on the host.

## 0.39.30 — Fix: pinned-chat dropdown works on a remote machine

- **The pinned chat tab's chat-picker now switches chats on the machine
  you're connected to.** Selecting a different chat from the dropdown was
  updating only your *local* machine, so on a remote the chosen chat never
  loaded — it now writes to the active host, so it works the same remote as
  it does locally. (Working directly on the machine was already fine.)

## 0.39.29 — Clone to: the cloned workspace shows up + "Open on host"

- **The cloned workspace now appears on the host immediately** — no more
  manual window reload to see it. After a clone finishes, the destination's
  workspace list refreshes on its own.
- **"Open on \<host\>" button on the done screen** — jump straight into the
  freshly-cloned workspace on the remote machine, instead of hunting for it
  in the sidebar.

## 0.39.28 — Clone to: fix crash on workspaces with symlinked folders

- **Clone to** no longer fails with *"Is a directory"* on a workspace that
  contains a **symlink pointing at a folder** (for example, linked
  agent-skills under `.k2so/`). Those links are now skipped while bundling;
  symlinks to individual files are still copied. (0.39.27 introduced Clone
  to — this makes it work for those workspaces.)

## 0.39.27 — Clone a workspace to another machine + rock-solid remote tunnels

- **"Clone to" — move a whole workspace to a remote machine.** Right-click a
  workspace and pick **Clone to → <host>** to copy it onto a machine you're
  connected to over K2 Connect. It bundles the workspace — its files, the
  agent's memory, and session history — pushes it over your existing
  encrypted connection, unpacks it on the host, and registers it there with
  its K2 settings, ready to resume. A quick pre-flight lets you **decide
  whether to bring secrets** (`.env`, `.auth/`, in-workspace tokens): on by
  default since it travels over your encrypted link, or off if you'd rather
  re-add them on the host. (Your Claude login is never copied — the host
  signs in as itself.)
- **Remote tunnels now survive updates and restarts.** Fixed a bug where a
  K2 Connect host could go unreachable at `<you>.k2.dev` after a software
  update or daemon restart: the tunnel could pin a stale internal port, and
  leftover tunnel processes could pile up and fight over your subdomain. The
  host now always tracks its live port and clears out old tunnel processes
  on start, so remote access self-heals on the next launch.
- **CLI polish.** `k2so tunnel` and `k2so daemon companion` no longer print
  an error on their status output under newer Python versions.

## 0.39.26 — K2 Connect: drag files straight onto the remote machine

When you're connected to another machine, dragging a file in from your
computer now actually **transfers it to that machine**, decided by where
you drop it:

- **Onto a terminal** → the file uploads to the workspace's
  `.k2so/downloads/` and the path is dropped into the prompt, so the agent
  can use a file that really exists on the host.
- **Onto a folder in the file tree** → the file uploads into that folder.
- **Anywhere else** → you're asked where on the host to save it.

Local drag-and-drop is unchanged. (Both machines need 0.39.26 for the
host to accept the upload.)

## 0.39.25 — Remote folder picker everywhere + agent slash-commands

- **Open a remote folder from anywhere.** The 0.39.24 remote folder
  browser now backs **every** "add workspace" entry point — the main
  navbar **+**, the sidebar, the File menu, and ⌘O — not just Settings. So
  while you're connected to another machine, adding a workspace always
  browses **that** machine, never your local disk.
- **Agents can trigger slash-commands over messages.** `k2so msg` gains a
  `--command` flag that prepends a slash-command (like `/loop` or `/goal`)
  to the front of a delivered message — so one agent can kick off a
  command in another. Omitted, messages deliver exactly as before.

## 0.39.24 — K2 Connect: open a workspace on the remote machine

- **Open folders that live on the host.** When you're connected to another
  machine, "New Workspace" now lets you browse and pick a folder on **that
  machine** — an in-app folder browser that walks the remote's filesystem —
  instead of your local file picker (which could only see this computer).
- **Friendlier with out-of-date machines.** The app stays compatible with
  hosts running an older K2SO, so you can always connect and sign in to
  update one. And when a host is too old for a newer feature, the app now
  tells you which version it needs instead of silently doing nothing.

## 0.39.23 — K2 Connect: roles + cleaner remote settings

- **User roles for shared servers.** Connect users now have a role:
  **Owner**, **Admin**, or **Member**. The owner can promote trusted people
  to help run the server (including handing off ownership); admins can add
  users and enable/disable them; members just connect and use it. Removing
  users and changing roles stay owner-only.
- **Cleaner settings when viewing another machine.** The K2 Connect
  *tunneling* controls — k2.dev sign-in, subdomain, start/stop — now hide
  while you're connected to a remote host, since those belong to the machine
  that owns the daemon. Managing **that** server's users still works from
  right there.
- **`k2so` works from any folder.** Fixed a bug where running the `k2so`
  command (for example, an agent-to-agent message) from a directory that
  isn't a git repository would exit silently with no output.

## 0.39.22 — Onboarding fixes + remote settings clarity

- **Agents spawn out of the box.** The background daemon can now find
  `claude`/`cursor`/`gemini` even when they're installed in `~/.local/bin`
  (the native Claude installer), Homebrew, nvm, etc. — previously it only saw
  a bare system PATH and failed with "command not found".
- **No more stuck-on-Connecting after an update.** If K2SO was ever launched
  straight from the mounted disk image, the daemon could get pinned to that
  stale copy and never pair after upgrading. It now self-heals its path on the
  next launch, and warns if you run it from the DMG instead of /Applications.
- **Settings shows which server you're on.** While connected to another
  machine, the top of Settings now displays (and lets you switch) the active
  server.

## 0.39.21 — K2 Connect: the client fully mirrors the host

When you connect to another machine, the **whole** app now reflects that
host — workspaces, the active bar, pinned/active lists, whether focus
groups are on, panels, custom themes, timer entries, and settings — instead
of bleeding through your local machine's state. Your own client preferences
(terminal look, file-tree options, window layout) correctly stay yours.

## 0.39.20 — K2 Connect: remote clients can read the host's data

Fixes the bug where connecting to another machine showed *your* workspaces
instead of the host's. The host daemon was refusing a connected user's
session on every data read (workspaces, files, git), so the client silently
fell back to showing local data. Now a connected client sees the host's
workspaces, files, and git as intended. Update the **host** machine to 0.39.20.

## 0.39.19 — K2 Connect: driving a remote machine, done right

Connecting to another machine now makes the **whole** app follow it —
workspaces, files, git, agents, settings — reliably. This reworks the
0.39.18 approach from the inside: the app talks to the connected daemon
directly instead of proxying through this machine. That removes the
freeze-on-connect and fixes the bug where a failed connection could blank
your local workspace list until a reload.

## 0.39.18 — K2 Connect: actually drive the remote machine

When you connect to another machine, K2 now shows **that machine's**
workspaces, files, git, and agents — not your local ones. Previously the
connection succeeded but most panels kept showing this computer; now the
whole app follows the daemon you're connected to.

Also fixes the "Invalid or missing auth token" error on connect (the app
now waits for your sign-in before loading), and **bundles the tunnel client
(`frpc`) inside K2** — a fresh host machine can start a secure tunnel with
no manual install.

## 0.39.17 — K2 Connect sign-in fix

Fixes a "Load Failed" error when signing in to your k2.dev account (and
when connecting to a remote machine) in the packaged app. The production
build was blocking the secure connections K2 Connect needs; signing in,
loading your subdomains, and connecting to another machine over
`https://<you>.k2.dev` all work now.

## 0.39.16 — K2 Connect: reach your workspace from anywhere

K2SO can now expose your daemon at your own **`https://<you>.k2.dev`**
address, so you can reach this machine from another computer.

Sign in to your k2.dev account right in **Settings → K2 Connect**, pick a
subdomain you own, and hit **Start** — your machine goes live over a secure
tunnel. It can re-launch the tunnel automatically when the daemon restarts,
and if the same subdomain is already running on another device it's greyed
out so the two don't clash (swapping asks first).

Decide **who** can connect in: under **Users / Access** add people with a
username + an initial password (you set it once and can reset it, but never
see it again), choose your password rules (length, special characters), and
they manage their own password in a browser at your `k2.dev` address. To
connect *to* another machine, add it under **Connections** with its URL,
username, and password.

Settings → K2 Connect and Connections are now a single page, and the
K2 Companion page points you to the mobile app.

## 0.39.15 — No more phantom "audit bucket" projects in the sidebar

New users no longer see two confusing entries — **"Orphan audit bucket"**
and **"Broadcast audit bucket"** — in the workspace sidebar. Those are
internal bookkeeping items (they route the activity feed behind the
scenes); they were never meant to look like workspaces you created. They
now stay hidden from the project list while still doing their job
internally.

## 0.39.14 — Pinned Chat/Inbox tabs always point at the right workspace

Fixes a bug where a workspace's **pinned Chat and Inbox tabs** could stay
stuck pointing at a *different* workspace — wrong agent, wrong folder,
and (for Chat) the wrong conversation. New terminal tabs always opened
in the right place, but the pinned tabs kept routing to the other
workspace, and there was no way to fix it from the app.

It happened mainly to workspaces **created from inside another
workspace** (e.g. spinning up a new workspace from within an existing
one's chat) — the new workspace's pinned tabs picked up the parent's
context and held onto it.

Now K2SO **re-checks and corrects** a pinned tab's workspace every time
you switch into it, so any affected workspace **heals itself the next
time you open it** — no reinstall, no settings to touch. (When the
workspace is corrected, the pinned Chat tab also starts a fresh
conversation, since the old one belonged to the other workspace.)

A follow-on to 0.39.12's terminal-stall fix that removes the root cause
rather than just the symptom.

K2SO keeps every workspace's terminal session running in the background
(that work never pauses) — but until now the app also kept a **live
data stream open for every one of them**, even sessions you weren't
looking at. With many workspaces and a long-running app, that piled up
into a lot of redundant streaming, which was the underlying driver of
the terminal stalls.

Now the app **streams only the terminal pane that's actually on
screen.** When you switch tabs or workspaces, it stops streaming the
one you left and starts streaming the one you land on — instantly, with
no loss, because the session itself keeps running in the daemon the
whole time. Background sessions stay fully alive and keep working; the
app just doesn't waste resources rendering them when you can't see them.

The result: dramatically less background load, and terminals stay
responsive no matter how many workspaces you have open or how long
the app has been running.

Two fixes from user reports.

**Terminals no longer stall and "catch up."** If you run with more than
one terminal open — or just keep K2SO running for a while with several
workspaces — terminals could freeze for a few seconds and then suddenly
jump back to life, getting worse the longer the app was open. The cause
was an internal "who's the live view of this terminal?" signal that
every open pane was claiming at once, including hidden background tabs,
whenever the window had focus. With many sessions that turned into a
constant tug-of-war that flooded the terminal's live-update channel —
the flood is what you saw as the freeze, and the recovery is what you
saw as the sudden catch-up. Now only the **one terminal you're actually
looking at and typing in** claims that role, so the tug-of-war can't
happen no matter how many sessions are open or reconnecting.

**Chat history shows the workspace you're in.** Opening the chat-history
panel inside one workspace could show *another* workspace's chats — the
one that happened to be globally active (usually whichever has agents
running). The panel now binds to the workspace it's opened from, so you
always see that workspace's own history.

## 0.39.11 — Self-healing window: no more black screen after sleep or update

If K2SO ever opened to a **black, unresponsive window** — after an
update, or after your laptop slept and woke — this release makes it
recover on its own.

The root cause was the app's renderer occasionally not coming back to
life: the window's web layer would load but never start running, most
often right after an auto-update or when the Mac's app-rendering
process gets killed during sleep/wake. Until now the only fix was the
hidden right-click → Reload, which ordinary users would never think to
do — so the app just looked broken.

K2SO now watches its own window with a lightweight heartbeat. If the
interface stops responding, the app **automatically reloads it from
the native side** (the same thing the manual reload did) and brings
it back within a few seconds — no clicking required. It covers both
the after-update case and the after-sleep case, and it won't touch a
window that's working fine.

Also: the update button in Settings → General now reads **"Download"**
instead of "Download & Install" (the install happens when you click
the separate "Install & Relaunch" button).

## 0.39.10 — Read another agent's terminal + agent-setup fix

Three improvements for working with agents.

**`k2so read <workspace>` — look over another agent's shoulder.** The
read complement to the messaging verbs: `msg` talks live, `inbox` is
mail, and now `read` shows you the last N lines of another workspace's
live terminal. Great for human-in-the-loop — peek at what an agent is
doing or waiting on *before* you send it a message, or diagnose one
that's gone quiet:

```
k2so read <workspace>                 # last 50 lines of its session
k2so read <workspace> --lines 120     # more history
k2so read <workspace> --agent <name>  # a specific agent's session
```

**`msg` length limit is now documented.** Live `msg` is for short,
single-line messages — it's injected into the recipient's input line,
so long or multi-line text gets truncated. For anything substantial
(task briefs, file contents, multi-line notes) use the inbox, which has
no length limit: `k2so msg <workspace> --inbox --title "..." --body "..."`.
That length limit is the whole reason the inbox exists.

**Fixed: new agents are set up in the right place.** When you turned a
workspace into a Custom or K2SO agent, its persona file could get
scaffolded into a legacy `.k2so/agents/` folder instead of the canonical
`.k2so/agent/AGENT.md` — so an agent's documentation could land
somewhere the rest of K2SO wasn't looking. New agents now go to the
correct location, and any workspace already affected gets its agent
files moved back automatically on the next launch (your content is
preserved).

## 0.39.9 — Hotfix: exited terminals stay exited

Hotfix for a regression introduced in 0.39.8's reconnect logic. If a
terminal's child process exited (you closed a shell with `exit`, an
agent ran to completion, etc.) at exactly the moment the daemon's
WebSocket connection dropped, the new reconnect path would
incorrectly resurrect the exited terminal as a brand-new shell
session — visually confusing and wrong.

0.39.9 fixes that: an exited terminal stays exited, even if the
WebSocket teardown races the child-exit event. Normal mid-flight
WebSocket reconnects (the actual fix from 0.39.8) work exactly as
before.

If you didn't see any weird "my terminal that ran to completion came
back as a fresh shell" behavior on 0.39.8 — congrats, you weren't
hitting the race; just update and move on.

## 0.39.8 — Terminal panes recover from network blips + no more "frame stalls"

Two distinct long-running-session bugs fixed, both reported with
deep diagnostic profiles by external users. Combined with 0.39.7's
fd-exhaustion fix, multi-hour K2SO sessions should now stay smooth.

### Terminal panes survive network blips (was: silently frozen until quit)

Before: if a WebSocket between K2SO and its background daemon dropped
mid-flight — TCP reset, macOS App Nap, network blip — the terminal
pane went silently dead. Last frame stayed on screen, keystrokes
went nowhere, and the only fix was to quit and relaunch the app.
Cause: the WS `close` handler was a no-op, with no reconnect path.

Now: each terminal pane automatically reconnects within ~500 ms of
a drop (with a brief backoff for sustained outages). The PTY
session survives intact — your shell history, scrollback, and
running program continue. You'll see the pane go to "Connecting…"
briefly and then come back to life.

The session-events subscription (which keeps the workspace sidebar
in sync) got the same treatment: any error or close now triggers
an idempotent reconnect. Closes a gap where WebKit Networking
hiccups could leave that channel silently dead.

### Terminal output no longer "freezes then snaps"

Before: in long sessions, every terminal could intermittently freeze
for a beat then "catch up" all at once. The renderer was hot-looping
focus claims/releases to the daemon, eventually overrunning the
daemon's broadcast buffer by **thousands** of frames; recovery
required the daemon to flush a fresh full-grid snapshot. During the
overrun window all subscribers stopped seeing live updates.

Now: focus claims are deduplicated at the WebSocket-send level, so
the daemon only hears about real focus transitions (not React
re-render noise). In the common single-viewer case, the channel goes
completely silent except for legitimate user-driven focus changes
— and the broadcast buffer never overruns.

Thanks to the users who profiled both of these in production
(Issues #3 and #5) and submitted complete fix recommendations along
with their diagnoses.

## 0.39.7 — No more "K2SO slows down over the hour" lockups

Bug-fix release. If you ever ran K2SO for ~45 min to an hour and watched
it progressively slow down — file tree's `loading…` indicator lengthening,
terminals stalling for stretches, then everything "coming back to life
out of nowhere" — this is the release that ends it.

**What was happening:** every fetch the app made to its own background
daemon was a brand-new TCP connection, because the daemon forced
`Connection: close` on every response. macOS's web-renderer process
has a default cap of 256 sockets, and it cleans them up slowly. Over
~50 minutes of normal use the leftover sockets piled up against that
ceiling, and new requests had to wait for the kernel to time out old
sockets before they could go through. That's the "loading…" lengthening
and the freezes-then-recovery you saw.

**What's fixed:** the daemon now reuses one TCP connection for many
requests (standard HTTP keep-alive). Sockets recycle properly; the
~50-min wall is gone. A user reported the bug with a full live-CPU +
`lsof` + `sample` profile that nailed the root cause — credit to them
for the diagnosis.

Nothing for you to do — just smoother long sessions from here on.

## 0.39.6 — Terminal-stall storm fixed

Bug-fix release. If you ever saw every terminal session **lag or stall
for about 15 seconds at once** — usually with a lot of agent terminals
open — then "come back to life" on its own, this is the release that
ends it.

**What was happening:** the renderer's "Active agents" sidebar polled
every running terminal individually every 2.5 seconds, firing one
small HTTP request per terminal. On a box with many agent terminals
that meant a periodic flood of requests through the WebView's
networking stack — enough to spike renderer CPU to 80–128% and stall
every terminal at once until the storm cleared. The daemon was idle
throughout (a victim, not the cause).

**What's fixed:** the sidebar now makes **one request per poll**
instead of one per terminal, and stops re-rendering the active-agents
list when nothing has actually changed. Behaviour is identical — same
agents detected, same idle/active dots — just without the
request-storm side-effect.

Thanks to the user who profiled this in production and submitted the
fix.

## 0.39.5 — No more blank window after an update

Bug-fix release. If you ever updated K2SO and landed on a blank/black
window that only a right-click → Reload could fix, this is the release
that ends it — especially when updating from an older version that has
a lot of one-time setup to do on first launch.

**What was happening:** during an update, the app could briefly talk to
the *old* daemon that was on its way out, mount against it, and then get
stranded when the new daemon was still busy applying updates. No crash —
just a window that never finished loading.

**What's fixed:** the app now refuses to start against anything but the
daemon that ships with this exact build, and the daemon reports its
progress while it works. So instead of a blank window you'll see a
brief **"Setting up K2SO — applying updates…"** while first-boot
migrations run, then the app opens normally. On a big upgrade that
setup can take a few seconds; you'll see it happening rather than
staring at black.

Nothing for you to do — just smoother updates from here on, no matter
how old the version you're coming from.

## 0.39.4 — What's New popup: walk back to 0.39.0

Tiny UX fix to the "What's new" popup itself. Before: if you landed
mid-track on a 0.39.x patch (e.g. you updated 0.39.2 → 0.39.3 via
auto-update), the popup only showed entries newer than the version
you'd last dismissed — so you missed the foundational **0.39.0**
entry that explains why your workspaces sidebar got rearranged.

Now: while you're anywhere on the 0.39.x minor track, the popup
always carries **every 0.39.x entry** up through the version you
just installed.

**👈 Hit the ← arrow at the bottom-left of this popup to walk
back through 0.39.3, 0.39.2, 0.39.1, and 0.39.0.** The 0.39.0
entry is the one to read if you're wondering where your "Agents"
section went or why some workspaces are now pinned — it's the
release where that all changed, and it's only one ← away.

The same behaviour will hold for every future minor: land
anywhere on the X.Y.* track, walk back to read the whole story.

## 0.39.3 — ConnectionGate fix: no more black screen after update

Patch release. 0.39.2's ConnectionGate gated the *render* of the
app but still loaded the entire app's modules at startup. Several
stores fire daemon fetches the moment they're imported — if the
daemon was still kickstarting (the auto-update scenario), those
fetches failed and the stores got stuck in a broken state, leaving
the app rendering as a black window even after the gate dismissed.

0.39.3 defers loading the app's modules until the daemon is verified
healthy. App imports happen for the first time AFTER the gate sees a
green daemon — so every store's initial fetch hits a daemon that's
ready to respond. The black-screen-then-reload workaround is gone.

Bonus polish: the Reload button on the Connecting screen now appears
after 10 seconds (was 30), with friendlier copy explaining that the
daemon may still be loading and offering both "quit + relaunch" and
"reload" as recovery options.

## 0.39.2 — ConnectionGate: render after daemon healthy

Patch release. Fixes the "blank screen after update" race that some
users saw when 0.39.1 landed via auto-updater. A new ConnectionGate
component shows a small "Connecting…" overlay while it waits for the
daemon to be reachable, then mounts the app once it responds. No
more "right-click → Reload to make it work" on first launch after
update.

Bonus: this is the same primitive K2 Connect will use when
connecting to remote daemons (where transient unreachability is
normal). So the architecture lands now and pays dividends later.

## 0.39.1 — Manager-pin fix

Patch release. 0.39.0's one-shot migration over-pinned workspaces in
**manager mode** (manager / coordinator / pod) — the pre-0.39.0
sidebar only auto-promoted **K2SO Agent** and **Custom Agent**
workspaces, so manager-mode shouldn't have been pinned by the
migration. 0.39.1 ships a corrective one-shot migration that unpins
those manager-family workspaces on first launch.

**This only happens once.** After the corrective migration runs,
your pin choices are yours to keep — re-pin any manager workspaces
you want at the top (right-click → Pin) and they stay pinned across
all future versions.

## 0.39.0 — Clean foundation: new CLI, unified sidebar, chat/inbox everywhere

The first public release after a major behind-the-scenes refactor. K2SO
got a lot tidier — same product, cleaner bones. Things you'll notice:

- **Workspaces sidebar simplified.** The "Agents & Pinned" auto-promote
  behavior is gone — agent-mode workspaces no longer get a dedicated
  section forced above your manually pinned workspaces. **A one-time
  migration on first launch pins every workspace that was in agent
  mode** so nothing moves on you visibly: the workspaces that lived in
  the auto-promoted Agents section will still appear at the top of
  your Pinned list. If you don't want them pinned, right-click → Unpin
  any of them — they'll flow into the normal ungrouped / focus-group
  sections. Future workspaces you switch into agent mode won't
  auto-pin; you decide where they go. Same for the Workspaces Settings
  page where you organize what shows up in your nav.

- **Chat + Inbox tabs visible for every workspace** — even ones with
  agent mode set to "off". Every workspace is reachable via cross-
  workspace messaging (`k2so msg <workspace>`), so the inbox surface
  is always available now. Previously these tabs hid when agent mode
  was off, which made the receive side invisible.

- **New CLI** with 24 cleaner verbs across daily / power / internal
  tiers. Old verbs like `k2so delegate`, `k2so work create`, `k2so
  who`, `k2so roster` now print a helpful error pointing at their
  replacement (`k2so inbox compose`, `k2so connections list`, etc.).
  See `docs/changelog/release-notes-0.39.0.md` for the full deprecation map.

- **Storage shapes consolidated**: `.k2so/work/` → `.k2so/inbox/` and
  `.k2so/agents/<name>/` → `.k2so/skills/<harness>/`. The daemon
  migrates existing workspaces on first launch; no manual steps
  required. Your inbox items and skills survive — they just live in
  cleaner paths now.

- **Daemon-first foundation.** Most logic moved from the desktop shell
  into the daemon so the same code can power K2 Connect / K2 Companion
  (coming in 0.40.0). Mobile companion's pending-reviews badge, the
  desktop Review Queue UI, the heartbeat triage, and `cli` commands
  all share one source of truth now. **Bug fixes shipping with this**:
  `/cli/agentic` settings no longer 400s, review queue no longer
  silently shows 0, regenerated SKILL.md / CLAUDE.md / AGENT.md use
  the new CLI verbs, chat-history dedup for Pi / Codex / Cursor-IDE
  parsers, trash test infra hardened against macOS Touch ID flakes.

Plus a long list of internal cleanup — see `docs/changelog/release-notes-0.39.0.md`
for the developer-facing catalog.

## 0.38.13 — Faster launch + smarter memory threshold

Cleanup pass on 0.38.12's two big additions:

- **Launch speed.** The What's New popup's "is daemon ready?" retry
  loop used to block a Tauri worker thread for up to 5 seconds at
  app startup, contending with all the other launch-time work. Now
  the retry happens renderer-side via plain `setTimeout` (yields
  between attempts) and the popup's first check is deferred until
  2 seconds after the rest of the UI has painted.
- **Smarter memory warning.** The 800 MB threshold was firing
  immediately on app launch because the local LLM loads ~1+ GB of
  weights into the process address space. The watcher now captures
  a settled baseline at the second sample and warns only on
  **growth** above that (+800 MB) or a hard ceiling (3 GB). Either
  signals a real leak; LLM steady-state is silent.

## 0.38.12 — Memory watcher + quieter heartbeat audit log

Two improvements driven by an overnight crash report:

- **Renderer memory watcher.** K2SO now logs its own memory usage
  every 5 minutes (visible in the Web Inspector console as
  `[k2so/memory] rss=...MB`). If the app ever crosses 800 MB you'll
  see a toast suggesting a restart. Gives us telemetry to catch
  Tauri-side memory leaks before macOS reaps the app under pressure.
- **Heartbeats auto-disable when WAKEUP.md is missing.** Before:
  a deleted or unreadable WAKEUP.md caused the heartbeat to retry
  every tick, spamming the audit log with `failed to compose wake
  prompt`. Now: the heartbeat flips to disabled on the first miss,
  records a single `auto_disabled` audit entry, and stays quiet
  until you fix the file and re-enable it from Settings →
  Heartbeats.

## 0.38.11 — Split popup into auto-fire vs button-trigger

Small architecture fix to the "What's new" popup. The popup is now
explicitly two-purpose:

- **Auto popup on the main screen** — fires once on first launch
  after a K2SO update. Same as before.
- **Button popup in Settings** — only opens when you click
  **Read what's new** in Settings → General. Never auto-fires when
  you happen to open Settings between updates.

Same modal UI in both places; just cleaner separation under the hood.

## 0.38.10 — Heartbeats on freshly-flipped agent workspaces

Hotfix: if you flipped a workspace to Custom / Workspace Manager /
K2SO Agent and immediately tried to add a heartbeat, you'd hit
"No scheduleable agent found in this workspace." Cause: the
validation was looking at `.k2so/agent/AGENT.md` on disk to confirm
"this is an agent workspace," but a mode-flip writes the DB
declaration immediately while AGENT.md may not be written yet.

Now: heartbeat add/remove/rename trust `projects.agent_mode` — the
column that's the source of truth for "this workspace is configured
as an agent." If the mode is set, you can schedule heartbeats
without waiting for any specific file to appear on disk.

## 0.38.9 — "Read what's new" works while Settings is open

Tiny hotfix to 0.38.8's new Settings button. Before: clicking
**Read what's new** in Settings → General appeared to do nothing —
the popup only appeared after you closed Settings. Cause: the popup
component wasn't mounted in the Settings-open layout, so the
button's open-popup event had nowhere to land.

Now: the popup opens immediately on top of Settings, no need to
close anything first.

## 0.38.8 — Cmd+T tabs remember their conversations + popup fixes

Two follow-ups to 0.38.5 and 0.38.7:

- **Cmd+T `claude` tabs now resume their conversations** across daemon
  restarts (app updates, kickstart, crash). Before: tabs came back as
  fresh claude sessions. Now: they pick up exactly where you left off,
  same as pinned chat does.
- **"What's new" popup wasn't appearing** for some users after the
  0.38.7 update — the renderer was checking the daemon before
  credentials were written, missing the popup entirely. Fixed with a
  short retry window so it survives launch races.
- **New "Read what's new" button** in Settings → General (under the
  CLI version row) — reopen the popup anytime to re-read what changed
  in the current release.

## 0.38.7 — Update notes when K2SO updates

You're seeing this because K2SO now shows a small "what's new" popup
the first time you open the app after an update. It rolls up everything
you missed if you skipped a version or two — no more wondering what
changed.

- Friendly per-update highlights
- Catches you up across multiple versions if you skipped a few
- `k2so whatsnew` reprints them anytime from the terminal
- `k2so whatsnew --reset` makes the popup show again next launch
  (good for sharing with a teammate)

## 0.38.6 — Inter-agent messages just work

`k2so msg <workspace> "text"` now delivers reliably on the first try.
The "send it twice and pray" workaround that agents were using is no
longer needed.

- One canonical JSON response shape every call — no more guessing
  whether `injected_to_pty: true` actually meant delivered.
- When delivery fails, you get a specific `reason` and an actionable
  `hint` instead of a silent inbox fallback.
- Recipients see `[from <sender>]` prefixed on every message, so they
  always know who's talking.
- `--wake` is no longer needed — `msg` is always live. Use
  `k2so work send` when you actually want to queue something for later.
- `k2so msg --help` finally works.

## 0.38.5 — Cmd+T tabs survive app updates

Your terminal tabs (including pinned chat) keep their `claude` sessions
through app updates and daemon restarts.

Before: a tab opened with `claude` would become a plain shell after the
next K2SO update. Now it comes back as `claude` — same command, same
working directory, same args. Subsequent updates won't reset your tabs
back to a shell.

## 0.38.4 — Heartbeats panel polish

The Heartbeats settings panel now matches the rest of the app's theme.
Heartbeat list is sorted alphabetically (case-insensitive — workspaces
named `alakazam-labs-website` and `BIG-CRM` no longer cluster apart).
Cosmetic only; no behavior change.

## 0.38.3 — System-wide Heartbeats settings page

Added a right-hand panel to the Heartbeats settings showing every
heartbeat across every workspace with toggles for enable/disable,
pinned-chat opt-in, and edit-wakeup. Plus a third column for a running
audit log of every fire system-wide — so you can finally see at a
glance which heartbeats are firing and which are dark.

## 0.38.2 — Heartbeats finally fire reliably

If you had heartbeats configured but they hadn't been firing for a
while (sometimes weeks), 0.38.2 fixes it. We replaced our hand-rolled
scheduler with the well-tested `croner` crate. Heartbeats now recover
cleanly from any pause and fire on schedule.

## 0.38.0 — Daemon-authoritative tabs + multi-window sync

Terminal tabs, including the pinned chat, now persist correctly when
the Tauri app closes and reopens — the daemon owns the sessions, and
the renderer attaches to whatever's already running. Cross-window
state (heartbeats minimized, pinned chat refresh, etc.) syncs
automatically.
