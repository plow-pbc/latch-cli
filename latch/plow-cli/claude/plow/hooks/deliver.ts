import { atom, read, update } from 'claude-code'
import type { Register } from 'claude-code'
import { giveLatch } from './latch.ts'

// Hands this session its Plow chat messages when it is the one in its folder
// that receives them. `plow mcp claude`, this session's own MCP server,
// offers one turn at a time through
// its `inbox` tool, again on every ask until it is acknowledged. This module
// asks for it, submits it as this plugin's prompt (never as the user's
// words), and acknowledges it once that prompt's turn starts. A turn handed
// out again that it already took is acknowledged, not submitted twice. When
// the server can't be reached, the session is told once; when another
// session in the folder receives, its status line says so, and it stops
// asking.

// The inbox exchange's version; the server's must be the same.
const PROTOCOL = 3
// This plugin's own server, by its key in plugin.json.
const SERVER = 'plow'
const INBOX = 'inbox'
// The inbox as the model would see it: a plugin's server is named
// `plugin:<plugin>:<server>`.
const INBOX_TOOL = `mcp__plugin_plow_${SERVER}__${INBOX}`
// How long one ask for the next turn may wait on the server, in seconds.
const ASK = 20
const RETRY = 5_000
// Failed calls in a row before the session is told.
const FAILED = 3
const FIX = 'Check that plow is on the PATH this session was started with, then restart it the same way (/exit, then claude --resume).'

// The id of the last turn this session took. A turn's id names every message it
// passes, so it is the same however often it is offered. Shaped: a change of what is
// kept declines an earlier version's value.
const last = atom({ plugin: 'plow', key: 'last' } as const, null as string | null, { shape: 'last-2' })
// The last note that receiving began, kept apart: a new server's note, taken
// before a message offered again, must not hide that message as taken.
const lastNote = atom({ plugin: 'plow', key: 'last-note' } as const, null as string | null, { shape: 'last-1' })

type Turn = { id: string; text: string }

// An answer saying this session won't receive, for as long as it runs.
class Refused extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message)
  }
}
const REFUSALS = ['folder_in_use', 'receiving_off']

export const register: Register = on => {
  giveLatch(on)
  on('tool.offer', { tool: INBOX_TOOL }, () => ({ isOffered: false }))

  on('session.start', async ($, e, next) => {
    const started = await next(e)
    // A server this session doesn't run (not listed here, or turned off) is
    // no outage. A failed check can't tell us that, so it goes on.
    let server = `plugin:plow:${SERVER}`
    try {
      const connected = await $.mcp.connect(SERVER)
      if (connected.isConnected) server = connected.server
      else if (['unlisted', 'disabled', 'unapproved', 'policy'].includes(connected.reason)) return started
    } catch {}

    const call = async (args: Record<string, unknown>): Promise<Record<string, unknown>> => {
      const result = await $.mcp.call(server, INBOX, { protocol: PROTOCOL, last: await read($, last), ...args })
      const block = result.content[0]
      const text = (block?.type === 'text' ? block.text : undefined) ?? ''
      let answer: Record<string, unknown>
      try {
        answer = JSON.parse(text)
      } catch {
        throw new Error(`an answer that isn't the inbox's: ${text.slice(0, 200)}`)
      }
      const error = answer.error as { code?: string; message?: string; next?: string } | undefined
      if (error?.code && REFUSALS.includes(error.code)) {
        throw new Refused(error.code, [error.message, error.next].filter(Boolean).join(' '))
      }
      if (result.isError || error) throw new Error(error?.message ?? text.slice(0, 200))
      if (answer.protocol !== PROTOCOL) {
        throw new Error(`plow's server speaks protocol ${String(answer.protocol)}, and its plugin ${PROTOCOL}.`)
      }
      return answer
    }

    let failures = 0
    // The status line outlives a reload: an earlier copy may have set it.
    let shown = true
    const failed = (error: unknown) => {
      failures += 1
      if (failures !== FAILED) return
      shown = true
      const reason = error instanceof Error ? error.message : String(error)
      $.ui.status('not connected')
      $.ui.toast(`Plow can't hand this session its messages: ${reason}`)
      void $.prompt
        .submit({ text: `Plow can't hand this session its messages: ${reason}\n${FIX}\nTell your user.` })
        .catch(() => undefined)
    }
    const answered = () => {
      if (shown) $.ui.status(undefined)
      shown = false
      failures = 0
    }

    const take = async () => {
      const answer = await call({ op: 'next', wait: ASK })
      answered()
      const turn = answer.turn as Turn | null | undefined
      if (!turn) return
      // A turn this session already took (its ack was lost, or this module
      // reloaded after recording it) is only acknowledged.
      const note = turn.id.startsWith('plow/began/')
      if ((note ? await read($, lastNote) : await read($, last)) !== turn.id) {
        const submitted = await $.prompt.submit({ text: turn.text }).catch(error => ({ drop: String(error) }))
        if (submitted && typeof submitted === 'object' && 'drop' in submitted && submitted.drop !== undefined) {
          // Not taken: the server offers it again.
          await $.clock.sleep(RETRY)
          return
        }
        // Recorded once taken: a reload before the record shows it twice,
        // never not at all.
        const record = note ? update($, lastNote, () => turn.id) : update($, last, () => turn.id)
        await record.catch(() => undefined)
      }
      await call({ op: 'ack', id: turn.id })
    }

    // One ask at a time; a failure waits before the next. What fails once
    // this module is unloaded (a reload) has no one to tell.
    let taking = false
    let refused = false
    $.clock.every(500, () => {
      if (taking || refused) return
      taking = true
      void take()
        .catch(async error => {
          if (error instanceof Refused) {
            refused = true
            if (error.code === 'folder_in_use') {
              $.ui.status('another session here receives')
              $.ui.toast(error.message)
            }
            return
          }
          failed(error)
          await $.clock.sleep(RETRY)
        })
        .catch(() => undefined)
        .finally(() => {
          taking = false
        })
    })

    return started
  })
}
