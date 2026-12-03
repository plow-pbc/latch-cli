# Rule changes

What each change to latch does to how the gatekeeper reads an owner's rules:
how a rule is worded, what it means, or what needs a rule at all. A pull
request that changes any of that adds an entry here, newest first.

`latch update` shows an owner the entries in the new build that their latch
doesn't have yet, before it installs. Write each entry for the owner: a
`## #<pull request number>` heading, then one to three plain lines saying what
now happens differently with their rules.

## #489
A rule that allows everything, however it's worded, now gives your OK for every action that needs it, except what its own exceptions or your other rules forbid.
It still doesn't cover the actions a rule must name: buying, secrets, sending data off the machine, running downloaded code, bulk deletes and mail-forwarding rules. Those need a rule or message that names them.
Saving a draft reply counts as writing a draft; sending it is sending.
