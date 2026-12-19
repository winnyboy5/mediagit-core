import { resolve } from 'node:path'
// Must be the first import of every demo file: env.ts reads TW_QA_ROOT at import time.
// Clips and narration live under OUT. App state lives under D:\Studio\Takewhale (shown on screen, never in the repo):
// env.ts then puts its WORK at D:\Studio\Takewhale\work.
// Default: <repo>/../qa-live/demo, beside the qa-live results (TW_DEMO_OUT overrides).
export const OUT =
  process.env.TW_DEMO_OUT ?? resolve(import.meta.dirname, '..', '..', '..', '..', '..', 'qa-live', 'demo')
export const DEMO_ROOT = 'D:\\Studio\\Takewhale'
process.env.TW_QA_ROOT = DEMO_ROOT
process.env.TW_QA_DAY ??= 'demo'
export * from '../qa-live/env'
import { CLI_ENV } from '../qa-live/env'
// The user's own work in the demo is Alex Rivera (CLI_ENV is spread into the app and seed CLI env at use time).
CLI_ENV.TAKEWHALE_AUTHOR_NAME = 'Alex Rivera'
CLI_ENV.TAKEWHALE_AUTHOR_EMAIL = 'alex@studio.test'
