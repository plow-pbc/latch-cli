# Troubleshooting

Start with these two. The first shows this computer's state, even offline.
The second follows the host's log as it's written.

```sh host
latch status --local --pretty
latch logs -f
```

## What an error means

| You see | Means | Do |
|---|---|---|
| `command not found: latch` | `~/.local/bin` isn't on your `PATH` yet. | After a host install, open a new terminal. After an agent install, add it: `export PATH="$HOME/.local/bin:$PATH"`. |
| `not_logged_in` | This computer has no login. | `latch login` |
| `host_offline` | That host isn't running. | Run `latch serve -d` there. |
| `host_unreachable` | Couldn't connect. Nothing was sent. | Retry. |
| `host_required` | You have several hosts and named none. | Add `--host NAME`. |
| `serve_required` | This computer's host isn't running. | `latch serve -d` |
| `gatekeeper_unavailable` | The host couldn't judge the request. Even the stopped step of a browser plan may have acted. | Follow the error's `next` field when present. Read `steps` and `trail`, and check what happened before resending anything. If the error says the account is out of credits, add Plow credits. |
| `gatekeeper_denied` | The gatekeeper refused. The refusal names the check. | Follow the error's `next` field. |
| `exec_denied` | This host doesn't let agents run programs. | Asking again won't help. |
| `not_enabled` | That connector is off on the host. | On the host, run the `latch plugins enable` command the error gives. |
| `outcome_unknown` | Sent, but no answer came back. | Check before you send it again. |
| `state_format` | The state folder was made by another version of `latch`, or has no format marker. | Follow the error: run the command it gives, or use the `latch` it names, or pass another `--state-dir`. |

## Something else

**Messages or Contacts not working?** Grant Full Disk Access to Plow in
System Settings, then restart the host.

**Google not working on macOS 13 or 14?** Google needs macOS 15 or later.

**A connection problem?** Run the command again with
`LATCH_TRACE=iroh=debug,latch=info` set, then read `trace.log` in the state
folder.
