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
