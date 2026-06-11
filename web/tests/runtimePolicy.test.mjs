import assert from 'node:assert/strict'
import test from 'node:test'

import { normalizeRuntimePolicy } from '../src/utils/runtimePolicy.ts'

test('unmodified policy does not submit default empty values', () => {
  assert.deepEqual(
    normalizeRuntimePolicy({
      heartbeat_interval_secs: null,
      logging: {},
      gpu_collectors: {}
    }),
    {}
  )
})

test('explicit false zero empty arrays and empty maps remain present', () => {
  assert.deepEqual(
    normalizeRuntimePolicy({
      heartbeat_interval_secs: 0,
      gpu_collectors: {
        enabled: [],
        env: {}
      }
    }),
    {
      heartbeat_interval_secs: 0,
      gpu_collectors: {
        enabled: [],
        env: {}
      }
    }
  )
})
