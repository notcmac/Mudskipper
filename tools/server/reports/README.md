# The report server

"Report a problem" in the launcher sends its report here. This server checks it again and puts it into the team's Discord
channel. The Discord link is known to this server alone: it is never in the launcher, in this repository or in an answer.

It is one file, `worker.js`, and runs as a Cloudflare Worker. The free plan is enough: a team gets a few reports a day.

## What it does

- takes only what the launcher makes: the message with the card's side on top, and a zip of plain text files, not more than 300 MB
  unpacked;
- takes every link out of the words, and refuses slurs, also in the usual disguises;
- one report in 10 minutes and 3 a day from one sender, 150 a day from everybody, the same words once a day;
- calls nobody (`@everyone` and names stay plain text);
- writes a short code of the sender under each report. Whoever sends rubbish can be shut out by that code.

A sender's address is not kept: only a code made from it with the secret `SALT`, for one day. Of an IPv6 address
only its first half counts: the other half changes by itself.

## Setting it up (once, about ten minutes, in the browser)

Cloudflare moves its buttons now and then; the names below are what to look for.

1. Make a free account at <https://dash.cloudflare.com> and confirm the e-mail.
2. **Workers & Pages** → create a Worker, name it `mudskipper-reports`, deploy the sample it offers.
3. **Edit code**: delete the sample, paste all of `worker.js`, deploy.
4. **Storage & Databases → D1** → create a database, name it `mudskipper-reports`. It stays empty.
5. Back at the Worker, **Settings → Bindings** → add a D1 database: variable name `DB`, the database of step 4.
6. **Settings → Variables and Secrets** → add two of the type *Secret*:
   - `WEBHOOK`: the Discord webhook's link;
   - `SALT`: any long random text (nobody has to remember it).
7. The Worker's address stands on its page, like `https://mudskipper-reports.<name>.workers.dev`. With `/new` behind it, it is what
   the launcher is built with: `MUD_REPORT_URL=https://mudskipper-reports.<name>.workers.dev/new`.

Opening that address in a browser says "reports only": then it runs. "The report server is not set up" means that a name of
step 5 or 6 is missing or spelled another way.

## Shutting somebody out

Add a text variable `BLOCKED` with the codes under their reports, with spaces between. Taking a code out lets them in again. (A
sender with a new internet address has a new code.)

## Changing it

`powershell -File tools\server\reports\test.ps1` runs the tests (in Edge without a window; nothing has to be installed and nothing goes over
the network). The list of blocked words is the launcher's, `apps/mudskipper/assets/blocked-words.txt`: a test of the launcher fails
where the two differ. After a change, paste the file again (step 3).
