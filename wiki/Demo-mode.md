Demo mode is for a server that shows TruckBed to strangers: anyone who can reach it may look around without an account. Turn it on only on a server whose settings strangers may read.

## Demo mode

`server.demo`: default off.

Turn it on in Server → General, under Advanced. Anyone who can reach the server may then enter without an account, as a visitor: a throwaway account with no password, which only the browser or app that entered is signed in to. The sign-in page offers it as "Try the demo"; an app enters with `POST /api/v1/auth/demo`.

Changes apply when saved. Turning it off refuses every visitor's next request; their accounts are deleted once their 24 hours are over.

## What visitors see and can change

- **What a visitor sees:** every library, and the dashboard: the settings and their values (never passwords or keys), library folders, plugins, server load, and the accounts that aren't visitors, without their email addresses or how they sign in.
- **What a visitor doesn't see:** other visitors, the search for a title's match, the server log, the machine's folders, what plugins show or where notifications go.
- **What a visitor may change:** only their own things: what they watched, playlists, views, preferences and their signed-in devices. Everything else is refused, their own name, picture and sign-in included.

**Look at first:** the history of settings changes is among what they see. The visitors' role starts without the Notifications area: with it, visitors read where notifications go (an email address, an ntfy topic), and a topic works like a password.

## How long visitors stay

A visitor stays until 24 hours after their last request. Then the account is deleted with everything it owns, their address and browser name too. There are at most 500 visitors: one more takes the place of the one idle longest, if that is for more than 15 minutes, and is turned away otherwise.

## The visitors' role

Visitors share a role, "Demo visitor", made when the first one enters. Change it in Server → Roles like any other: take a settings area out of it to hide those settings, or limit its libraries. It never lets a visitor manage accounts or read the log, whatever you tick.
