/**
 * Whether there is an app to release, and what its notes say: the merged pull
 * requests' notes, and the host's protocol pin. A pin newer than the one the
 * latest app was built with is a reason to release BY ITSELF, whatever its pull
 * request's kind (it is a chore, `none`): every module that pins the new protocol
 * is held until an app speaks it (protocol-order.ts), and no other merge is sure
 * to come and release one. Once that app is out the two pins are equal, so one
 * pin makes one app. Pure; `plan-app.ts` reads GitHub and calls it.
 *
 * The notes count the modules and never name them: the app's notes name no module
 * (the host's dev/module-agnostic.ts, which auto-release.yml runs over them and
 * which fails the release). `freed` has the names, for the run's summary.
 */
import { type Change, type Collected, compareVersions, largestChange, nextVersion, parseVersion, renderNotes, type Version } from './lib'
import { type ModuleState, pending, type Verdict } from './release-held'

/** The protocol the latest app speaks, and the one the next app would. */
export interface ProtocolMove {
  from: string
  to: string
}

export interface AppPlan {
  /** The next version, or null when there is nothing to release. */
  next: Version | null
  /** The largest kind among the notes, which the version follows; null with `next`. */
  change: Change | null
  /** `notes/<version>.md`, or null with `next`. */
  notes: string | null
  /** The held modules the next app lets out. */
  freed: Verdict[]
}

/** Whether the next app would speak a newer protocol than the latest one. */
export function newerProtocol(move: ProtocolMove | null): move is ProtocolMove {
  const from = move && parseVersion(move.from)
  const to = move && parseVersion(move.to)
  return !!from && !!to && compareVersions(to, from) > 0
}

const heldLine = (n: number) =>
  n === 1
    ? '**Held update released.** 1 module update was waiting for this version of Kehikot. It appears in the Updates menu once it is out.'
    : `**Held updates released.** ${n} module updates were waiting for this version of Kehikot. Each appears in the Updates menu once it is out.`
const READY_LINE = '**Ready for newer modules.** Modules that need this version of Kehikot install and update on it.'

/** The next app. `protocol` is null when either pin could not be read: the notes alone decide then. */
export function planApp(input: { version: Version; collected: Collected; protocol: ProtocolMove | null; modules: readonly ModuleState[] }): AppPlan {
  const { version, collected, protocol, modules } = input
  const notes: { change: Change; lines: string[] }[] = [...collected.notes]
  let freed: Verdict[] = []
  if (newerProtocol(protocol)) {
    freed = modules.filter((one) => !pending(one, protocol.from).go).map((one) => pending(one, protocol.to)).filter((one) => one.go)
    if (freed.length) notes.push({ change: 'fix', lines: [heldLine(freed.length)] })
    else if (!notes.length) notes.push({ change: 'fix', lines: [READY_LINE] })
  }
  const next = nextVersion(version, { notes })
  return { next, change: largestChange(notes.map((one) => one.change)), notes: next ? renderNotes({ notes }) : null, freed }
}
