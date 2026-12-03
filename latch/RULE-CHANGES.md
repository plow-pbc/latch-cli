# Rule changes

What each change to latch does to how the gatekeeper reads an owner's rules:
how a rule is worded, what it means, or what needs a rule at all. A pull
request that changes any of that adds an entry here, newest first.

`latch update` shows an owner the entries in the new build that their latch
doesn't have yet, before it installs. Write each entry for the owner: a
`## #<pull request number>` heading, then one to three plain lines saying what
now happens differently with their rules.

## #545
The gatekeeper now lets your agents act by default: anything beyond reading still goes to it, and it refuses only what clearly sends your data, files or passwords somewhere unrelated to the work, has nothing to do with what you've been saying to the agent, or falls under your "Always deny" rule.
No rule has to allow an action any more. Your "Always deny" rule is the one that refuses.
