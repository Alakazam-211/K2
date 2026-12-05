// Which typed password a person confirm asks for, when the server offers no
// check of this computer's own (Touch ID, Windows Hello).
//
// 0.47.0 (Rosson 12-05): a confirm takes the person's own sign-in
// password: a login's own (`connect-password`), or for the owner token an
// owner login's (`owner-login-password`). The vault password is for the
// vault itself; a confirm asks for it only on a server that offers nothing
// else (an older server, or one with no owner login).

import { CLI_NAME } from '@/lib/brand'

/** The typed-password methods, the person's own sign-in first. */
export const PASSWORD_METHODS = ['connect-password', 'owner-login-password', 'vault-password'] as const

/** The password method to ask for from the daemon's `methods`, or
 *  undefined when it offers none. */
export function passwordMethodOf(methods: readonly string[]): string | undefined {
  return PASSWORD_METHODS.find((m) => methods.includes(m))
}

/** What to do when a server offers no way at all to confirm it's you (no
 *  Touch ID or Windows Hello, no owner login): sign in with your own login,
 *  or make an owner login on the server. Never "set a vault password". */
export const NO_CONFIRM_YET = `This server has no way to confirm it’s you yet. Sign in with your own login (its password confirms), or make an owner login from a terminal on the server: ${CLI_NAME} users add <your-name> --role owner --keep-password.`
