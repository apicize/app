import { waitForAppReady } from '../helpers/app'
import { ChaosMonkey, optionsFromEnv, prepareDemoWorkbook } from './monkey'

/**
 * Multi-window chaos monkey: opens a second window on the same copy of the demo
 * workbook and interleaves seeded random actions between the two windows,
 * verifying both stay predictable and in sync (see monkey.ts).
 *
 * Not part of the default suite; run with `yarn test:chaos:multi` (see README).
 * CHAOS_SEED, CHAOS_STEPS and CHAOS_CHECKPOINT_EVERY work as for the
 * single-window monkey.
 */
describe('Chaos monkey (demo workbook, two windows)', function () {
  const options = optionsFromEnv()
  const workbook = prepareDemoWorkbook(options.seed)
  const monkey = new ChaosMonkey(options, workbook, {
    windows: 2,
    command: 'yarn test:chaos:multi',
    reportName: 'chaos-multi',
  })

  // Each step can include a full group run, so size the timeout by step count
  this.timeout(120_000 + options.steps * 60_000)

  before(async () => {
    console.log(`[chaos] seed ${options.seed}, ${options.steps} steps, 2 windows, workbook ${workbook.fileName}`)
    console.log(`[chaos] reproduce with: ${monkey.reproduceHint} ${monkey.command}`)
    await waitForAppReady()
    await monkey.start()
  })

  after(() => {
    const file = monkey.writeReport()
    const r = monkey.summary
    console.log(`[chaos] ${r.completedSteps}/${r.steps} steps, ${r.verifiedRuns} verified runs, report: ${file}`)
    console.log(`[chaos] actions: ${Object.entries(r.actionCounts).map(([k, v]) => `${k}=${v}`).join(', ')}`)
  })

  it(`survives ${options.steps} random actions across two windows with predictable behavior`, async () => {
    await monkey.run()
  })
})
