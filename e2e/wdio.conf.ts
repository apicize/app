import { ChildProcess, spawn } from 'child_process'
import * as os from 'os'
import * as path from 'path'
import * as fs from 'fs'

let tauriDriver: ChildProcess

const APP_BINARY = path.resolve(__dirname, '../app/src-tauri/target/release/apicize')

/** Mirrors dirs::config_dir() used by the app (see app/src-tauri/src/settings.rs) */
function getConfigDir(): string {
  switch (process.platform) {
    case 'darwin':
      return path.join(os.homedir(), 'Library', 'Application Support')
    case 'win32':
      return process.env.APPDATA ?? path.join(os.homedir(), 'AppData', 'Roaming')
    default: {
      const xdg = process.env.XDG_CONFIG_HOME
      return xdg && path.isAbsolute(xdg) ? xdg : path.join(os.homedir(), '.config')
    }
  }
}

const SETTINGS_FILE = path.join(getConfigDir(), 'apicize', 'settings.json')
const SETTINGS_BACKUP = `${SETTINGS_FILE}.e2e-backup`
/** Marks that no settings file existed before the run, so restore should delete it */
const SETTINGS_NONE_MARKER = `${SETTINGS_FILE}.e2e-none`

/** Put back the settings file saved by backupSettings, then remove the backup */
function restoreSettings() {
  if (fs.existsSync(SETTINGS_BACKUP)) {
    fs.copyFileSync(SETTINGS_BACKUP, SETTINGS_FILE)
    fs.unlinkSync(SETTINGS_BACKUP)
  } else if (fs.existsSync(SETTINGS_NONE_MARKER)) {
    if (fs.existsSync(SETTINGS_FILE)) fs.unlinkSync(SETTINGS_FILE)
    fs.unlinkSync(SETTINGS_NONE_MARKER)
  }
}

/**
 * Save the user's settings file before the run. A backup left behind by an
 * interrupted run is restored first so it is never overwritten.
 */
function backupSettings() {
  restoreSettings()
  if (fs.existsSync(SETTINGS_FILE)) {
    fs.copyFileSync(SETTINGS_FILE, SETTINGS_BACKUP)
  } else {
    fs.mkdirSync(path.dirname(SETTINGS_FILE), { recursive: true })
    fs.writeFileSync(SETTINGS_NONE_MARKER, '')
  }
}

export const config = {
  hostname: '127.0.0.1',
  port: 4444,
  specs: ['./tests/specs/**/*.ts'],
  maxInstances: 1,
  capabilities: [
    {
      maxInstances: 1,
      'tauri:options': {
        application: APP_BINARY,
      },
      browserName: 'wry',
    },
  ],
  logLevel: 'warn',
  bail: 0,
  waitforTimeout: 15_000,
  connectionRetryTimeout: 120_000,
  connectionRetryCount: 3,
  framework: 'mocha',
  reporters: ['spec'],
  mochaOpts: {
    ui: 'bdd',
    timeout: 120_000,
  },

  onPrepare: () => {
    if (!fs.existsSync(APP_BINARY)) {
      throw new Error(
        `Release binary not found at ${APP_BINARY}.\n` +
          'Build it first from the repo root with:  yarn build:prod'
      )
    }
    const driverBin = path.join(os.homedir(), '.cargo', 'bin', 'tauri-driver')
    if (!fs.existsSync(driverBin)) {
      throw new Error(
        `tauri-driver not found at ${driverBin}.\n` +
          'Install it with:  cargo install tauri-driver --locked'
      )
    }
    backupSettings()
    tauriDriver = spawn(driverBin, [], { stdio: [null, process.stdout, process.stderr] })
    tauriDriver.on('error', (err) => {
      console.error('tauri-driver failed to start:', err)
      process.exit(1)
    })
  },

  onComplete: () => {
    if (tauriDriver) tauriDriver.kill()
    restoreSettings()
  },
}
