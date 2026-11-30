/**
 * Names that copy uses for the service behind a server's address, made
 * from the brand file's values (lib/brand, lib/hosts), so a partner build
 * never shows ours. In brand k2 each is the word the copy spelled before
 * (k2.dev, Kessel), so its screens read the same.
 */
import { PRODUCT_NAME, PUBLIC_SITE, SERVER_AGENT_NAME } from './brand'
import { TERMINAL_ENGINE_NAME as ENGINE } from './brand.generated'
import { BRAND_IS_OURS, ZONE } from './hosts'

/** The account people sign in to for an address, as copy names it ("your
 *  k2.dev account", "Sign in to k2.dev"): our zone in our brands, the
 *  product's name in a brand that isn't ours ("your Globex Desk
 *  account"). */
export const ACCOUNT_NAME: string = BRAND_IS_OURS ? ZONE : PRODUCT_NAME

/** Where a person goes for an address or a plan ("get one at k2.dev"): our
 *  zone in our brands, the host of the brand's public site otherwise. */
export const ACCOUNT_SITE: string = BRAND_IS_OURS ? ZONE : new URL(PUBLIC_SITE).host

/** {@link ACCOUNT_SITE} as a link: `https://<our zone>` in our brands, the
 *  brand's public site otherwise. */
export const ACCOUNT_SITE_URL: string = BRAND_IS_OURS ? `https://${ZONE}` : PUBLIC_SITE

/** The lead agent a server sets up first (agent.server_name): Kessel in
 *  our brands. */
export const LEAD_AGENT_NAME: string = SERVER_AGENT_NAME

/** The terminal engine's name in its own messages: Kessel (our crate
 *  family's name) in our brands, plain "Terminal" otherwise (written into
 *  brand.generated.ts, so a partner bundle never holds ours). */
export const TERMINAL_ENGINE_NAME: string = ENGINE
