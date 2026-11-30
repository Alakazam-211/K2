/**
 * The brand's terms on a sign-in form, above the password field: "By
 * signing in, you agree to <company>'s Terms and Privacy Policy", each
 * word a link to the brand's page (`links.terms`, `links.privacy`), in a
 * new tab. A brand with one link shows that one; a brand with neither
 * (ours) shows nothing. The daemon's bundled App sign-in page says the
 * same (crates/k2-daemon/src/skin_gateway/sign_in_terms.rs).
 */
import { COMPANY_NAME, PRIVACY_URL, TERMS_URL } from '@/lib/brand'

export interface SignInTermsProps {
  company?: string
  /** "" or null: none. */
  terms?: string | null
  /** "" or null: none. */
  privacy?: string | null
}

const linkCls = 'text-[var(--color-accent-text)] hover:underline'

export function SignInTerms({ company = COMPANY_NAME, terms = TERMS_URL, privacy = PRIVACY_URL }: SignInTermsProps): React.JSX.Element | null {
  if (!terms && !privacy) return null
  const termsLink = terms ? (
    <a href={terms} target="_blank" rel="noopener" className={linkCls}>
      Terms
    </a>
  ) : null
  const privacyLink = privacy ? (
    <a href={privacy} target="_blank" rel="noopener" className={linkCls}>
      Privacy Policy
    </a>
  ) : null
  return (
    <p className="text-[12px] text-[var(--color-text-muted)]" data-testid="sign-in-terms">
      By signing in, you agree to {company}'s {termsLink}
      {termsLink && privacyLink ? ' and ' : null}
      {privacyLink}
    </p>
  )
}
