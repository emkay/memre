import type { ReactiveController, ReactiveControllerHost } from 'lit'
import { NotFound } from './api.ts'

/**
 * Fetches a page's data and re-fetches whenever its inputs change.
 *
 * `inputs` returns the values the fetch depends on (route params, a refresh
 * counter, …); they're compared with `===`, so pass strings and numbers, not
 * fresh arrays. A newer fetch cancels an older one.
 */
export class Loader<T> implements ReactiveController {
  value: T | null = null
  notFound = false
  error = ''

  private abort?: AbortController
  private lastInputs: unknown[] | null = null

  constructor (
    private host: ReactiveControllerHost,
    private fetch: (signal: AbortSignal) => Promise<T>,
    private inputs: () => unknown[],
  ) {
    host.addController(this)
  }

  hostUpdate () {
    const inputs = this.inputs()
    const same = this.lastInputs?.length === inputs.length && inputs.every((v, i) => v === this.lastInputs![i])
    if (same) return
    this.lastInputs = inputs
    this.run()
  }

  hostDisconnected () {
    this.abort?.abort()
    this.lastInputs = null
  }

  private run () {
    this.abort?.abort()
    const abort = (this.abort = new AbortController())
    this.fetch(abort.signal).then(
      value => {
        this.value = value
        this.notFound = false
        this.error = ''
        this.host.requestUpdate()
      },
      e => {
        if (abort.signal.aborted) return
        if (e instanceof NotFound) this.notFound = true
        else this.error = e instanceof Error ? e.message : String(e)
        this.host.requestUpdate()
      },
    )
  }
}
