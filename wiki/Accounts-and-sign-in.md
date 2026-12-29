The account you make at first setup is the admin. To add people, invite them from Server → Users → Invite: nothing needs to be set up first, and you can copy the link and send it yourself. This page covers open sign-up, two-step sign-in and email.

## Anyone can create an account

`auth.open_signup`: default off.

With it on, the sign-in page shows "Create account" to everyone who can reach the server. Only turn it on if that's what you want: on a server reachable from the internet it means anyone. Accounts made this way get the default role. They see no library until you give them access, unless `auth.signup_all_libraries` is on: then they see the default role's libraries.

To let specific people in, send an invite link instead (Server → Users → Invite): it works whatever this setting is, says which role the new account gets and which libraries it sees, and can be emailed.

With `auth.verify_email` on, new accounts must open a link sent to their email address before they can sign in. Their address then counts as confirmed, so password reset links can go there.

`auth.password_reset` puts "Forgot password?" on the sign-in page. Whatever it is, someone who manages users can send an account the reset email from Server → Users (Edit → Send reset email), as long as [email](#email) and the [public address](Network-and-remote-access#public-address) are set up and the account has a confirmed address.

## Require two-step sign-in

`auth.require_mfa`: `off` (default), `admins` or `everyone`. `admins` covers everyone whose role manages a part of the server: the built-in Admin role and every role with at least one permission (users, libraries or plugins) or settings area.

Two-step sign-in asks for more than a password: a code from an authenticator app (with single-use recovery codes for a lost phone), or a passkey. Everyone can turn it on for themselves under My settings → Security. When it's required, people who haven't set it up are asked to right after signing in, and can't use anything else until they have. That includes you: set it up for yourself before requiring it of admins.

If someone loses their phone and their recovery codes, someone who manages users can reset their two-step sign-in from Server → Users; they then sign in with their password alone.

Passkeys only work on the address they were added on, and browsers allow them only over HTTPS (or on `localhost`).

## Email

`email.smtp_host`, `email.smtp_port`, `email.smtp_security`, `email.smtp_username`, `email.smtp_password`, `email.from_address`: default empty (no email).

TruckBed sends email for password resets, address confirmations and invitations through your mail provider's SMTP server. Typical settings: port 587 with STARTTLS, or 465 with TLS. The sender address must usually be one your provider lets you send from. "Send test email" on the Users page checks the settings. Links in the emails need the [public address](Network-and-remote-access#public-address).

Changing the server, the port or the security asks for the password again, so a saved password only goes to the server it was entered for. You can also remove it there. A password set by an environment variable is typed once more to confirm the change; it is compared with the variable's and not saved, and it can't be removed on the dashboard.
